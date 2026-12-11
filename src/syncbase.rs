//! Sync-base storage + drift detection (NO auto-merge, ever)
//!
//! Sync-base stores the last-deployed content for each template target.
//! Drift detection compares current target content against the sync-base
//! to determine if the target was edited outside nit.
//!
//! Ack system provides per-PPID commit gates — each CC session writes
//! only its own ack file, no locks needed.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use similar::{ChangeTag, TextDiff};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// Directory helpers
// ---------------------------------------------------------------------------

/// Root data directory: ~/.local/share/nit/
pub fn nit_data_dir() -> PathBuf {
    dirs::home_dir()
        .expect("cannot determine home directory")
        .join(".local/share/nit")
}

/// Sync-base directory: ~/.local/share/nit/sync-base/
pub fn sync_base_dir() -> PathBuf {
    nit_data_dir().join("sync-base")
}

/// Drift directory: ~/.local/share/nit/drift/
pub fn drift_dir() -> PathBuf {
    nit_data_dir().join("drift")
}

/// Acks directory: ~/.local/share/nit/acks/
pub fn acks_dir() -> PathBuf {
    nit_data_dir().join("acks")
}

// ---------------------------------------------------------------------------
// Sync-base operations
// ---------------------------------------------------------------------------

/// Read the last-deployed content for a target (relative path like ".zshenv").
/// Returns None if no sync-base exists yet (first deploy).
pub fn read_sync_base(target_rel: &str) -> Option<String> {
    let path = sync_base_dir().join(target_rel);
    fs::read_to_string(path).ok()
}

/// Write content to sync-base after a successful deploy.
/// Creates parent directories as needed. Uses atomic write (temp + rename).
pub fn write_sync_base(target_rel: &str, content: &str) {
    let path = sync_base_dir().join(target_rel);
    atomic_write(&path, content);
}

// ---------------------------------------------------------------------------
// Drift detection
// ---------------------------------------------------------------------------

/// A line diff from `old` to `new`: `-` for lines only in `old`, `+` for lines only
/// in `new`, a space for lines in both.
pub fn diff_text(old: &str, new: &str) -> String {
    let diff = TextDiff::from_lines(old, new);
    let mut output = String::new();
    for change in diff.iter_all_changes() {
        let sign = match change.tag() {
            ChangeTag::Delete => "-",
            ChangeTag::Insert => "+",
            ChangeTag::Equal => " ",
        };
        output.push_str(sign);
        output.push_str(change.as_str().unwrap_or(""));
        // Ensure trailing newline for each line
        if !change.as_str().unwrap_or("").ends_with('\n') {
            output.push('\n');
        }
    }
    output
}

/// Note that a deploy left this file alone because it holds something the template
/// would replace (`nit update`). The note only says so (`nit status`, `nit list`); the
/// file itself is still on disk.
pub fn save_drift(target_rel: &str, diff: &str) {
    let path = drift_dir().join(format!("{}.diff", target_rel));
    atomic_write(&path, diff);
}

/// Clear a skip note if present. Idempotent, infallible.
///
/// The lifecycle pair of `save_drift`: the note goes the moment the file is deployed
/// clean again, so `nit status` cannot report a resolved drift forever (real incident:
/// a `.zshenv` note stale from 2026-05-04 to 2026-05-16). What a deploy *replaced* is
/// kept elsewhere (`keep_replaced`): until 2026-12-12 it shared this folder, so the
/// next nightly deleted every copy within a day.
pub fn clear_drift(target_rel: &str) {
    let path = drift_dir().join(format!("{}.diff", target_rel));
    let _ = fs::remove_file(&path);
}

/// Files a deploy left alone (relative target paths), from the skip notes. Most
/// templates sit in folders (`Library/LaunchAgents/…`), so this walks them all.
pub fn list_drifted_files() -> Vec<String> {
    list_drifted_files_in(&drift_dir())
}

fn list_drifted_files_in(dir: &Path) -> Vec<String> {
    let mut files: Vec<String> = walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| {
            let rel = e
                .path()
                .strip_prefix(dir)
                .ok()?
                .to_string_lossy()
                .to_string();
            rel.strip_suffix(".diff").map(String::from)
        })
        .collect();
    files.sort();
    files
}

// ---------------------------------------------------------------------------
// Copies of what a deploy replaced
// ---------------------------------------------------------------------------

/// ~/.local/share/nit/replaced/<target>/<time>.diff (and .orig for bytes a diff cannot hold)
pub fn replaced_dir() -> PathBuf {
    nit_data_dir().join("replaced")
}

/// A copy of what one deploy replaced.
pub struct Replaced {
    pub when: DateTime<Utc>,
    pub diff: String,
    /// The exact bytes, when the file was not text.
    pub original: Option<PathBuf>,
}

const STAMP: &str = "%Y%m%dT%H%M%S%.6fZ";

