//! Read-only SQLite access.
//!
//! Databases are opened with `SQLITE_OPEN_READ_ONLY` so this app can never
//! modify Zalo's data. Encrypted databases (Zalo encrypts the message stores)
//! do not carry the `SQLite format 3\0` magic and are rejected early with a
//! clear error rather than a confusing "file is not a database" from SQLite.

use std::path::Path;

use rusqlite::{types::ValueRef, Connection, OpenFlags};
use serde::Serialize;
use serde_json::{json, Value as JsonValue};

use crate::error::{AppError, AppResult};

const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";

/// Cheap header check so we can distinguish plain SQLite from encrypted/other
/// binary blobs before handing the path to rusqlite.
pub fn is_sqlite(path: &Path) -> bool {
    let mut buf = [0u8; 16];
    match std::fs::File::open(path).and_then(|mut f| {
        use std::io::Read;
        f.read_exact(&mut buf)
    }) {
        Ok(()) => &buf == SQLITE_MAGIC,
        Err(_) => false,
    }
}

fn open_ro(path: &Path) -> AppResult<Connection> {
    if !is_sqlite(path) {
        return Err(AppError::NotSqlite(path.display().to_string()));
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    // Belt-and-suspenders: refuse to run anything that could write.
    conn.execute_batch("PRAGMA query_only = ON;")?;
    Ok(conn)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableInfo {
    pub name: String,
    /// "table" or "view".
    pub kind: String,
    pub row_count: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnInfo {
    pub cid: i64,
    pub name: String,
    pub data_type: String,
    pub not_null: bool,
    pub primary_key: bool,
    pub default_value: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryResult {
    pub columns: Vec<String>,
    /// Each row is an array of JSON values aligned to `columns`.
    pub rows: Vec<Vec<JsonValue>>,
    pub total_rows: i64,
    pub offset: i64,
    pub limit: i64,
}

/// List tables and views with their row counts.
pub fn list_tables(path: &Path) -> AppResult<Vec<TableInfo>> {
    let conn = open_ro(path)?;
    let mut stmt = conn.prepare(
        "SELECT name, type FROM sqlite_master \
         WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%' \
         ORDER BY type, name",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;

    let mut out = Vec::new();
    for row in rows {
        let (name, kind) = row?;
        // Row count via COUNT(*). Table/view names come from sqlite_master, so
        // they are trusted; still quote to be safe against odd identifiers.
        let count: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM \"{}\"", name.replace('"', "\"\"")), [], |r| r.get(0))
            .unwrap_or(-1);
        out.push(TableInfo { name, kind, row_count: count });
    }
    Ok(out)
}

/// Column schema for a single table/view via `PRAGMA table_info`.
pub fn table_schema(path: &Path, table: &str) -> AppResult<Vec<ColumnInfo>> {
    let conn = open_ro(path)?;
    let mut stmt = conn.prepare(&format!(
        "PRAGMA table_info(\"{}\")",
        table.replace('"', "\"\"")
    ))?;
    let cols = stmt.query_map([], |r| {
        Ok(ColumnInfo {
            cid: r.get(0)?,
            name: r.get(1)?,
            data_type: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            not_null: r.get::<_, i64>(3)? != 0,
            default_value: r.get::<_, Option<String>>(4)?,
            primary_key: r.get::<_, i64>(5)? != 0,
        })
    })?;
    let mut out = Vec::new();
    for c in cols {
        out.push(c?);
    }
    if out.is_empty() {
        return Err(AppError::Database(format!("no such table/view: {table}")));
    }
    Ok(out)
}

/// Read a page of rows from a table with LIMIT/OFFSET. BLOBs are truncated and
/// summarized (not dumped) to keep payloads small; the UI can request media via
/// the dedicated image command instead.
pub fn read_rows(path: &Path, table: &str, limit: i64, offset: i64) -> AppResult<QueryResult> {
    let conn = open_ro(path)?;
    let quoted = table.replace('"', "\"\"");

    let total_rows: i64 = conn
        .query_row(&format!("SELECT COUNT(*) FROM \"{quoted}\""), [], |r| r.get(0))
        .unwrap_or(-1);

    let limit = limit.clamp(1, 1000);
    let offset = offset.max(0);

    let mut stmt = conn.prepare(&format!(
        "SELECT * FROM \"{quoted}\" LIMIT ?1 OFFSET ?2"
    ))?;
    let column_count = stmt.column_count();
    let columns: Vec<String> = stmt
        .column_names()
        .into_iter()
        .map(|s| s.to_string())
        .collect();

    let mut rows_out: Vec<Vec<JsonValue>> = Vec::new();
    let mut query_rows = stmt.query([limit, offset])?;
    while let Some(row) = query_rows.next()? {
        let mut cells = Vec::with_capacity(column_count);
        for i in 0..column_count {
            cells.push(value_to_json(row.get_ref(i)?));
        }
        rows_out.push(cells);
    }

    Ok(QueryResult {
        columns,
        rows: rows_out,
        total_rows,
        offset,
        limit,
    })
}

/// Convert a SQLite cell to a JSON value the frontend can render directly.
fn value_to_json(v: ValueRef<'_>) -> JsonValue {
    match v {
        ValueRef::Null => JsonValue::Null,
        ValueRef::Integer(i) => json!(i),
        ValueRef::Real(f) => json!(f),
        ValueRef::Text(t) => JsonValue::String(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => json!({
            "__blob__": true,
            "bytes": b.len(),
            // Small textual preview if the blob looks like UTF-8 text.
            "preview": preview_blob(b),
        }),
    }
}

fn preview_blob(b: &[u8]) -> Option<String> {
    let sample = &b[..b.len().min(64)];
    match std::str::from_utf8(sample) {
        Ok(s) if s.chars().all(|c| !c.is_control() || c.is_whitespace()) => Some(s.to_string()),
        _ => None,
    }
}
