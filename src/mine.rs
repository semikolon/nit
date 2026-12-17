//! `nit add --mine <file>`: stage only the lines this session wrote (2026-12-01).
//!
//! Several sessions edit one file in the one work tree (a shared TODO, a strategy
//! doc), and each should commit its own lines. `nit add <file>` stages the whole
//! file, the other sessions' unfinished lines included. git's own answer is
//! `git add -p`, which asks at a terminal; nit never prompts, so this is that
//! staging without the prompt: the changed lines are told apart by evidence.
//!
//! The evidence is the session's own tool calls, read from its Claude Code
//! transcript (the drift queue reads the same files to say who edited what):
//! - an editing tool call on the file gives the exact lines it added and removed,
//!   and names the whole line when it replaced part of one (`PART`);
//! - a shell command that names the file and holds a changed line's text (a
//!   Python or sed edit) counts when at least four fifths of the line's four-word
//!   runs stand in the command. Measured on 2026-12-01 against real commits: of
//!   205 lines other sessions added to a shared file, this session's transcript
//!   claimed none, and of its own lines it found all but the shortest, which the
//!   neighbour rule below takes.
//!
//! nit still calls no model and reads no other session's work: the rule is text
//! matching, and what it leaves is said on stderr. `--with <text>` names lines by
//! hand, for an agent whose transcript nit cannot read.
//!
//! A removal is never staged without its replacement: where a change puts lines
//! in and none is the session's, a line it takes out needs a record of the
//! removal itself. Where the rule is wrong and what that costs: the design doc,
//! § Staging only this session's lines.
//!
//! What gets staged is always HEAD's version plus this session's lines as they
//! stand in the work tree. The lines are remembered (the *selection*), so when
//! another commit changes the file before this session commits, the same lines
//! are staged again on the new version instead of the commit being refused.

use serde::{Deserialize, Serialize};
use similar::{ChangeTag, DiffTag, TextDiff};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// A changed line shorter than this says too little to be told apart by its
/// text (`}`, `fi`, a blank line): it goes with its neighbours.
const SHORT: usize = 8;
/// The share of a line's four-word runs a shell command must hold.
const COVERAGE: f64 = 0.8;
const RUN: usize = 4;
/// An editing call may replace only part of a line, so the first and last line
/// of its text can be pieces of a line. A piece this long or longer names the
/// line that holds it.
const PART: usize = 16;

/// The lines of one file a session staged as its own, by their text.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Selection {
    #[serde(default)]
    pub added: Vec<String>,
    #[serde(default)]
    pub removed: Vec<String>,
    /// Lines taken only because they stood beside the session's own (see
    /// `Evidence::added_again`); they are found again on the same condition.
    #[serde(default)]
    pub added_again: Vec<String>,
    #[serde(default)]
    pub removed_again: Vec<String>,
}

/// What a session's tool calls say about one file.
#[derive(Default, Debug)]
pub struct Evidence {
    /// Lines an editing tool call wrote into the file.
    pub added: HashSet<String>,
    /// Lines an editing tool call took out of it.
    pub removed: HashSet<String>,
    /// Lines an editing tool call wrote although its old text held the same
    /// text already: the body of a second, similar branch. Such a text does not
    /// say alone whose the line is, so it counts only in a stretch of change
    /// that holds a line which does (`take_again`).
    pub added_again: HashSet<String>,
    /// The same for lines a call took out while its new text still holds them.
    pub removed_again: HashSet<String>,
    /// The first and last line of an edit's new text, which may be a piece of a
    /// line: a changed line holding one is the session's.
    pub added_parts: Vec<String>,
    /// The same for the text an edit replaced.
    pub removed_parts: Vec<String>,
    /// Shell commands naming the file, normalised twice: literals joined
    /// (`normalize_command`) and as written (`normalize_plain`).
    pub commands: Vec<String>,
    /// `s/old/new/` substitutions in those commands (sed, perl): a line holding
    /// `new` is the session's when the line with `old` in its place is.
    pub subs: Vec<(String, String)>,
    /// Text given with `--with`: a changed line holding one of these is taken.
    pub with: Vec<String>,
}

impl Evidence {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.removed.is_empty()
            && self.added_again.is_empty()
            && self.removed_again.is_empty()
            && self.commands.is_empty()
            && self.with.is_empty()
    }
}

