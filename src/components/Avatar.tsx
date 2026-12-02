import { avatarColor, initials } from "../format";

/**
 * Offline-first avatar. Zalo stores remote avatar URLs (zadn.vn), but fetching
 * them would send a network request per contact — against this app's "nothing
 * leaves the machine without consent" rule. So we render deterministic initials
 * on a color derived from the id. `remoteUrl` is accepted for a future opt-in.
 */
export function Avatar({
  name,
  seed,
  size = 44,
  group = false,
}: {
  name: string;
  seed: string;
  size?: number;
  group?: boolean;
}) {
  return (
    <div
      className="avatar"
      style={{
        width: size,
        height: size,
        background: avatarColor(seed),
        fontSize: size * 0.36,
        borderRadius: group ? size * 0.28 : "50%",
      }}
      title={name}
    >
      {initials(name)}
    </div>
  );
}