/// Keep what a deploy is about to replace. Never overwrites an earlier copy.
pub fn keep_replaced(target_rel: &str, diff: &str, original: Option<&[u8]>) -> std::io::Result<()> {
    keep_replaced_in(&replaced_dir(), target_rel, diff, original, Utc::now())
}

fn keep_replaced_in(
    root: &Path,
    target_rel: &str,
    diff: &str,
    original: Option<&[u8]>,
    now: DateTime<Utc>,
) -> std::io::Result<()> {
    let dir = root.join(target_rel);
    fs::create_dir_all(&dir)?;
    let stamp = now.format(STAMP).to_string();
    if let Some(bytes) = original {
        fs::write(dir.join(format!("{stamp}.orig")), bytes)?;
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join(format!("{stamp}.diff")))?;
    file.write_all(diff.as_bytes())?;
    file.sync_all()
}

/// The copies kept for one target, oldest first.
pub fn replaced_copies(target_rel: &str) -> Vec<Replaced> {
    replaced_copies_in(&replaced_dir(), target_rel)
}

fn replaced_copies_in(root: &Path, target_rel: &str) -> Vec<Replaced> {
    let dir = root.join(target_rel);
    let mut copies: Vec<Replaced> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let path = e.path();
            let stamp = path
                .file_name()?
                .to_str()?
                .strip_suffix(".diff")?
                .to_string();
            let when = chrono::NaiveDateTime::parse_from_str(&stamp, STAMP)
                .ok()?
                .and_utc();
            let original = dir.join(format!("{stamp}.orig"));
            Some(Replaced {
                when,
                diff: fs::read_to_string(&path).ok()?,
                original: original.exists().then_some(original),
            })
        })
        .collect();
    copies.sort_by_key(|c| c.when);
    copies
}

/// Delete the copies kept for one target (`nit pick --dismiss`).
pub fn dismiss_replaced(target_rel: &str) -> std::io::Result<()> {
    remove_dir_if_there(&replaced_dir().join(target_rel))
}

fn remove_dir_if_there(dir: &Path) -> std::io::Result<()> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// How long a copy is kept.
pub const KEEP_REPLACED_DAYS: i64 = 90;

/// Delete copies older than `KEEP_REPLACED_DAYS`; returns how many.
pub fn prune_replaced() -> usize {
    prune_replaced_in(
        &replaced_dir(),
        Utc::now() - chrono::Duration::days(KEEP_REPLACED_DAYS),
    )
}

fn prune_replaced_in(root: &Path, before: DateTime<Utc>) -> usize {
    let mut pruned = 0;
    for entry in walkdir::WalkDir::new(root)
        .contents_first(true)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        let path = entry.path();
        if entry.file_type().is_dir() {
            if path != root {
                let _ = fs::remove_dir(path); // only an empty one goes
            }
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(stamp) = name.strip_suffix(".diff").or(name.strip_suffix(".orig")) else {
            continue;
        };
        let Ok(when) = chrono::NaiveDateTime::parse_from_str(stamp, STAMP) else {
            continue;
        };
        if when.and_utc() < before && fs::remove_file(path).is_ok() && name.ends_with(".diff") {
            pruned += 1;
        }
    }
    pruned
}

// ---------------------------------------------------------------------------
// Ack system (per-PPID commit gate)
// ---------------------------------------------------------------------------

/// A single ack entry for one template target.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AckEntry {
    pub target_hash: String,
    pub rendered_hash: String,
    pub timestamp: String,
}

/// Get the parent PID of the current process (raw getppid syscall).
/// This is the IMMEDIATE parent — for stable session identity across
/// ephemeral shells (e.g., CC's Bash tool), use `get_session_anchor()`.
pub fn get_ppid() -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: getppid() has no side effects, always succeeds
        unsafe { getppid() as u32 }
    }
    #[cfg(not(unix))]
    {
        // Fallback for non-unix (shouldn't happen for this project)
        std::process::id()
    }
}

#[cfg(unix)]
unsafe extern "C" {
    fn getppid() -> i32;
}

/// Process name patterns that, when found in the parent chain, mark the
/// SESSION anchor — the agent IS the session. Match is on the basename
/// of the parent's `comm` (case-insensitive substring).
///
/// Add new agentic engineering harnesses here as they emerge. Long-term,
/// each agent should expose a stable `AGENT_SESSION_ID` env var so this
/// list isn't needed.
const KNOWN_AGENTS: &[&str] = &[
    "claude",       // Anthropic Claude Code
    "codex",        // OpenAI Codex CLI
    "cursor-agent", // Cursor agent mode
    "aider",        // Aider AI pair programmer
    "opencode",     // OpenCode
    "amp",          // Sourcegraph Amp
];