/// How changed lines are told apart: by evidence when staging, by the stored
/// selection when the same lines are staged again on a newer HEAD.
pub enum Judge<'a> {
    Evidence(&'a Evidence),
    Exact(&'a Selection),
}

pub struct Derived {
    /// HEAD's version plus this session's lines.
    pub text: String,
    pub selection: Selection,
    /// Changed lines taken (added lines kept, removed lines dropped).
    pub taken: usize,
    /// Changed lines left for whoever wrote them.
    pub left: usize,
}

fn key(line: &str) -> &str {
    line.trim_end_matches(['\n', '\r'])
}

fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn runs(squeezed: &str) -> Vec<String> {
    let words: Vec<&str> = squeezed.split(' ').collect();
    if words.len() < RUN {
        return Vec::new();
    }
    (0..=words.len() - RUN)
        .map(|i| words[i..i + RUN].join(" "))
        .collect()
}

/// A shell command as the text it writes: adjacent string literals joined
/// (`"one " <newline> "two"` reads `one two`), the common escapes undone, white
/// space squeezed. Without the join a long line built from pieces is not found.
pub fn normalize_command(command: &str) -> String {
    let chars: Vec<char> = command.chars().collect();
    let mut out = String::with_capacity(command.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' {
            let mut j = i + 1;
            let mut newline = false;
            while j < chars.len() && chars[j].is_whitespace() {
                newline |= chars[j] == '\n';
                j += 1;
            }
            if newline && j < chars.len() && matches!(chars[j], 'r' | 'f' | 'b') {
                j += 1;
            }
            if newline && j < chars.len() && (chars[j] == '"' || chars[j] == '\'') {
                i = j + 1;
                continue;
            }
        }
        if c == '\\' && i + 1 < chars.len() && matches!(chars[i + 1], '"' | '\'' | '\\') {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        out.push(c);
        i += 1;
    }
    squeeze(&out)
}

/// A shell command as written: the common escapes undone, white space
/// squeezed, string literals left as they are. The joined form above removes the
/// quotes where a literal continues on the next line, so a line that is itself
/// one literal (`    "trigger."` closing a string built from pieces) is found
/// only in this form (2026-12-05: five lines of a Python block were left so).
pub fn normalize_plain(command: &str) -> String {
    let chars: Vec<char> = command.chars().collect();
    let mut out = String::with_capacity(command.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() && matches!(chars[i + 1], '"' | '\'' | '\\') {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    squeeze(&out)
}

/// The `s/old/new/` substitutions a command holds (sed, `perl -pe`), with the
/// common escapes undone. A pattern with regex syntax beyond escaped literals
/// (`*`, `[`, `^`, a group) is skipped: its text says nothing exact about a line.
pub fn substitutions(command: &str) -> Vec<(String, String)> {
    const DELIMS: &str = "#/|,:@!";
    let c: Vec<char> = command.chars().collect();
    let mut out = Vec::new();
    let field = |start: usize, d: char| -> Option<(String, usize, bool)> {
        let (mut i, mut f, mut special) = (start, String::new(), false);
        while i < c.len() {
            if c[i] == '\\' && i + 1 < c.len() {
                f.push(c[i + 1]);
                i += 2;
                continue;
            }
            if c[i] == d {
                return Some((f, i, special));
            }
            special |= "*[]^$(){}+?|&".contains(c[i]) && c[i] != d;
            f.push(c[i]);
            i += 1;
        }
        None
    };
    let mut i = 0;
    while i + 1 < c.len() {
        let starts = c[i] == 's'
            && DELIMS.contains(c[i + 1])
            && (i == 0 || matches!(c[i - 1], '\'' | '"' | ' ' | ';' | '\n' | '{'));
        if starts {
            let d = c[i + 1];
            if let Some((old, e1, s1)) = field(i + 2, d)
                && let Some((new, e2, s2)) = field(e1 + 1, d)
            {
                if !old.is_empty() && !s1 && !s2 {
                    out.push((old, new));
                }
                i = e2 + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn held_by(text: &str, commands: &[String]) -> bool {
    if text.len() < SHORT {
        return false;
    }
    if commands.iter().any(|c| c.contains(text)) {
        return true;
    }
    let all = runs(text);
    if all.is_empty() {
        return false;
    }
    let held = all
        .iter()
        .filter(|r| commands.iter().any(|c| c.contains(r.as_str())))
        .count();
    held as f64 / all.len() as f64 >= COVERAGE
}

/// Does a shell command hold this line? Either the line itself, or, for a line
/// that reworks one of the lines the change replaced (`beside`), the part of it
/// that is new: a clause appended to an old sentence is in the command, the old
/// sentence is not.
fn in_commands(line: &str, beside: &[String], commands: &[String]) -> bool {
    let text = squeeze(line);
    if commands.is_empty() {
        return false;
    }
    if held_by(&text, commands) {
        return true;
    }
    let new: Vec<char> = text.chars().collect();
    let mut best = (0usize, 0usize);
    for old in beside {
        let old: Vec<char> = old.chars().collect();
        let pre = new.iter().zip(&old).take_while(|(a, b)| a == b).count();
        let room = new.len().min(old.len()) - pre;
        let suf = new
            .iter()
            .rev()
            .zip(old.iter().rev())
            .take(room)
            .take_while(|(a, b)| a == b)
            .count();
        if pre + suf > best.0 + best.1 {
            best = (pre, suf);
        }
    }
    // Only a line that is mostly an old one counts as a rework of it.
    if (best.0 + best.1) * 3 < new.len() {
        return false;
    }
    let fresh: String = new[best.0..new.len() - best.1].iter().collect();
    held_by(fresh.trim(), commands)
}

impl Judge<'_> {
    /// Did the session write (or take out) a line with this text while the same
    /// text stood elsewhere in that edit?
    fn again(&self, line: &str, adding: bool) -> bool {
        let k = key(line);
        match (self, adding) {
            (Judge::Exact(sel), true) => sel.added_again.iter().any(|a| a == k),
            (Judge::Exact(sel), false) => sel.removed_again.iter().any(|a| a == k),
            (Judge::Evidence(ev), true) => ev.added_again.contains(k),
            (Judge::Evidence(ev), false) => ev.removed_again.contains(k),
        }
    }

    /// Is this added line the session's? `None` for a line too short to say.
    fn added(&self, line: &str, beside: &[String]) -> Option<bool> {
        let k = key(line);
        if k.trim().len() < SHORT {
            return None;
        }
        Some(match self {
            Judge::Exact(sel) => sel.added.iter().any(|a| a == k),
            Judge::Evidence(ev) => {
                ev.added.contains(k)
                    || ev.added_parts.iter().any(|p| k.contains(p.as_str()))
                    || ev.with.iter().any(|w| k.contains(w.as_str()))
                    || in_commands(k, beside, &ev.commands)
                    || ev.subs.iter().any(|(old, new)| {
                        !new.is_empty()
                            && k.contains(new.as_str())
                            && in_commands(&k.replacen(new.as_str(), old, 1), &[], &ev.commands)
                    })
            }
        })
    }

    fn removed(&self, line: &str) -> Option<bool> {
        let k = key(line);
        if k.trim().len() < SHORT {
            return None;
        }
        Some(match self {
            Judge::Exact(sel) => sel.removed.iter().any(|a| a == k),
            Judge::Evidence(ev) => {
                ev.removed.contains(k)
                    || ev.removed_parts.iter().any(|p| k.contains(p.as_str()))
                    || ev.with.iter().any(|w| k.contains(w.as_str()))
                    || in_commands(k, &[], &ev.commands)
            }
        })
    }

    /// Did the session take this line out, by a record of the removal itself? A
    /// shell command that holds a line's text may be the one that wrote the line
    /// earlier, so it does not count here.
    fn removed_surely(&self, line: &str) -> bool {
        let k = key(line);
        match self {
            Judge::Exact(sel) => sel.removed.iter().any(|a| a == k),
            Judge::Evidence(ev) => {
                ev.removed.contains(k)
                    || ev.removed_parts.iter().any(|p| k.contains(p.as_str()))
                    || ev.with.iter().any(|w| k.contains(w.as_str()))
            }
        }
    }

    /// A short line with no neighbour to go by: only an exact record of it counts.
    fn short_alone(&self, line: &str, adding: bool) -> bool {
        let k = key(line);
        if k.trim().is_empty() {
            return false;
        }
        match (self, adding) {
            (Judge::Exact(sel), true) => sel.added.iter().any(|a| a == k),
            (Judge::Exact(sel), false) => sel.removed.iter().any(|a| a == k),
            (Judge::Evidence(ev), true) => ev.added.contains(k),
            (Judge::Evidence(ev), false) => ev.removed.contains(k),
        }
    }
}

/// In a stretch of change that holds a line of the session's, the lines its
/// edits wrote or took out a second time are its own too (2026-12-17: an `elif`
/// with the same body as the `if` above it was staged without four of its
/// lines, and what was staged still parsed). `again` says which lines those
/// are; a stretch with no line of the session's keeps its verdicts.
fn take_again(verdicts: &mut [Option<bool>], again: &[bool]) {
    if !verdicts.contains(&Some(true)) {
        return;
    }
    for (verdict, again) in verdicts.iter_mut().zip(again) {
        if *verdict == Some(false) && *again {
            *verdict = Some(true);
        }
    }
}

/// Short lines take the verdict of the nearest line that has one (the one
/// before first), so a closing brace follows the block it closes.
fn settle(verdicts: &[Option<bool>]) -> Vec<Option<bool>> {
    (0..verdicts.len())
        .map(|i| {
            verdicts[i].or_else(|| {
                verdicts[..i]
                    .iter()
                    .rev()
                    .find_map(|v| *v)
                    .or_else(|| verdicts[i + 1..].iter().find_map(|v| *v))
            })
        })
        .collect()
}

/// HEAD's version of a file plus the session's lines from the work tree.
pub fn derive(head: &str, work: &str, judge: &Judge) -> Derived {
    derive_with(head, work, judge, false)
}

/// `derive`, and with `between` an added line that stands between two of the
/// session's lines in one stretch of change is taken too. Used only when the
/// file's own parser says the plain result is broken and the work tree is not
/// (`Session::stage_mine`): in a prose file a line between two of this
/// session's may be another session's item.
pub fn derive_with(head: &str, work: &str, judge: &Judge, between: bool) -> Derived {
    let diff = TextDiff::from_lines(head, work);
    let old = diff.old_slices();
    let new = diff.new_slices();

    // Changes as groups: the old lines one stretch of change takes out and the
    // new lines it puts in (either may be empty).
    let mut groups: Vec<(std::ops::Range<usize>, std::ops::Range<usize>, bool)> = Vec::new();
    for op in diff.ops() {
        let (tag, o, n) = op.as_tag_tuple();
        let equal = tag == DiffTag::Equal;
        match groups.last_mut() {
            Some((go, gn, false)) if !equal => {
                go.end = o.end;
                gn.end = n.end;
            }
            _ => groups.push((o, n, equal)),
        }
    }

    let mut text = String::with_capacity(head.len() + work.len());
    let mut selection = Selection::default();
    let (mut taken, mut left) = (0, 0);
    for (o, n, equal) in groups {
        if equal {
            old[o].iter().for_each(|l| push_line(&mut text, l));
            continue;
        }
        let beside: Vec<String> = old[o.clone()].iter().map(|l| squeeze(l)).collect();
        let ins: Vec<&str> = new[n].to_vec();
        let del: Vec<&str> = old[o].to_vec();

        let alone: Vec<Option<bool>> = ins.iter().map(|l| judge.added(l, &beside)).collect();
        let again: Vec<bool> = ins.iter().map(|l| judge.again(l, true)).collect();
        let mut raw = alone.clone();
        take_again(&mut raw, &again);
        let mut add: Vec<bool> = if raw.iter().all(Option::is_none) {
            ins.iter().map(|l| judge.short_alone(l, true)).collect()
        } else {
            settle(&raw).into_iter().map(|v| v == Some(true)).collect()
        };
        if between {
            let first = add.iter().position(|a| *a);
            let last = add.iter().rposition(|a| *a);
            if let (Some(f), Some(l)) = (first, last) {
                add[f..=l].iter_mut().for_each(|a| *a = true);
            }
        }

        // Whoever wrote every line a change puts in also took out the lines it
        // replaced. Otherwise each removed line is judged by its own text.
        // Where a change puts lines in and none of them is the session's, a line
        // it takes out is dropped only on a record of that removal: staging the
        // removal without its replacement would commit the line's deletion.
        let replaced_whole = !ins.is_empty() && add.iter().all(|a| *a);
        let none_taken = !ins.is_empty() && !add.iter().any(|a| *a);
        let drop: Vec<bool> = if replaced_whole {
            vec![true; del.len()]
        } else if none_taken {
            del.iter().map(|l| judge.removed_surely(l)).collect()
        } else {
            let mut raw: Vec<Option<bool>> = del.iter().map(|l| judge.removed(l)).collect();
            let again: Vec<bool> = del.iter().map(|l| judge.again(l, false)).collect();
            take_again(&mut raw, &again);
            if raw.iter().all(Option::is_none) {
                del.iter().map(|l| judge.short_alone(l, false)).collect()
            } else {
                settle(&raw).into_iter().map(|v| v == Some(true)).collect()
            }
        };

        for (line, gone) in del.iter().zip(&drop) {
            if *gone {
                let only_again = judge.removed(line) == Some(false) && judge.again(line, false);
                let list = if only_again {
                    &mut selection.removed_again
                } else {
                    &mut selection.removed
                };
                list.push(key(line).to_string());
                taken += 1;
            } else {
                push_line(&mut text, line);
                left += 1;
            }
        }
        for (i, (line, mine)) in ins.iter().zip(&add).enumerate() {
            if *mine {
                push_line(&mut text, line);
                let list = if alone[i] == Some(false) && again[i] {
                    &mut selection.added_again
                } else {
                    &mut selection.added
                };
                list.push(key(line).to_string());
                taken += 1;
            } else {
                left += 1;
            }
        }
    }
    Derived {
        text,
        selection,
        taken,
        left,
    }
}

/// Does this text parse as the kind of file `rel` is? `None` when nit has no
/// parser for it or the parser cannot be run. Python and shell files (by
/// extension or by the `#!` line) are checked by `python3` and `bash -n`/`zsh -n`,
/// JSON and TOML in process. Used to refuse a staged version of a file that its
/// own parser rejects while the work tree's version passes.
pub fn parses(rel: &str, text: &str) -> Option<bool> {
    let ext = Path::new(rel)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let shebang = text
        .lines()
        .next()
        .filter(|l| l.starts_with("#!"))
        .unwrap_or("");
    let external = |program: &str, args: &[&str]| -> Option<bool> {
        use std::io::Write;
        let mut child = std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        child.stdin.take()?.write_all(text.as_bytes()).ok()?;
        Some(child.wait().ok()?.success())
    };
    match ext.as_str() {
        "json" => Some(serde_json::from_str::<serde_json::Value>(text).is_ok()),
        "toml" => Some(toml::from_str::<toml::Value>(text).is_ok()),
        "py" => external(
            "python3",
            &["-I", "-c", "import ast,sys; ast.parse(sys.stdin.read())"],
        ),
        "sh" | "bash" => external("bash", &["-n"]),
        "zsh" => external("zsh", &["-n"]),
        "" if shebang.contains("python") => external(
            "python3",
            &["-I", "-c", "import ast,sys; ast.parse(sys.stdin.read())"],
        ),
        "" if shebang.contains("zsh") => external("zsh", &["-n"]),
        "" if shebang.contains("bash") || shebang.ends_with("/sh") || shebang.ends_with(" sh") => {
            external("bash", &["-n"])
        }
        _ => None,
    }
}

/// The first few lines `derive` left, for a message.
pub fn left_lines(head: &str, work: &str, staged: &str) -> Vec<String> {
    let in_staged: HashSet<&str> = staged.lines().collect();
    let in_head: HashSet<&str> = head.lines().collect();
    work.lines()
        .filter(|l| !in_staged.contains(l) && !in_head.contains(l))
        .take(3)
        .map(|l| {
            let t = l.trim();
            if t.chars().count() > 60 {
                format!("{}…", t.chars().take(60).collect::<String>())
            } else {
                t.to_string()
            }
        })
        .collect()
}

/// A line keeps the ending it had. One that was its file's last and had none
/// gets a newline when another line follows it here, or the two would run together.
fn push_line(text: &mut String, line: &str) {
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(line);
}

// ─── evidence from a transcript ─────────────────────────────────────────────

/// The ways a command names a path under the home folder.
fn spellings(abs: &Path, home: &Path) -> Vec<String> {
    let mut out = vec![abs.to_string_lossy().to_string()];
    if let Ok(rel) = abs.strip_prefix(home) {
        let rel = rel.to_string_lossy();
        out.push(format!("~/{rel}"));
        out.push(format!("$HOME/{rel}"));
        out.push(rel.to_string());
    }
    out
}

fn names_file(command: &str, abs: &Path, home: &Path) -> bool {
    if spellings(abs, home)
        .iter()
        .any(|s| command.contains(s.as_str()))
    {
        return true;
    }
    // `cd ~/dir && python3 … 'file.py'`: the file by its name, the folder by a path.
    match (abs.file_name(), abs.parent()) {
        (Some(name), Some(dir)) => {
            command.contains(name.to_string_lossy().as_ref())
                && spellings(dir, home)
                    .iter()
                    .take(3)
                    .any(|s| command.contains(s.as_str()))
        }
        _ => false,
    }
}

/// The first and last line of `text` that `other` lacks and that are long
/// enough to name the line they are a piece of.
fn parts(text: &str, other: &HashSet<&str>) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = Vec::new();
    for l in [lines.first(), lines.last()].into_iter().flatten() {
        let t = l.trim();
        if t.len() >= PART && !other.contains(l) && !out.iter().any(|o| o == t) {
            out.push(t.to_string());
        }
    }
    out
}

fn note_edit(ev: &mut Evidence, old: &str, new: &str) {
    let old_seq: Vec<&str> = old.lines().collect();
    let new_seq: Vec<&str> = new.lines().collect();
    let old_lines: HashSet<&str> = old_seq.iter().copied().collect();
    let new_lines: HashSet<&str> = new_seq.iter().copied().collect();
    // A replacement inside a file can start and end in the middle of a line; a
    // whole file written (`old` empty) holds whole lines only.
    if !old.is_empty() {
        ev.added_parts.extend(parts(new, &old_lines));
        ev.removed_parts.extend(parts(old, &new_lines));
    }
    // By position in the edit, not by text alone: a line the edit adds may read
    // exactly like a line that was in its old text already.
    for change in TextDiff::from_slices(&old_seq, &new_seq).iter_all_changes() {
        let line = change.value();
        let set = match change.tag() {
            ChangeTag::Equal => continue,
            ChangeTag::Insert if old_lines.contains(line) => &mut ev.added_again,
            ChangeTag::Insert => &mut ev.added,
            ChangeTag::Delete if new_lines.contains(line) => &mut ev.removed_again,
            ChangeTag::Delete => &mut ev.removed,
        };
        set.insert(line.to_string());
    }
}

/// What one transcript line says about the file, if it is an assistant message
/// with tool calls.
pub fn evidence_on_line(line: &str, abs: &Path, home: &Path, ev: &mut Evidence) {
    let name = match abs.file_name() {
        Some(n) => n.to_string_lossy().to_string(),
        None => return,
    };
    if !line.contains("tool_use") || !line.contains(&name) {
        return;
    }
    let v: serde_json::Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return,
    };
    if v.get("type").and_then(|t| t.as_str()) != Some("assistant") {
        return;
    }
    let Some(blocks) = v.pointer("/message/content").and_then(|c| c.as_array()) else {
        return;
    };
    let abs_text = abs.to_string_lossy();
    for b in blocks {
        if b.get("type").and_then(|t| t.as_str()) != Some("tool_use") {
            continue;
        }
        let Some(input) = b.get("input") else {
            continue;
        };
        let text = |k: &str| input.get(k).and_then(|s| s.as_str()).unwrap_or("");
        match b.get("name").and_then(|n| n.as_str()).unwrap_or("") {
            "Edit" | "Write" | "MultiEdit" if text("file_path") == abs_text => {
                if let Some(edits) = input.get("edits").and_then(|e| e.as_array()) {
                    for e in edits {
                        let part = |k: &str| e.get(k).and_then(|s| s.as_str()).unwrap_or("");
                        note_edit(ev, part("old_string"), part("new_string"));
                    }
                } else if input.get("content").is_some() {
                    note_edit(ev, "", text("content"));
                } else {
                    note_edit(ev, text("old_string"), text("new_string"));
                }
            }
            "Bash" => {
                let command = text("command");
                if names_file(command, abs, home) {
                    let joined = normalize_command(command);
                    let plain = normalize_plain(command);
                    if plain != joined {
                        ev.commands.push(plain);
                    }
                    ev.commands.push(joined);
                    ev.subs.extend(substitutions(command));
                }
            }
            _ => {}
        }
    }
}

pub fn evidence(transcripts: &[PathBuf], abs: &Path, home: &Path, with: &[String]) -> Evidence {
    let mut ev = Evidence {
        with: with.to_vec(),
        ..Evidence::default()
    };
    for t in transcripts {
        let Ok(bytes) = std::fs::read(t) else {
            continue;
        };
        for line in String::from_utf8_lossy(&bytes).lines() {
            evidence_on_line(line, abs, home, &mut ev);
        }
    }
    ev
}

/// The transcripts of the session with this id (the process id nit knows it
/// by): Claude Code's record `~/.claude/sessions/<pid>.json` names the session,
/// whose transcript and helpers' transcripts sit under `~/.claude/projects`.
/// `NIT_SESSION_TRANSCRIPT` names one file instead (tests, other agents).
pub fn session_transcripts(session_id: &str, home: &Path) -> Vec<PathBuf> {
    if let Ok(path) = std::env::var("NIT_SESSION_TRANSCRIPT") {
        return if path.trim().is_empty() {
            Vec::new()
        } else {
            vec![PathBuf::from(path)]
        };
    }
    let record = home
        .join(".claude/sessions")
        .join(format!("{session_id}.json"));
    let Some(sid) = std::fs::read_to_string(record)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| {
            v.get("sessionId")
                .and_then(|s| s.as_str())
                .map(String::from)
        })
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let Ok(projects) = std::fs::read_dir(home.join(".claude/projects")) else {
        return out;
    };
    for project in projects.filter_map(Result::ok) {
        let main = project.path().join(format!("{sid}.jsonl"));
        if main.is_file() {
            out.push(main);
        }
        let helpers = project.path().join(&sid);
        if helpers.is_dir() {
            out.extend(
                walkdir::WalkDir::new(helpers)
                    .into_iter()
                    .filter_map(Result::ok)
                    .map(|e| e.into_path())
                    .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("jsonl")),
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exact(added: &[&str], removed: &[&str]) -> Selection {
        Selection {
            added: added.iter().map(|s| s.to_string()).collect(),
            removed: removed.iter().map(|s| s.to_string()).collect(),
            ..Selection::default()
        }
    }

    fn with_edit(old: &str, new: &str) -> Evidence {
        let mut ev = Evidence::default();
        note_edit(&mut ev, old, new);
        ev
    }

    #[test]
    fn of_two_sessions_lines_added_side_by_side_only_this_ones_are_taken() {
        let head = "- [ ] an older item\n";
        let work =
            "- [ ] an older item\n- [ ] the other session's item\n- [ ] this session's item\n";
        let ev = with_edit("", "- [ ] this session's item");
        let d = derive(head, work, &Judge::Evidence(&ev));
        assert_eq!(d.text, "- [ ] an older item\n- [ ] this session's item\n");
        assert_eq!((d.taken, d.left), (1, 1));
        assert_eq!(d.selection.added, vec!["- [ ] this session's item"]);
    }

    #[test]
    fn a_reworded_line_is_taken_with_the_line_it_replaced() {
        let head = "one\nthe pin is moved and the fleet follows at night\nthree\n";
        let work = "one\nthe pin is moved and the fleet follows at night; run the trigger there too\nthree\n";
        // The edit was a shell command holding only the words that are new.
        let ev = Evidence {
            commands: vec![normalize_command(
                "python3 - <<'EOF'\ns=s.replace(old, old+'; run the trigger there too')\nEOF",
            )],
            ..Evidence::default()
        };
        let d = derive(head, work, &Judge::Evidence(&ev));
        assert_eq!(d.text, work);
        assert_eq!((d.taken, d.left), (2, 0));
    }

    #[test]
    fn an_edit_of_part_of_a_line_takes_the_whole_line() {
        // The edit call of 2026-12-01 that showed the gap: its texts are the start of a long line.
        let old = "- [ ] (2026-12-01, a stale fact; write it once the new nit is rolled out) **the canonical wrapper map**";
        let new = "- [ ] (2026-12-01, a stale fact; the Mac runs the new nit, Darwin from its next nightly sync) **the canonical wrapper map**";
        let rest = ": replace the partial staging phrase with the new command\n";
        let head = format!("above\n{old}{rest}below\n");
        let work = format!("above\n{new}{rest}below\n");
        let ev = with_edit(old, new);
        let d = derive(&head, &work, &Judge::Evidence(&ev));
        assert_eq!(d.text, work);
        assert_eq!((d.taken, d.left), (2, 0));
    }

    #[test]
    fn a_removal_is_not_staged_without_the_line_that_replaced_it() {
        // This session wrote the old line with a shell command, so the command holds its text.
        // Another session reworded the line. Staging the removal alone would commit its deletion.
        let head = "above\n- [ ] the queued line as this session first wrote it here\nbelow\n";
        let work = "above\n- [ ] the queued line, reworded by somebody else since then\nbelow\n";
        let ev = Evidence {
            commands: vec![normalize_command(
                "python3 - <<'EOF'\ns += '- [ ] the queued line as this session first wrote it here'\nEOF",
            )],
            ..Evidence::default()
        };
        let d = derive(head, work, &Judge::Evidence(&ev));
        assert_eq!(d.text, head);
        assert_eq!((d.taken, d.left), (0, 2));
    }

    #[test]
    fn short_lines_go_with_the_lines_beside_them() {
        let head = "fn a() {}\n";
        let work = "fn a() {}\n\nfn written_by_this_session() {\n    body_of_the_function();\n}\n";
        let ev = with_edit(
            "",
            "fn written_by_this_session() {\n    body_of_the_function();",
        );
        let d = derive(head, work, &Judge::Evidence(&ev));
        assert_eq!(d.text, work, "the blank line and the brace come along");
        assert_eq!(d.left, 0);
    }

    #[test]
    fn a_short_line_among_another_sessions_lines_is_left() {
        let head = "start of the file\n";
        let work = "start of the file\nif another_session_wrote_this; then\nfi\n";
        let ev = with_edit("", "fi\nsomething this session wrote elsewhere");
        let d = derive(head, work, &Judge::Evidence(&ev));
        assert_eq!(d.text, head);
        assert_eq!(d.taken, 0);
    }

    #[test]
    fn a_line_another_session_removed_stays() {
        let head = "kept line number one\nremoved by the other session\nkept line number two\n";
        let work = "kept line number one\nkept line number two\nadded by this session here\n";
        let ev = with_edit("", "added by this session here");
        let d = derive(head, work, &Judge::Evidence(&ev));
        assert_eq!(
            d.text,
            "kept line number one\nremoved by the other session\nkept line number two\nadded by this session here\n"
        );
        assert_eq!((d.taken, d.left), (1, 1));
    }

    #[test]
    fn the_same_lines_are_found_again_on_a_newer_head() {
        // Staged on an older HEAD; since then the other session's item was committed.
        let sel = exact(&["- [ ] this session's item"], &[]);
        let head = "- [ ] an older item\n- [ ] the other session's item\n";
        let work = "- [ ] an older item\n- [ ] the other session's item\n- [ ] this session's item\n- [ ] a third session's item\n";
        let d = derive(head, work, &Judge::Exact(&sel));
        assert_eq!(
            d.text,
            "- [ ] an older item\n- [ ] the other session's item\n- [ ] this session's item\n"
        );
        assert_eq!((d.taken, d.left), (1, 1));
    }

    #[test]
    fn lines_already_committed_by_someone_else_leave_nothing_to_stage() {
        let sel = exact(&["- [ ] this session's item"], &[]);
        let both = "- [ ] an older item\n- [ ] this session's item\n";
        let d = derive(both, both, &Judge::Exact(&sel));
        assert_eq!((d.taken, d.text.as_str()), (0, both));
    }

    #[test]
    fn a_last_line_without_a_newline_does_not_run_into_the_next() {
        let head = "the only line, with no newline at its end";
        let work = "the only line, with no newline at its end\nadded by this session here\n";
        let ev = with_edit("", "added by this session here");
        let d = derive(head, work, &Judge::Evidence(&ev));
        assert_eq!(d.text, work);
    }

    #[test]
    fn text_given_by_hand_names_a_line() {
        let head = "alpha line in the file\n";
        let work = "alpha line in the file\nbeta line from a script\ngamma line from elsewhere\n";
        let ev = Evidence {
            with: vec!["beta line".to_string()],
            ..Evidence::default()
        };
        let d = derive(head, work, &Judge::Evidence(&ev));
        assert_eq!(d.text, "alpha line in the file\nbeta line from a script\n");
    }

    #[test]
    fn a_command_is_read_as_the_text_it_writes() {
        let command = "line = (\"- [ ] **a rebuilt nit is a \"\n        \"new binary to the guard**\")\ns = s.replace(a, a + \\\"quoted\\\")";
        let n = normalize_command(command);
        assert!(
            n.contains("a rebuilt nit is a new binary to the guard"),
            "{n}"
        );
        assert!(n.contains("a + \"quoted\""), "{n}");
    }

    #[test]
    fn a_line_only_quoted_in_part_is_not_this_sessions() {
        // An anchor: the start of another session's long line, named to insert after it.
        let theirs = "- [ ] **Name the guard in the queued line** (the hook exists since its header says so): the line shrinks to one clause naming the guard";
        let ev = Evidence {
            commands: vec![normalize_command(
                "anchor = '- [ ] **Name the guard in the queued line**'\ns = s.replace(anchor, mine + anchor)",
            )],
            ..Evidence::default()
        };
        let d = derive("top\n", &format!("top\n{theirs}\n"), &Judge::Evidence(&ev));
        assert_eq!(d.taken, 0);
    }

    #[test]
    fn a_line_that_is_one_whole_literal_is_found() {
        // From the 2026-12-05 command: a Python string built from pieces, the last piece alone on its line.
        let command =
            "add='''REMEDIATION_BULLET = (\n    \"... exactly this \"\n    \"trigger.\"\n)\n'''";
        let commands = vec![normalize_command(command), normalize_plain(command)];
        assert!(
            !normalize_command(command).contains("\"trigger.\""),
            "the join removes the quotes"
        );
        assert!(in_commands("    \"trigger.\"", &[], &commands));
    }

    #[test]
    fn sed_substitutions_are_read_and_regex_ones_skipped() {
        let c = "cd ~/.claude/hooks && sed -i '' 's#~/x/rules_2026-12-05\\.md#~/x/rules_2026-12-05/README.md#' turn_judge.py";
        assert_eq!(
            substitutions(c),
            vec![(
                "~/x/rules_2026-12-05.md".to_string(),
                "~/x/rules_2026-12-05/README.md".to_string()
            )]
        );
        assert!(substitutions("sed -i 's/foo.*bar/x/' f.txt").is_empty());
        assert!(substitutions("sed -i 's/(a)/b/' f.txt").is_empty());
    }

    #[test]
    fn a_line_a_sed_command_reworded_is_taken() {
        let written = "# ~/x/rules_2026-12-05.md § The judge field). Off, the prompt is unchanged.";
        let now =
            "# ~/x/rules_2026-12-05/README.md § The judge field). Off, the prompt is unchanged.";
        let script = format!("python3 - <<'EOF'\nadd='''{written}\n'''\nEOF");
        let sed = "sed -i '' 's#~/x/rules_2026-12-05\\.md#~/x/rules_2026-12-05/README.md#' f.py";
        let ev = Evidence {
            commands: vec![normalize_command(&script), normalize_command(sed)],
            subs: substitutions(sed),
            ..Evidence::default()
        };
        let d = derive(
            "top line of the file\n",
            &format!("top line of the file\n{now}\n"),
            &Judge::Evidence(&ev),
        );
        assert_eq!((d.taken, d.left), (1, 0));
    }

    #[test]
    fn between_takes_a_line_standing_between_the_sessions_own() {
        let head = "x = 1\n";
        let work = "x = 1\ndef build_the_table():\n    return dict(\n        beta_from_the_command=2,\n    )\n";
        let ev = Evidence {
            commands: vec![normalize_command(
                "python3 - <<'EOF'\nopen('gen.py','a').write('def build_the_table():\\n' + opener() + '        beta_from_the_command=2,\\n    )\\n')\nEOF",
            )],
            ..Evidence::default()
        };
        let plain = derive(head, work, &Judge::Evidence(&ev));
        assert_eq!(
            plain.left, 1,
            "the line code produced is not in the command"
        );
        let filled = derive_with(head, work, &Judge::Evidence(&ev), true);
        assert_eq!((filled.text.as_str(), filled.left), (work, 0));
    }

    #[test]
    fn parses_by_kind() {
        assert_eq!(parses("a.json", "{\"a\": 1}"), Some(true));
        assert_eq!(parses("a.json", "{\"a\": 1"), Some(false));
        assert_eq!(parses("a.toml", "a = 1\n"), Some(true));
        assert_eq!(parses("a.toml", "a = \n"), Some(false));
        assert_eq!(parses("notes.md", "anything"), None);
        if parses("a.py", "x = 1\n").is_some() {
            assert_eq!(parses("a.py", "x = (\n"), Some(false));
            assert_eq!(
                parses(".claude/hooks/a-hook", "#!/usr/bin/env python3\nx = (\n"),
                Some(false)
            );
            assert_eq!(
                parses(".claude/hooks/a-hook", "#!/usr/bin/env python3\nx = 1\n"),
                Some(true)
            );
        }
    }

    #[test]
    fn an_edit_call_and_a_command_are_read_from_a_transcript_line() {
        let home = Path::new("/home/someone");
        let abs = home.join("notes/TODO.md");
        let mut ev = Evidence::default();
        let edit = serde_json::json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "name": "Edit", "input": {"file_path": "/home/someone/notes/TODO.md",
             "old_string": "kept\nold wording", "new_string": "kept\nnew wording"}}]}});
        let bash = serde_json::json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "name": "Bash", "input": {"command": "cd ~/notes && python3 -c \"open('TODO.md','a').write('a line appended by a script\\n')\""}}]}});
        let other = serde_json::json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "name": "Edit", "input": {"file_path": "/home/someone/other/TODO.md",
             "old_string": "", "new_string": "a line in another file"}}]}});
        for row in [edit, bash, other] {
            evidence_on_line(&row.to_string(), &abs, home, &mut ev);
        }
        assert!(ev.added.contains("new wording") && !ev.added.contains("kept"));
        assert!(ev.removed.contains("old wording"));
        assert!(!ev.added.contains("a line in another file"));
        assert_eq!(ev.commands.len(), 1);
        assert!(in_commands(
            "a line appended by a script",
            &[],
            &ev.commands
        ));
    }
}
