//! Stateless service layer. Each module does one job and is callable from a
//! blocking task. Commands (see `crate::commands`) wrap these with path
//! validation and async offloading.

pub mod binary;
pub mod kho;
pub mod classify;
pub mod database;
pub mod diskcache;
pub mod exporter;
pub mod media;
pub mod metadata;
pub mod noise;
pub mod scanner;
pub mod sniff;
pub mod transcode;
pub mod video;