/// Process name patterns that mark the OUTER boundary — terminal emulators,
/// shell launchers, init systems. Walking up STOPS at these; the PID just
/// BELOW the boundary is the session anchor (the topmost shell in the
/// session). Match on basename of `comm` (case-insensitive substring).
const KNOWN_BOUNDARIES: &[&str] = &[
    // Terminal emulators
    "ghostty",
    "kitty",
    "alacritty",
    "iterm2",
    "iterm",
    "wezterm",
    "terminal",
    "warp",
    // Multiplexers / session managers
    "tmux",
    "screen",
    "zellij",
    // Remote / login / init
    "sshd",
    "login",
    "launchd",
    "systemd",
    "init",
    // Cron / job runners (each invocation = new session)
    "cron",
    "crond",
];

/// Find the most stable ancestor of the current process — the "session anchor".
///
/// **Why this exists:** the spec defines "session" as a stable agent identity
/// (one Claude Code conversation, one shell session, one cron run), not an
/// ephemeral shell. CC's Bash tool spawns a fresh `zsh -c "..."` per command,
/// so `getppid()` returns a different value EACH `nit` invocation within the
/// same conversation. Per-PPID acks then become per-Bash-call acks, breaking
/// the per-session semantic. This function walks up the parent chain to find
/// the actual session anchor.
///
/// **Walk semantics:**
/// - Stop ABOVE on `KNOWN_AGENTS`: the agent process IS the session anchor →
///   return its PID. (Example: walking from nit → bash → claude. claude is
///   the agent → return claude's PID. Stable across all of CC's Bash calls.)
/// - Stop BELOW on `KNOWN_BOUNDARIES`: terminal/init is outside the session →
///   return the PID just below the boundary (the topmost shell). (Example:
///   walking from nit → zsh → ghostty. ghostty is the boundary → return zsh's
///   PID. Stable across all commands in that shell.)
/// - Fallback to direct PPID if no anchor found in 16 hops.
pub fn get_session_anchor() -> u32 {
    let mut current = std::process::id();

    // Cap walk depth to avoid pathological process trees
    for _ in 0..16 {
        let parent = ppid_of(current);
        if parent <= 1 || parent == current {
            // Hit init/launchd/orphan or self-loop — current is the deepest
            // reasonable anchor.
            return current;
        }
        let parent_comm_basename = comm_basename(parent).to_lowercase();
        if parent_comm_basename.is_empty() {
            // ps lookup failed — fall back to direct PPID
            return get_ppid();
        }

        // STOP ABOVE: the agent process IS the session anchor
        if KNOWN_AGENTS
            .iter()
            .any(|a| parent_comm_basename.contains(a))
        {
            return parent;
        }
        // STOP BELOW: terminal/launcher boundary; we are the topmost shell
        if KNOWN_BOUNDARIES
            .iter()
            .any(|b| parent_comm_basename.contains(b))
        {
            return current;
        }

        current = parent;
    }

    // Walk depth exhausted: deepest reached is our best guess
    current
}

/// Look up the parent PID of an arbitrary PID via `ps`. Returns 0 on failure.
fn ppid_of(pid: u32) -> u32 {
    if pid == std::process::id() {
        return get_ppid();
    }
    let output = std::process::Command::new("ps")
        .args(["-o", "ppid=", "-p", &pid.to_string()])
        .output();
    match output {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .unwrap_or(0),
        _ => 0,
    }
}

/// Look up the basename of `comm` for a PID via `ps`. Returns "" on failure.
/// `ps -o comm=` returns the full path on macOS; we basename it for matching.
fn comm_basename(pid: u32) -> String {
    let output = std::process::Command::new("ps")
        .args(["-o", "comm=", "-p", &pid.to_string()])
        .output();
    let raw = match output {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        _ => return String::new(),
    };
    // Some macOS shells appear as `-zsh` or `-/bin/zsh` (login shell). Strip
    // any leading `-` before basename.
    let raw = raw.trim_start_matches('-');
    raw.rsplit('/').next().unwrap_or("").to_string()
}

/// The name a session's reviews are filed under: the session identity staging uses
/// (`session::Session`, process anchor plus its start time, or `NIT_SESSION_ANCHOR`),
/// so one session's review never counts for another, and a new process that reuses an
/// ended one's ID does not inherit its reviews. Until 2026-10-18 reviews were filed
/// under the bare process ID.
pub fn ack_key() -> String {
    let session = crate::session::Session::current();
    let started = hex::encode(Sha256::digest(session.started.as_bytes()));
    format!("{}@{}", session.id, &started[..8])
}

/// This session's reviews.
pub fn read_acks_current() -> HashMap<String, AckEntry> {
    let path = acks_dir().join(format!("{}.json", ack_key()));
    match fs::read_to_string(&path) {
        Ok(content) => serde_json::from_str(&content).unwrap_or_default(),
        Err(_) => HashMap::new(),
    }
}

/// Record that this session has seen a template target in this state.
pub fn write_ack(target_rel: &str, target_hash: &str, rendered_hash: &str) {
    let path = acks_dir().join(format!("{}.json", ack_key()));
    let mut acks = read_acks_current();
    acks.insert(
        target_rel.to_string(),
        AckEntry {
            target_hash: target_hash.to_string(),
            rendered_hash: rendered_hash.to_string(),
            timestamp: Utc::now().to_rfc3339(),
        },
    );
    let json = serde_json::to_string_pretty(&acks).expect("failed to serialize acks");
    atomic_write(&path, &json);
}

// NOTE (Apr 21, 2026): `find_cross_session_ack` was removed.
//
// The original v5 design (Mar 24, 2026) included cross-session ack reuse:
// when committing a template source, if no own-session ack existed, scan
// ALL session ack files and proceed if any matched the current state.
// Rationale at the time: "same safety, less friction" (tasks.md:276) —
// avoid forcing the second-call dance when another session had already
// reviewed identical state.
//
// Why removed:
// 1. The named contamination incidents (sccache, Flux client, CLAUDE.md
//    revert) are defended by source-wins + no-auto-merge, NOT by acks.
//    Cross-session reuse wasn't load-bearing for any incident.
// 2. The "two pairs of eyes" framing relied on the committer engaging with
//    drift output, which is structurally weaker than the explicit two-call
//    pattern (especially for AI agents who batch-scroll output).
// 3. Per-agent accountability is cleaner: the committing agent ALWAYS
//    reviewed first.
// 4. With session-anchor walk-up (replacing raw PPID), within one CC
//    conversation all Bash calls share an anchor — the two-call dance is
//    one-call from the user's POV (call 1 writes ack, call 2 commits).
// 5. Multi-session friction (genuinely distinct sessions wanting to commit
//    overlapping templates) is bounded: one extra `nit commit` per agent.
//    Acceptable cost for the conceptual cleanup.
//
// If real-world friction at fleet scale becomes painful, re-add behind an
// explicit opt-in flag (`--accept-cross-session-ack` or equivalent) — never
// implicit.

/// Prune ack files whose anchor PID is no longer running.
///
/// Pure housekeeping — with cross-session ack reuse removed, dead-anchor acks
/// are unreachable cruft (only the OWN anchor's ack file is read at commit
/// time). Aggressive pruning is safe and keeps the directory tidy.
pub fn prune_dead_acks() {
    let dir = acks_dir();
    if !dir.exists() {
        return;
    }

    let entries = match fs::read_dir(&dir) {
        Ok(e) => e,
        Err(_) => return,
    };

    for entry in entries.filter_map(|e| e.ok()) {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(stem) = name.strip_suffix(".json") else {
            continue;
        };
        // `<id>@<start>` since 2026-10-18, `<pid>` before.
        let id = stem.split('@').next().unwrap_or(stem);
        let dead = match id.parse::<u32>() {
            Ok(pid) => !is_pid_alive(pid),
            // A named session (NIT_SESSION_ANCHOR): no process to ask, so age decides.
            Err(_) => entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age.as_secs() > 7 * 24 * 3600),
        };
        if dead {
            let _ = fs::remove_file(entry.path());
        }
    }
}

// ---------------------------------------------------------------------------
// Session-intent staged-path store (2026-05-17 keystone)
//
// Mirrors the per-session-anchor ack store. Each session records the
// work-tree-relative paths IT staged via `nit add`, so `nit commit` can scope
// commit + template-deploy to its OWN session's set and never bundle or
// live-deploy a concurrent session's shared-index entries. This is the
// faithful reading of requirements.md US-5 ("commit exactly the explicitly-
// staged paths" — staged BY THIS SESSION) + design.md "No auto-staging — each
// agent accountable for exactly the files they stage". See
// ~/Projects/nit/TODO.md § "Archaeology reframe" + "Session-intent scoping".
//
// Since 2026-10-18 staging lives in a private index per session (session.rs);
// this store is only read, once, to adopt what the earlier nit recorded.
// ---------------------------------------------------------------------------

/// Staged-paths directory: ~/.local/share/nit/staged/
pub fn staged_dir() -> PathBuf {
    nit_data_dir().join("staged")
}

/// Path to a specific anchor's staged-paths file.
pub fn staged_file_path(anchor: u32) -> PathBuf {
    staged_dir().join(format!("{}.json", anchor))
}

/// Read the work-tree-relative paths this anchor recorded as staged.
/// Empty Vec if none (fresh session, or `nit add` never used by this anchor).
pub fn read_session_staged(anchor: u32) -> Vec<String> {
    let stored: Vec<String> = match fs::read_to_string(staged_file_path(anchor)) {
        Ok(c) => serde_json::from_str(&c).unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    // A record written before paths were read with `-z` holds git's quoted
    // form for a name with non-ASCII letters. Read it as the name it means,
    // so a session that staged before an upgrade still owns what it staged.
    stored.iter().map(|p| unquote_c_path(p)).collect()
}

/// Clear an anchor's staged record. Called after a successful commit — the
/// recorded paths are now in git history; the next changeset starts fresh.
/// Idempotent + infallible (mirrors `clear_drift`).
pub fn clear_session_staged(anchor: u32) {
    let _ = fs::remove_file(staged_file_path(anchor));
}

/// Prune staged-record files whose anchor PID is no longer running
/// (mirrors `prune_dead_acks` — pure housekeeping).
pub fn prune_dead_staged() {
    let dir = staged_dir();
    if !dir.exists() {
        return;
    }
    let entries = match fs::read_dir(&dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.filter_map(|e| e.ok()) {
        let name = entry.file_name().to_string_lossy().to_string();
        if let Some(pid_str) = name.strip_suffix(".json")
            && let Ok(pid) = pid_str.parse::<u32>()
            && !is_pid_alive(pid)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Check if a PID is alive using kill(pid, 0).
fn is_pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: kill with signal 0 just checks if the process exists
        // SAFETY: kill(pid, 0) just checks if the process exists
        unsafe { kill(pid as i32, 0) == 0 }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[cfg(unix)]
unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

/// Compute SHA256 hash of content, returned as "sha256:<hex>".
pub fn hash_content(content: &str) -> String {
    hash_bytes(content.as_bytes())
}

pub fn hash_bytes(content: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(content);
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

/// Atomic write: write to temp file in same directory, then rename.
/// Creates parent directories as needed.
fn atomic_write(path: &PathBuf, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("failed to create parent directories");
    }

    let temp_path = path.with_extension("tmp");
    let mut file = fs::File::create(&temp_path).expect("failed to create temp file");
    file.write_all(content.as_bytes())
        .expect("failed to write temp file");
    file.sync_all().expect("failed to sync temp file");
    fs::rename(&temp_path, path).expect("failed to rename temp file");
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Session-intent recording for index mutations
//
// `nit commit` commits only what THIS session recorded as staged. Anything
// that stages without recording is therefore silently dropped from the commit
// — which is what happened on 2026-08-27 when `nit mv` staged both halves of
// a rename and the commit carried neither. These two live here, beside the
// store they write, so EVERY staging path can use the same pair.
//
// `--no-renames` is load-bearing: with rename detection on (git's default)
// a staged rename reports as ONE path (the new one), so the delete half is
// invisible to both the session record and the commit pathspec, and the
// commit lands as a spurious add with the deletion orphaned in the index.
// ---------------------------------------------------------------------------

/// Pure: split git's NUL-separated path list (`-z`).
///
/// `-z` is the only form in which git prints a path as its own bytes. Without
/// it, a name holding a non-ASCII letter, a quote or a control character
/// comes back C-quoted (`"r\303\244k.txt"`), and that string is not a path git
/// takes back: as a pathspec it is refused outright, and with it the whole
/// commit (2026-10-11).
pub fn parse_nul_paths(output: &str) -> Vec<String> {
    output
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(|p| p.to_string())
        .collect()
}

/// Pure: undo git's C-quoting of a path (`"r\303\244k.txt"` → `räk.txt`).
/// A string that is not wrapped in double quotes is returned as it is.
pub fn unquote_c_path(path: &str) -> String {
    let inner = match path
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    {
        Some(inner) if path.len() >= 2 => inner.as_bytes(),
        _ => return path.to_string(),
    };
    let mut out: Vec<u8> = Vec::with_capacity(inner.len());
    let mut i = 0;
    while i < inner.len() {
        if inner[i] != b'\\' || i + 1 >= inner.len() {
            out.push(inner[i]);
            i += 1;
            continue;
        }
        let escaped = inner[i + 1];
        let simple = match escaped {
            b'a' => Some(0x07),
            b'b' => Some(0x08),
            b'f' => Some(0x0c),
            b'n' => Some(b'\n'),
            b'r' => Some(b'\r'),
            b't' => Some(b'\t'),
            b'v' => Some(0x0b),
            b'"' | b'\\' => Some(escaped),
            _ => None,
        };
        if let Some(byte) = simple {
            out.push(byte);
            i += 2;
            continue;
        }
        let octal = inner.get(i + 1..i + 4).filter(|digits| {
            digits.len() == 3
                && digits[0] <= b'3'
                && digits.iter().all(|d| (b'0'..=b'7').contains(d))
        });
        match octal {
            Some(d) => {
                out.push((d[0] - b'0') * 64 + (d[1] - b'0') * 8 + (d[2] - b'0'));
                i += 4;
            }
            None => {
                out.push(b'\\');
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

const STAGED_NAMES: [&str; 5] = ["diff", "--cached", "--name-only", "--no-renames", "-z"];

/// Every staged path (work-tree-root-relative), as its real name.
pub fn staged_paths(
    strategy: &crate::config::GitStrategy,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    crate::git::git_output_with(strategy, &STAGED_NAMES).map(|out| parse_nul_paths(&out))
}

/// Paths still in conflict in a merge that is under way.
pub fn unmerged_paths(
    strategy: &crate::config::GitStrategy,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    crate::git::git_output_with(strategy, &["diff", "--name-only", "--diff-filter=U", "-z"])
        .map(|out| parse_nul_paths(&out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn nul_separated_names_come_back_as_they_are() {
        assert_eq!(
            parse_nul_paths("docs/plain.txt\0docs/räk smörgås.txt\0"),
            vec![
                "docs/plain.txt".to_string(),
                "docs/räk smörgås.txt".to_string()
            ]
        );
        assert!(parse_nul_paths("").is_empty());
    }

    #[test]
    fn a_quoted_name_from_an_older_record_is_read_as_the_name_it_means() {
        // What `git diff --cached --name-only` printed, without -z, for a
        // file whose name holds ä and ö (copied from git's own output).
        assert_eq!(
            unquote_c_path(r#""r\303\244ksm\303\266rg\303\245s.txt""#),
            "räksmörgås.txt"
        );
        assert_eq!(unquote_c_path(r#""a\tb\"c\\d.txt""#), "a\tb\"c\\d.txt");
        assert_eq!(
            unquote_c_path("docs/plain.txt"),
            "docs/plain.txt",
            "an unquoted name is left alone"
        );
        assert_eq!(unquote_c_path("\""), "\"", "a lone quote is a name");
    }

    /// Helper: create a test sync-base/acks environment in a temp dir.
    /// Returns the temp dir (must be kept alive for the test duration).
    /// Overrides the directory functions by using the returned paths directly.
    struct TestEnv {
        _dir: tempfile::TempDir,
        sync_base: PathBuf,
        acks: PathBuf,
    }

    impl TestEnv {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let sync_base = dir.path().join("sync-base");
            let acks = dir.path().join("acks");
            fs::create_dir_all(&sync_base).unwrap();
            fs::create_dir_all(&acks).unwrap();
            TestEnv {
                _dir: dir,
                sync_base,
                acks,
            }
        }

        // Sync-base helpers that operate on the test directory
        fn write_base(&self, rel: &str, content: &str) {
            let path = self.sync_base.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            atomic_write(&path, content);
        }

        fn read_base(&self, rel: &str) -> Option<String> {
            fs::read_to_string(self.sync_base.join(rel)).ok()
        }

        // Ack helpers that operate on the test directory
        fn ack_path(&self, ppid: u32) -> PathBuf {
            self.acks.join(format!("{}.json", ppid))
        }

        fn write_ack_entry(&self, ppid: u32, rel: &str, target_hash: &str, rendered_hash: &str) {
            let path = self.ack_path(ppid);
            let mut acks: HashMap<String, AckEntry> = match fs::read_to_string(&path) {
                Ok(c) => serde_json::from_str(&c).unwrap_or_default(),
                Err(_) => HashMap::new(),
            };
            acks.insert(
                rel.to_string(),
                AckEntry {
                    target_hash: target_hash.to_string(),
                    rendered_hash: rendered_hash.to_string(),
                    timestamp: Utc::now().to_rfc3339(),
                },
            );
            let json = serde_json::to_string_pretty(&acks).unwrap();
            atomic_write(&path, &json);
        }

        fn read_acks_for(&self, ppid: u32) -> HashMap<String, AckEntry> {
            let path = self.ack_path(ppid);
            match fs::read_to_string(&path) {
                Ok(c) => serde_json::from_str(&c).unwrap_or_default(),
                Err(_) => HashMap::new(),
            }
        }

        fn find_cross_session(
            &self,
            rel: &str,
            target_hash: &str,
            rendered_hash: &str,
        ) -> Option<u32> {
            let entries = fs::read_dir(&self.acks).ok()?;
            for entry in entries.filter_map(|e| e.ok()) {
                let name = entry.file_name().to_string_lossy().to_string();
                if let Some(ppid_str) = name.strip_suffix(".json")
                    && let Ok(ppid) = ppid_str.parse::<u32>()
                {
                    let acks = self.read_acks_for(ppid);
                    if let Some(ack) = acks.get(rel)
                        && ack.target_hash == target_hash
                        && ack.rendered_hash == rendered_hash
                    {
                        return Some(ppid);
                    }
                }
            }
            None
        }

        fn prune_dead(&self) {
            let entries = match fs::read_dir(&self.acks) {
                Ok(e) => e,
                Err(_) => return,
            };
            for entry in entries.filter_map(|e| e.ok()) {
                let name = entry.file_name().to_string_lossy().to_string();
                if let Some(ppid_str) = name.strip_suffix(".json")
                    && let Ok(pid) = ppid_str.parse::<u32>()
                    && !is_pid_alive(pid)
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Sync-base tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_sync_base_write_and_read() {
        let env = TestEnv::new();
        env.write_base(".zshenv", "export PATH=/usr/bin\n");
        let content = env.read_base(".zshenv");
        assert_eq!(content, Some("export PATH=/usr/bin\n".to_string()));
    }

    #[test]
    fn test_sync_base_read_nonexistent() {
        let env = TestEnv::new();
        assert_eq!(env.read_base(".nonexistent"), None);
    }

    #[test]
    fn test_sync_base_overwrite() {
        let env = TestEnv::new();
        env.write_base(".zshenv", "old content\n");
        env.write_base(".zshenv", "new content\n");
        assert_eq!(env.read_base(".zshenv"), Some("new content\n".to_string()));
    }

    // ─── Skip notes and the copies of what a deploy replaced ──────────

    #[test]
    fn a_skip_note_in_a_folder_is_listed() {
        // `Library/LaunchAgents/…` is where most templates deploy; the old listing
        // read only the top folder, so a skipped LaunchAgent never reached `nit status`.
        let dir = tempfile::TempDir::new().unwrap();
        for rel in [
            ".zshenv.diff",
            "Library/LaunchAgents/x.plist.diff",
            "stray.txt",
        ] {
            let path = dir.path().join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "+x\n").unwrap();
        }
        assert_eq!(
            list_drifted_files_in(dir.path()),
            [".zshenv", "Library/LaunchAgents/x.plist"]
        );
        assert!(list_drifted_files_in(&dir.path().join("none")).is_empty());
    }

    #[test]
    fn every_replacement_keeps_its_own_copy() {
        let dir = tempfile::TempDir::new().unwrap();
        let rel = "Library/LaunchAgents/x.plist";
        let t0 = Utc::now();
        keep_replaced_in(dir.path(), rel, "+first\n", None, t0).unwrap();
        keep_replaced_in(
            dir.path(),
            rel,
            "+second\n",
            Some(b"bplist00\xff"),
            t0 + chrono::Duration::seconds(1),
        )
        .unwrap();

        let copies = replaced_copies_in(dir.path(), rel);
        let diffs: Vec<&str> = copies.iter().map(|c| c.diff.as_str()).collect();
        assert_eq!(diffs, ["+first\n", "+second\n"], "oldest first, none lost");
        assert!(copies[0].original.is_none());
        let original = copies[1].original.as_ref().unwrap();
        assert_eq!(
            fs::read(original).unwrap(),
            b"bplist00\xff",
            "byte for byte"
        );
    }

    #[test]
    fn a_copy_is_never_written_over() {
        let dir = tempfile::TempDir::new().unwrap();
        let now = Utc::now();
        keep_replaced_in(dir.path(), "f", "+one\n", None, now).unwrap();
        assert!(keep_replaced_in(dir.path(), "f", "+two\n", None, now).is_err());
        assert_eq!(replaced_copies_in(dir.path(), "f")[0].diff, "+one\n");
    }

    #[test]
    fn only_copies_older_than_the_limit_are_pruned() {
        let dir = tempfile::TempDir::new().unwrap();
        let now = Utc::now();
        let old = now - chrono::Duration::days(KEEP_REPLACED_DAYS + 1);
        keep_replaced_in(dir.path(), "a/old", "+old\n", Some(b"\xff"), old).unwrap();
        keep_replaced_in(dir.path(), "a/new", "+new\n", None, now).unwrap();

        let cutoff = now - chrono::Duration::days(KEEP_REPLACED_DAYS);
        assert_eq!(prune_replaced_in(dir.path(), cutoff), 1);
        assert!(replaced_copies_in(dir.path(), "a/old").is_empty());
        assert!(!dir.path().join("a/old").exists(), "no empty folder left");
        assert_eq!(replaced_copies_in(dir.path(), "a/new").len(), 1);
    }

    #[test]
    fn test_ack_write_and_read() {
        let env = TestEnv::new();
        let t_hash = hash_content("target content");
        let r_hash = hash_content("rendered content");
        env.write_ack_entry(12345, ".zshenv", &t_hash, &r_hash);

        let acks = env.read_acks_for(12345);
        assert!(acks.contains_key(".zshenv"));
        let entry = &acks[".zshenv"];
        assert_eq!(entry.target_hash, t_hash);
        assert_eq!(entry.rendered_hash, r_hash);
        assert!(!entry.timestamp.is_empty());
    }

    #[test]
    fn test_ack_read_nonexistent_ppid() {
        let env = TestEnv::new();
        let acks = env.read_acks_for(99999);
        assert!(acks.is_empty());
    }

    #[test]
    fn test_ack_per_ppid_isolation() {
        let env = TestEnv::new();
        let hash_a = hash_content("content A");
        let hash_b = hash_content("content B");
        let rendered = hash_content("rendered");

        env.write_ack_entry(11111, ".zshenv", &hash_a, &rendered);
        env.write_ack_entry(22222, ".zshenv", &hash_b, &rendered);

        let acks_a = env.read_acks_for(11111);
        let acks_b = env.read_acks_for(22222);

        assert_eq!(acks_a[".zshenv"].target_hash, hash_a);
        assert_eq!(acks_b[".zshenv"].target_hash, hash_b);
    }

    #[test]
    fn test_ack_multiple_files_same_ppid() {
        let env = TestEnv::new();
        let h1 = hash_content("c1");
        let h2 = hash_content("c2");
        let r = hash_content("r");

        env.write_ack_entry(12345, ".zshenv", &h1, &r);
        env.write_ack_entry(12345, ".gitconfig", &h2, &r);

        let acks = env.read_acks_for(12345);
        assert_eq!(acks.len(), 2);
        assert!(acks.contains_key(".zshenv"));
        assert!(acks.contains_key(".gitconfig"));
    }

    #[test]
    fn test_ack_atomic_write_produces_valid_json() {
        let env = TestEnv::new();
        let h = hash_content("test");
        env.write_ack_entry(12345, ".zshenv", &h, &h);

        // Read raw file and verify it's valid JSON
        let raw = fs::read_to_string(env.ack_path(12345)).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert!(parsed.is_object());
        assert!(parsed.get(".zshenv").is_some());
    }

    #[test]
    fn test_cross_session_ack_found() {
        let env = TestEnv::new();
        let t_hash = hash_content("target");
        let r_hash = hash_content("rendered");

        env.write_ack_entry(11111, ".zshenv", &t_hash, &r_hash);

        let found = env.find_cross_session(".zshenv", &t_hash, &r_hash);
        assert_eq!(found, Some(11111));
    }

    #[test]
    fn test_cross_session_ack_not_found_different_target_hash() {
        let env = TestEnv::new();
        let t_hash = hash_content("target");
        let r_hash = hash_content("rendered");

        env.write_ack_entry(11111, ".zshenv", &t_hash, &r_hash);

        let different = hash_content("different target");
        let found = env.find_cross_session(".zshenv", &different, &r_hash);
        assert_eq!(found, None);
    }

    #[test]
    fn test_cross_session_ack_not_found_different_rendered_hash() {
        let env = TestEnv::new();
        let t_hash = hash_content("target");
        let r_hash = hash_content("rendered");

        env.write_ack_entry(11111, ".zshenv", &t_hash, &r_hash);

        let different = hash_content("different rendered");
        let found = env.find_cross_session(".zshenv", &t_hash, &different);
        assert_eq!(found, None);
    }

    #[test]
    fn test_cross_session_ack_empty_dir() {
        let env = TestEnv::new();
        let found = env.find_cross_session(".zshenv", "h1", "h2");
        assert_eq!(found, None);
    }

    #[test]
    fn test_prune_dead_acks() {
        let env = TestEnv::new();
        let h = hash_content("test");

        // Use current process PID (always alive and accessible)
        let my_pid = std::process::id();
        env.write_ack_entry(my_pid, ".zshenv", &h, &h);
        // PID 99999999 almost certainly does not exist
        env.write_ack_entry(99999999, ".gitconfig", &h, &h);

        env.prune_dead();

        // Our own PID's ack should survive
        assert!(env.ack_path(my_pid).exists());
        // PID 99999999's ack should be pruned
        assert!(!env.ack_path(99999999).exists());
    }

    #[test]
    fn test_hash_content_deterministic() {
        let h1 = hash_content("hello world");
        let h2 = hash_content("hello world");
        assert_eq!(h1, h2);
        assert!(h1.starts_with("sha256:"));
    }

    #[test]
    fn test_hash_content_different_inputs() {
        let h1 = hash_content("hello");
        let h2 = hash_content("world");
        assert_ne!(h1, h2);
    }

    #[test]
    fn test_hash_content_empty_string() {
        let h = hash_content("");
        assert!(h.starts_with("sha256:"));
        // SHA256 of empty string is well-known
        assert_eq!(
            h,
            "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    // -----------------------------------------------------------------------
    // Integration: public API tests (use real paths via nit_data_dir)
    // These use unique suffixes to avoid interfering with real data.
    // -----------------------------------------------------------------------

    #[test]
    fn test_public_api_nit_data_dir() {
        let dir = nit_data_dir();
        assert!(dir.to_string_lossy().contains(".local/share/nit"));
    }

    #[test]
    fn test_public_api_sync_base_dir() {
        let dir = sync_base_dir();
        assert!(dir.to_string_lossy().ends_with("sync-base"));
    }

    #[test]
    fn test_public_api_drift_dir() {
        let dir = drift_dir();
        assert!(dir.to_string_lossy().ends_with("drift"));
    }

    #[test]
    fn test_public_api_acks_dir() {
        let dir = acks_dir();
        assert!(dir.to_string_lossy().ends_with("acks"));
    }

    #[test]
    fn test_get_ppid_returns_nonzero() {
        let ppid = get_ppid();
        assert!(ppid > 0);
    }

    #[test]
    fn test_ack_entry_serialization_roundtrip() {
        let entry = AckEntry {
            target_hash: "sha256:abc123".to_string(),
            rendered_hash: "sha256:def456".to_string(),
            timestamp: "2026-03-24T10:30:00Z".to_string(),
        };
        let json = serde_json::to_string(&entry).unwrap();
        let parsed: AckEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(entry, parsed);
    }

    // ── Session-intent staged store (2026-05-17 keystone) ─────────────────
}
