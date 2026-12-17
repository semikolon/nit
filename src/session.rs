//! A private staging area per session (2026-10-18).
//!
//! Every session on a machine shared one git index, and nit kept a side list
//! of which staged entries were whose. Each git command that touched the index
//! without updating the list became its own bug (23 add/commit fixes April to
//! October 2026). Here each session stages into its own index file
//! (`GIT_INDEX_FILE`), and the record of what it staged lives beside it, so a
//! commit takes exactly what this session staged, from its own index, onto
//! whatever HEAD is now. Design and the history behind it:
//! `docs/session_private_index_design_2026-10-18.md`.
//!
//! Files, in `~/.local/share/nit/sessions/`:
//! - `<id>.index`: the session's index, kept equal to HEAD plus its staging;
//! - `<id>.json`: when the session started, and for each staged path the blob
//!   HEAD had there when the session last staged it (the compare-and-swap
//!   base), plus the newest commit the session made (what `--amend` may touch).
//!   It is written in the same step as the index, so the two never disagree.
//!
//! Lifetime: created by the first staging command, the index removed once a
//! commit leaves nothing staged. A file whose start time is not the live
//! session's belongs to an ended session that had the same id (PID reuse); it
//! moves to `ended/`, is never inherited, and is deleted after 30 days.

use crate::config::GitStrategy;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const ZERO: &str = "0000000000000000000000000000000000000000";
const ENDED_KEEP_DAYS: u64 = 30;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Meta {
    #[serde(default)]
    pub started: String,
    /// Staged path → the blob HEAD had at that path when this session last
    /// staged it (`None`: the path did not exist in HEAD).
    #[serde(default)]
    pub staged: BTreeMap<String, Option<String>>,
    /// The newest commit this session made.
    #[serde(default)]
    pub last_commit: Option<String>,
    /// HEAD when the index was last rebuilt: what lets a later rebuild tell
    /// staging done with raw git on this index (`GIT_INDEX_FILE=$(nit
    /// session-index) git apply --cached`) apart from commits made since.
    #[serde(default)]
    pub built_from: Option<String>,
    /// Paths staged with `nit add --mine`: the lines this session took, by
    /// their text, so they can be staged again when HEAD's version changes.
    #[serde(default)]
    pub selections: BTreeMap<String, crate::mine::Selection>,
}

/// One index entry: mode and blob.
pub type Entry = (String, String);

pub struct Session {
    pub id: String,
    pub started: String,
}

impl Session {
    /// The session this nit process belongs to. `NIT_SESSION_ANCHOR` (with
    /// `NIT_SESSION_STARTED`) overrides the process-tree walk: tests, and
    /// scripts that want an explicit identity.
    pub fn current() -> Session {
        if let Ok(id) = std::env::var("NIT_SESSION_ANCHOR")
            && !id.trim().is_empty()
        {
            return Session {
                id: id.trim().to_string(),
                started: std::env::var("NIT_SESSION_STARTED").unwrap_or_default(),
            };
        }
        let pid = crate::syncbase::get_session_anchor();
        Session {
            id: pid.to_string(),
            started: start_time(pid),
        }
    }

    pub fn dir() -> PathBuf {
        crate::syncbase::nit_data_dir().join("sessions")
    }

    pub fn index_path(&self) -> PathBuf {
        Self::dir().join(format!("{}.index", self.id))
    }

    fn meta_path(&self) -> PathBuf {
        Self::dir().join(format!("{}.json", self.id))
    }

    /// This session's record. A record left by an ended session with the same
    /// id is moved aside first, so its staging is never inherited.
    pub fn load(&self) -> Meta {
        let fresh = Meta {
            started: self.started.clone(),
            ..Meta::default()
        };
        let Ok(text) = std::fs::read_to_string(self.meta_path()) else {
            return fresh;
        };
        let Ok(meta) = serde_json::from_str::<Meta>(&text) else {
            self.retire("unreadable");
            return fresh;
        };
        if meta.started != self.started {
            if !meta.staged.is_empty() {
                eprintln!(
                    "nit: an ended session with id {} left {} staged path(s); they are not \
                     this session's, so they were set aside in {}",
                    self.id,
                    meta.staged.len(),
                    Self::dir().join("ended").display()
                );
            }
            self.retire("ended");
            return fresh;
        }
        meta
    }

    pub fn save(&self, meta: &Meta) {
        let _ = std::fs::create_dir_all(Self::dir());
        if meta.staged.is_empty() {
            let _ = std::fs::remove_file(self.index_path());
        }
        if meta.staged.is_empty() && meta.last_commit.is_none() && meta.built_from.is_none() {
            let _ = std::fs::remove_file(self.meta_path());
            return;
        }
        self.write_record(meta);
    }

    /// Write the record as it is, whatever it holds (atomic: temp file, rename).
    fn write_record(&self, meta: &Meta) {
        let _ = std::fs::create_dir_all(Self::dir());
        if let Ok(json) = serde_json::to_string_pretty(meta) {
            let tmp = self.meta_path().with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, self.meta_path());
            }
        }
    }

    fn retire(&self, why: &str) {
        let ended = Self::dir().join("ended");
        let _ = std::fs::create_dir_all(&ended);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        for (from, ext) in [(self.meta_path(), "json"), (self.index_path(), "index")] {
            if from.exists() {
                let _ = std::fs::rename(
                    &from,
                    ended.join(format!("{}-{why}-{stamp}.{ext}", self.id)),
                );
            }
        }
    }

    /// Make the session's index HEAD plus this session's staged entries, so it
    /// is never behind what other sessions committed meanwhile. Entries staged
    /// on this index with raw git since the last rebuild join the record.
    pub fn rebuild(&self, strategy: &GitStrategy, meta: &mut Meta) -> Res<()> {
        let _ = std::fs::create_dir_all(Self::dir());
        let index = self.index_path();
        let cur_head = head(strategy);
        if index.exists()
            && let Some(built) = meta.built_from.clone()
        {
            let out = run_in(
                strategy,
                Some(&index),
                &[
                    "diff-index",
                    "--cached",
                    "--name-only",
                    "-z",
                    "--no-renames",
                    &built,
                ],
            )?;
            let diff_paths: Vec<String> = String::from_utf8_lossy(&out.stdout)
                .split('\0')
                .filter(|p| !p.is_empty())
                .map(String::from)
                .collect();
            let extra: Vec<String> = diff_paths
                .iter()
                .filter(|p| !meta.staged.contains_key(*p))
                .cloned()
                .collect();
            // Fast path: index was already built from current HEAD, has no raw-git
            // additions or unstagings, and no `--mine` selections to restage.
            if cur_head.as_deref() == Some(built.as_str())
                && extra.is_empty()
                && meta.selections.is_empty()
                && meta
                    .staged
                    .keys()
                    .all(|k| diff_paths.iter().any(|d| d == k))
            {
                return Ok(());
            }
            // An entry equal to HEAD as it is now is not staging, whatever it
            // was built on: there is nothing in it to commit.
            let extra = match cur_head.as_deref() {
                Some(h) if !extra.is_empty() => {
                    let now = entries_at(strategy, h, &extra)?;
                    let held = index_entries(strategy, &index, Some(&extra))?;
                    extra
                        .into_iter()
                        .filter(|p| held.get(p) != now.get(p))
                        .collect()
                }
                _ => extra,
            };
            if !extra.is_empty() {
                let base = blobs_at(strategy, &built, &extra)?;
                for p in extra {
                    let b = base.get(&p).cloned();
                    meta.staged.insert(p, b);
                }
            }
        }
        let next = index.with_extension("index.new");
        seed(strategy, &next)?;
        if !meta.staged.is_empty() && index.exists() {
            let paths: Vec<String> = meta.staged.keys().cloned().collect();
            let mine = index_entries(strategy, &index, Some(&paths))?;
            copy_entries(strategy, &next, &paths, &mine)?;
        }
        std::fs::rename(&next, &index)?;
        meta.built_from = cur_head;
        self.restage_selections(strategy, meta)?;
        // The record goes to disk in the same step as the index it describes.
        // A commit that was refused after this rebuild used to leave the record
        // naming the HEAD before, and the next command then read every path
        // committed in between as staged by this session (2026-11-30).
        self.write_record(meta);
        Ok(())
    }

    /// `nit add --mine`: stage HEAD's version of `rel` plus the lines of it the
    /// evidence says this session wrote. Returns (changed lines taken, left).
    pub fn stage_mine(
        &self,
        strategy: &GitStrategy,
        rel: &str,
        evidence: &crate::mine::Evidence,
    ) -> Res<(usize, usize)> {
        let mut meta = self.load();
        self.rebuild(strategy, &mut meta)?;
        let full = crate::git::work_tree().join(rel);
        let work = std::fs::read_to_string(&full).map_err(|e| {
            format!("{rel} cannot be read as text ({e}): lines are staged from a text file in the work tree")
        })?;
        let at_head = match head(strategy) {
            Some(h) => entries_at(strategy, &h, &[rel.to_string()])?.remove(rel),
            None => None,
        };
        let head_text = match &at_head {
            Some((_, sha)) => blob_text(strategy, sha)?,
            None => String::new(),
        };
        let judge = crate::mine::Judge::Evidence(evidence);
        let mut d = crate::mine::derive(&head_text, &work, &judge);
        // A staged version the file's own parser rejects, while the work tree's
        // passes, means a line of the session's own was left (2026-12-05: a
        // Python block staged without its closing parenthesis). Lines standing
        // between the session's own are taken first; if the result still does
        // not parse, nothing is staged.
        if d.left > 0
            && crate::mine::parses(rel, &d.text) == Some(false)
            && crate::mine::parses(rel, &work) == Some(true)
        {
            let filled = crate::mine::derive_with(&head_text, &work, &judge, true);
            if crate::mine::parses(rel, &filled.text) == Some(true) {
                eprintln!(
                    "nit: {rel} did not parse with only the lines this session's transcript names; \
                     {} line(s) standing between them were taken as well",
                    filled.taken - d.taken
                );
                d = filled;
            } else {
                let left = crate::mine::left_lines(&head_text, &work, &d.text);
                return Err(format!(
                    "{rel} would not parse as staged: the transcript names {} of its changed lines and \
                     leaves {} (first: {}). If they are this session's: `nit add --mine --with <text> {rel}`; \
                     if every change in the file is: `nit add {rel}`",
                    d.taken,
                    d.left,
                    left.iter().map(|l| format!("`{l}`")).collect::<Vec<_>>().join(", ")
                )
                .into());
            }
        }
        if d.taken == 0 && d.left == 0 {
            return Err(
                format!("{rel} does not differ from HEAD: there is nothing to stage").into(),
            );
        }
        if d.taken == 0 {
            return Err(format!(
                "none of the {} changed line(s) in {rel} are this session's, as far as its \
                 transcript shows. Name them by a text they hold: `nit add --with <text> {rel}`",
                d.left
            )
            .into());
        }
        let mode = at_head
            .as_ref()
            .map(|(m, _)| m.clone())
            .unwrap_or_else(|| disk_mode(&full));
        let sha = write_blob(strategy, rel, &d.text)?;
        let entry: BTreeMap<String, Entry> = [(rel.to_string(), (mode, sha))].into();
        copy_entries(strategy, &self.index_path(), &[rel.to_string()], &entry)?;
        meta.staged
            .insert(rel.to_string(), at_head.map(|(_, sha)| sha));
        meta.selections.insert(rel.to_string(), d.selection);
        self.save(&meta);
        Ok((d.taken, d.left))
    }

    /// A path staged with `--mine` whose HEAD version another commit changed:
    /// stage the same lines again on the new version, from the file as it is
    /// now. Nothing is merged: the work tree is the one place every session
    /// writes, so the staged version is always HEAD plus the lines this session
    /// took, wherever they stand now. Lines that are in HEAD by now, or gone
    /// from the file, simply have nothing left to stage.
    fn restage_selections(&self, strategy: &GitStrategy, meta: &mut Meta) -> Res<()> {
        if meta.selections.is_empty() {
            return Ok(());
        }
        let Some(h) = head(strategy) else {
            return Ok(());
        };
        let paths: Vec<String> = meta.selections.keys().cloned().collect();
        let now = entries_at(strategy, &h, &paths)?;
        let index = self.index_path();
        for p in paths {
            let Some(base) = meta.staged.get(&p).cloned() else {
                meta.selections.remove(&p);
                continue;
            };
            let at_head = now.get(&p).map(|(_, sha)| sha.clone());
            if base == at_head {
                continue;
            }
            let full = crate::git::work_tree().join(&p);
            // A file gone or no longer text is left as staged: the commit says so.
            let Ok(work) = std::fs::read_to_string(&full) else {
                continue;
            };
            let head_text = match &at_head {
                Some(sha) => blob_text(strategy, sha)?,
                None => String::new(),
            };
            let selection = meta.selections[&p].clone();
            let d = crate::mine::derive(&head_text, &work, &crate::mine::Judge::Exact(&selection));
            if d.taken == 0 {
                let back: BTreeMap<String, Entry> = now
                    .get(&p)
                    .map(|e| (p.clone(), e.clone()))
                    .into_iter()
                    .collect();
                copy_entries(strategy, &index, std::slice::from_ref(&p), &back)?;
                meta.staged.remove(&p);
                meta.selections.remove(&p);
                eprintln!(
                    "nit: {p}: this session's lines are in HEAD by now, or no longer in the \
                     file; nothing is staged for it"
                );
            } else {
                let mode = now
                    .get(&p)
                    .map(|(m, _)| m.clone())
                    .unwrap_or_else(|| disk_mode(&full));
                let sha = write_blob(strategy, &p, &d.text)?;
                let entry: BTreeMap<String, Entry> = [(p.clone(), (mode, sha))].into();
                copy_entries(strategy, &index, std::slice::from_ref(&p), &entry)?;
                meta.staged.insert(p.clone(), at_head);
                meta.selections.insert(p.clone(), d.selection);
                eprintln!(
                    "nit: {p}: another commit changed it; this session's {} line(s) are staged \
                     again on the new version",
                    d.taken
                );
            }
        }
        Ok(())
    }

    /// Run a staging git command (`add`, `rm`, `mv`, `reset <paths>`,
    /// `restore`) against this session's index, and record what it changed.
    pub fn stage(&self, strategy: &GitStrategy, args: &[&str]) -> Res<()> {
        let mut meta = self.load();
        self.rebuild(strategy, &mut meta)?;
        let index = self.index_path();
        let before = index_entries(strategy, &index, None)?;
        let status = crate::output::run_step(
            crate::git::git_command(strategy)
                .env("GIT_INDEX_FILE", &index)
                .args(args),
        )?;
        let after = index_entries(strategy, &index, None).unwrap_or_else(|_| before.clone());
        let mut touched: Vec<String> = before
            .keys()
            .chain(after.keys())
            .filter(|p| before.get(*p) != after.get(*p))
            .cloned()
            .collect();
        // `nit add` of a path already staged counts even when it changes nothing
        // in the index: the session has just said "this file, as it is now".
        if !meta.staged.is_empty() {
            for p in named_by_add(strategy, &index, args) {
                if meta.staged.contains_key(&p) {
                    touched.push(p);
                }
            }
        }
        touched.sort();
        touched.dedup();
        let at_head = match head(strategy) {
            Some(h) => entries_at(strategy, &h, &touched).unwrap_or_default(),
            None => BTreeMap::new(),
        };
        let moved_base: Vec<(String, Option<String>)> = touched
            .iter()
            .filter_map(|p| {
                let old = meta.staged.get(p)?;
                let now = at_head.get(p).map(|(_, sha)| sha.clone());
                (*old != now).then(|| (p.clone(), old.clone()))
            })
            .collect();
        note_staging(&mut meta, &touched, &at_head, &after);
        for (p, old_base) in &moved_base {
            if meta.staged.contains_key(p) {
                let mine = after.get(p).map(|(_, sha)| sha.as_str());
                let theirs = at_head.get(p).map(|(_, sha)| sha.as_str());
                if lacks_their_lines(strategy, old_base.as_deref(), mine, theirs) {
                    eprintln!("{}", lacks_notice(strategy, p));
                }
            }
        }
        self.save(&meta);
        if status.success() {
            Ok(())
        } else {
            Err(format!(
                "git {} failed ({})",
                args.first().copied().unwrap_or("git"),
                status
                    .code()
                    .map(|c| format!("exit {c}"))
                    .unwrap_or_else(|| "signal".into())
            )
            .into())
        }
    }

    /// Bring in what this session staged with the nit before 2026-10-18: the
    /// paths its side list names that are still staged in the shared index.
    pub fn adopt_old_staging(&self, strategy: &GitStrategy) {
        let Ok(anchor) = self.id.parse::<u32>() else {
            return;
        };
        let listed = crate::syncbase::read_session_staged(anchor);
        if listed.is_empty() {
            return;
        }
        let shared = crate::syncbase::staged_paths(strategy).unwrap_or_default();
        let paths: Vec<String> = listed.into_iter().filter(|p| shared.contains(p)).collect();
        crate::syncbase::clear_session_staged(anchor);
        if paths.is_empty() {
            return;
        }
        let mut meta = self.load();
        if self.rebuild(strategy, &mut meta).is_err() {
            return;
        }
        let head = head(strategy);
        let base = head
            .as_deref()
            .map(|h| blobs_at(strategy, h, &paths).unwrap_or_default())
            .unwrap_or_default();
        let entries = shared_entries(strategy, &paths).unwrap_or_default();
        if copy_entries(strategy, &self.index_path(), &paths, &entries).is_err() {
            return;
        }
        for p in &paths {
            meta.staged
                .entry(p.clone())
                .or_insert_with(|| base.get(p).cloned());
        }
        self.save(&meta);
        eprintln!(
            "nit: {} path(s) staged with the earlier nit are now this session's",
            paths.len()
        );
    }

    /// The paths this session has staged (raw-git staging on its index included).
    pub fn staged(&self, strategy: &GitStrategy) -> Vec<String> {
        let mut meta = self.load();
        if self.index_path().exists() && self.rebuild(strategy, &mut meta).is_ok() {
            self.save(&meta);
        }
        meta.staged.keys().cloned().collect()
    }

    /// This session's index, current, for `GIT_INDEX_FILE` (seeded if new).
    pub fn ready_index(&self, strategy: &GitStrategy) -> Res<PathBuf> {
        let mut meta = self.load();
        self.rebuild(strategy, &mut meta)?;
        // Kept even with nothing staged yet, so raw staging on it is noticed.
        let _ = std::fs::create_dir_all(Self::dir());
        if let Ok(json) = serde_json::to_string_pretty(&meta) {
            std::fs::write(self.meta_path(), json)?;
        }
        Ok(self.index_path())
    }

    /// Commit `scope` (paths this session staged) onto HEAD as it is now.
    /// `commit_args` is the full `git commit …` argument list without any
    /// pathspec. Returns the new HEAD and the paths it committed; `None` when
    /// HEAD already held everything staged (another commit put it there).
    pub fn commit(
        &self,
        strategy: &GitStrategy,
        scope: &[String],
        commit_args: &[String],
        amend: bool,
    ) -> Res<(Option<String>, Vec<String>)> {
        let _lock = commit_lock()?;
        let mut meta = self.load();
        self.rebuild(strategy, &mut meta)?;
        let before = head(strategy);
        let mine = index_entries(strategy, &self.index_path(), Some(scope))?;

        // Compare-and-swap per path: what HEAD holds must still be what it held
        // when this session staged the path. HEAD holding exactly what this
        // session staged is no conflict either: there is nothing left to do for
        // that path (2026-10-18: the nightly commits an always_commit file a
        // session may have staged identically).
        let mut scope: Vec<String> = scope.to_vec();
        if let Some(h) = before.as_deref() {
            let now = entries_at(strategy, h, &scope)?;
            let mut already = Vec::new();
            let mut moved = Vec::new();
            let mut lacking = Vec::new();
            for p in &scope {
                let at_head = now.get(p).map(|(_, sha)| sha.clone());
                let base = meta.staged.get(p).cloned().flatten();
                if base == at_head {
                    continue;
                }
                if mine.get(p) == now.get(p) {
                    already.push(p.clone());
                    continue;
                }
                // HEAD's version changed since this session staged the path.
                // When what is staged is the file as it is on disk now, adding
                // it again would stage the same bytes, so the commit does not
                // ask for that: every session edits the one work tree, and the
                // file on disk already holds what the other commit was made
                // from. It stops only when a three-way comparison shows the
                // staged version is missing lines the other commit added.
                let staged_sha = mine.get(p).map(|(_, sha)| sha.as_str());
                if staged_sha == on_disk(strategy, p).as_deref() {
                    if lacks_their_lines(strategy, base.as_deref(), staged_sha, at_head.as_deref())
                    {
                        lacking.push(p.clone());
                    }
                } else {
                    moved.push(p.clone());
                }
            }
            if !moved.is_empty() || !lacking.is_empty() {
                for p in &moved {
                    // A staged removal cannot be added again: it is unstaged
                    // and removed anew, which puts it on the new version.
                    let how = if mine.contains_key(p) {
                        "the file was edited after it was staged".to_string()
                    } else {
                        format!("staged for removal: `nit reset -- :/{p}`, then remove it again")
                    };
                    eprintln!(
                        "nit:     {p}  (changed by {}; {how})",
                        last_commit_of(strategy, p)
                    );
                }
                for p in &lacking {
                    eprintln!("{}", lacks_notice(strategy, p));
                }
                return Err(format!(
                    "{} path(s) were committed by someone else since this session staged \
                     them. Look at the new version, then `nit add` them again: that \
                     commits the file as it then is",
                    moved.len() + lacking.len()
                )
                .into());
            }
            if !already.is_empty() {
                eprintln!(
                    "nit: {} path(s) are already in HEAD exactly as staged; nothing to commit for them:",
                    already.len()
                );
                for p in &already {
                    eprintln!("nit:     {p}");
                    meta.selections.remove(p);
                    meta.staged.remove(p);
                }
                scope.retain(|p| !already.contains(p));
                if scope.is_empty() && !amend {
                    if !meta.staged.is_empty() {
                        self.rebuild(strategy, &mut meta)?;
                    }
                    self.save(&meta);
                    return Ok((None, Vec::new()));
                }
            }
        }

        // The commit's index: HEAD plus exactly the scope's entries.
        // Fast path: when committing the session's entire staging (not partial,
        // not amend), `self.index_path()` is already HEAD + scope (just verified
        // by `rebuild()` above), so commit directly from it without re-seeding a
        // duplicate temporary index.
        let full_scope = !amend
            && scope.len() == meta.staged.len()
            && scope.iter().all(|p| meta.staged.contains_key(p))
            && self.index_path().is_file();
        let refs: Vec<&str> = commit_args.iter().map(String::as_str).collect();
        let status = if full_scope {
            crate::output::run_step(
                crate::git::git_command(strategy)
                    .env("GIT_INDEX_FILE", self.index_path())
                    .args(&refs),
            )
        } else {
            let temp = Self::dir().join(format!("{}.commit-index", self.id));
            seed(strategy, &temp)?;
            copy_entries(strategy, &temp, &scope, &mine)?;
            let st = crate::output::run_step(
                crate::git::git_command(strategy)
                    .env("GIT_INDEX_FILE", &temp)
                    .args(&refs),
            );
            let _ = std::fs::remove_file(&temp);
            st
        };
        let status = status?;
        if !status.success() {
            return Err(format!(
                "git commit failed ({}). Nothing was committed: what this session staged \
                 is still staged",
                status
                    .code()
                    .map(|c| format!("exit {c}"))
                    .unwrap_or_else(|| "signal".into())
            )
            .into());
        }
        let after = head(strategy).ok_or("no HEAD after the commit")?;

        // HEAD's parent must be the HEAD read above (for an amend, its parent).
        let expected = if amend {
            before
                .as_deref()
                .and_then(|h| rev(strategy, &format!("{h}^")))
        } else {
            before.clone()
        };
        let parent = rev(strategy, &format!("{after}^"));
        if expected.is_some() && parent != expected {
            eprintln!(
                "nit: \u{26a0} another commit landed while this one was made; check \
                 `nit log -3` (expected parent {}, got {})",
                expected.as_deref().unwrap_or("?"),
                parent.as_deref().unwrap_or("none")
            );
        }

        // The shared index: the committed paths now equal the new HEAD.
        if !scope.is_empty() {
            let mut args = vec!["reset".to_string(), "-q".to_string(), "--".to_string()];
            args.extend(scope.iter().map(|p| format!(":/{p}")));
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let _ = crate::git::git_command(strategy)
                .current_dir(crate::git::work_tree())
                .args(&refs)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }

        for p in &scope {
            meta.staged.remove(p);
            meta.selections.remove(p);
        }
        meta.last_commit = Some(after.clone());
        // The index now matches the new commit for the paths just committed. Rebuilding against
        // the commit before it read them as fresh staging, based on that older commit, and the
        // next commit of the same file was refused as someone else's (2026-10-25).
        meta.built_from = Some(after.clone());
        if !meta.staged.is_empty() {
            self.rebuild(strategy, &mut meta)?;
        }
        self.save(&meta);
        Ok((Some(after), scope))
    }
}

/// Delete ended sessions' files older than 30 days. Housekeeping; never fails.
pub fn prune_ended() {
    let ended = Session::dir().join("ended");
    let Ok(rd) = std::fs::read_dir(&ended) else {
        return;
    };
    let limit = std::time::Duration::from_secs(ENDED_KEEP_DAYS * 86_400);
    for e in rd.flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > limit);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Held while a commit is assembled and while `nit update` pulls, so two nit
/// processes never move HEAD at once.
pub fn commit_lock() -> Res<std::fs::File> {
    let path = crate::syncbase::nit_data_dir().join("commit.lock");
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)?;
    if f.try_lock().is_err() {
        eprintln!("nit: waiting for another nit commit or update to finish…");
        f.lock()?;
    }
    Ok(f)
}

/// Record that `touched` paths were staged just now, on HEAD as it is now.
/// Each keeps HEAD's blob as its base (the compare-and-swap base), also when it
/// was staged before on an older version: staging a path again is the session's
/// word on the file as it is now. A path whose entry is back to HEAD's leaves
/// the record.
pub fn note_staging(
    meta: &mut Meta,
    touched: &[String],
    at_head: &BTreeMap<String, Entry>,
    after: &BTreeMap<String, Entry>,
) {
    for p in touched {
        // Staging the path whole, or unstaging it, ends a selection of its lines.
        meta.selections.remove(p);
        if after.get(p) == at_head.get(p) {
            meta.staged.remove(p);
        } else {
            meta.staged
                .insert(p.clone(), at_head.get(p).map(|(_, sha)| sha.clone()));
        }
    }
}

/// The index paths a `git add …` argument list names, by work-tree-root path.
/// Empty for any other command.
fn named_by_add(strategy: &GitStrategy, index: &Path, args: &[&str]) -> Vec<String> {
    if args.first() != Some(&"add") {
        return Vec::new();
    }
    let mut specs: Vec<&str> = Vec::new();
    let mut all = false;
    let mut only_paths = false;
    for a in &args[1..] {
        if only_paths {
            specs.push(a);
        } else if *a == "--" {
            only_paths = true;
        } else if matches!(*a, "-A" | "--all" | "-u" | "--update") {
            all = true;
        } else if !a.starts_with('-') {
            specs.push(a);
        }
    }
    if specs.is_empty() {
        if !all {
            return Vec::new();
        }
        specs.push(":/");
    }
    // From the caller's directory, as the `git add` itself ran.
    let mut cmd = crate::git::git_command(strategy);
    cmd.env("GIT_INDEX_FILE", index)
        .args(["ls-files", "-z", "--full-name", "--"])
        .args(&specs);
    match cmd.output() {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(String::from)
            .collect(),
        _ => Vec::new(),
    }
}

/// The blob the file on disk would be staged as (`None`: no such file).
fn on_disk(strategy: &GitStrategy, path: &str) -> Option<String> {
    let full = crate::git::work_tree().join(path);
    let meta = std::fs::symlink_metadata(&full).ok()?;
    if !meta.is_file() {
        return None;
    }
    let out = run_in(strategy, None, &["hash-object", "--", path]).ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn last_commit_of(strategy: &GitStrategy, path: &str) -> String {
    crate::git::git_output_with(
        strategy,
        &["log", "-1", "--format=%h %s", "--", &format!(":/{path}")],
    )
    .unwrap_or_default()
    .trim()
    .to_string()
}

fn lacks_notice(strategy: &GitStrategy, path: &str) -> String {
    format!(
        "nit:     {path}  as staged is missing lines that {} added. \
         `nit diff --cached -- :/{path}` shows what the commit would take out",
        last_commit_of(strategy, path)
    )
}

/// Does `mine` leave out something `theirs` added since `base`? True only on
/// clear evidence: git's three-way merge of the two over `base` is clean and
/// its result is not `mine`. A conflict, a binary file, or a side that added
/// or removed the whole file says nothing either way.
fn lacks_their_lines(
    strategy: &GitStrategy,
    base: Option<&str>,
    mine: Option<&str>,
    theirs: Option<&str>,
) -> bool {
    let (Some(base), Some(mine), Some(theirs)) = (base, mine, theirs) else {
        return false;
    };
    let dir = Session::dir().join(format!("compare-{}", std::process::id()));
    let verdict = (|| -> Option<bool> {
        std::fs::create_dir_all(&dir).ok()?;
        let mut files = Vec::new();
        for (name, sha) in [("mine", mine), ("base", base), ("theirs", theirs)] {
            let out = run_in(strategy, None, &["cat-file", "blob", sha]).ok()?;
            if !out.status.success() {
                return None;
            }
            let file = dir.join(name);
            std::fs::write(&file, &out.stdout).ok()?;
            files.push((file, out.stdout));
        }
        let merged = Command::new("git")
            .args(["merge-file", "-p", "-q"])
            .args(files.iter().map(|(f, _)| f))
            .output()
            .ok()?;
        Some(merged.status.code() == Some(0) && merged.stdout != files[0].1)
    })();
    let _ = std::fs::remove_dir_all(&dir);
    verdict.unwrap_or(false)
}

fn start_time(pid: u32) -> String {
    Command::new("ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn run_in(strategy: &GitStrategy, index: Option<&Path>, args: &[&str]) -> std::io::Result<Output> {
    let mut cmd = crate::git::git_command(strategy);
    cmd.current_dir(crate::git::work_tree());
    if let Some(i) = index {
        cmd.env("GIT_INDEX_FILE", i);
    }
    cmd.args(args).output()
}

pub fn head(strategy: &GitStrategy) -> Option<String> {
    let git_dir = crate::git::git_dir_for(strategy);
    if let Ok(raw) = std::fs::read_to_string(git_dir.join("HEAD")) {
        let s = raw.trim();
        if let Some(ref_path) = s.strip_prefix("ref: ") {
            if let Ok(sha) = std::fs::read_to_string(git_dir.join(ref_path.trim())) {
                let sha = sha.trim();
                if sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Some(sha.to_string());
                }
            }
        } else if s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(s.to_string());
        }
    }
    rev(strategy, "HEAD")
}

fn rev(strategy: &GitStrategy, spec: &str) -> Option<String> {
    run_in(strategy, None, &["rev-parse", "-q", "--verify", spec])
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

/// A fresh index holding HEAD (empty when there is no commit yet).
///
/// Fast path: when the shared index exists and matches HEAD verbatim
/// (`diff-index --cached --quiet HEAD`), copying it preserves git's stat cache
/// across tracked work-tree files (avoiding cold-stat re-hashing and `read-tree`).
/// Any dirty or unmerged shared index falls back cleanly to `git read-tree HEAD`.
fn seed(strategy: &GitStrategy, index: &Path) -> Res<()> {
    let _ = std::fs::remove_file(index);
    if head(strategy).is_none() {
        let out = run_in(strategy, Some(index), &["read-tree", "--empty"])?;
        if !out.status.success() {
            return Err(format!(
                "git read-tree failed: {}",
                String::from_utf8_lossy(&out.stderr)
            )
            .into());
        }
        return Ok(());
    }
    let shared = crate::git::git_dir_for(strategy).join("index");
    if shared.is_file() && std::fs::copy(&shared, index).is_ok() {
        if run_in(
            strategy,
            Some(index),
            &["diff-index", "--cached", "--quiet", "HEAD"],
        )
        .is_ok_and(|o| o.status.success())
        {
            return Ok(());
        }
        let _ = std::fs::remove_file(index);
    }
    let out = run_in(strategy, Some(index), &["read-tree", "HEAD"])?;
    if !out.status.success() {
        return Err(format!(
            "git read-tree failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(())
}

fn pathspecs(paths: &[String]) -> Vec<String> {
    paths.iter().map(|p| format!(":(top,literal){p}")).collect()
}

/// Entries of an index file, by work-tree-root path. `paths` limits it.
pub fn index_entries(
    strategy: &GitStrategy,
    index: &Path,
    paths: Option<&[String]>,
) -> Res<BTreeMap<String, Entry>> {
    let specs = match paths {
        Some([]) => return Ok(BTreeMap::new()),
        Some(p) => pathspecs(p),
        None => vec![":/".to_string()],
    };
    let mut args = vec!["ls-files", "-s", "-z", "--full-name", "--"];
    args.extend(specs.iter().map(String::as_str));
    let out = run_in(strategy, Some(index), &args)?;
    if !out.status.success() {
        return Err(format!(
            "git ls-files failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(parse_ls_files(&String::from_utf8_lossy(&out.stdout)))
}

fn shared_entries(strategy: &GitStrategy, paths: &[String]) -> Res<BTreeMap<String, Entry>> {
    let mut args = vec!["ls-files", "-s", "-z", "--full-name", "--"];
    let specs = pathspecs(paths);
    args.extend(specs.iter().map(String::as_str));
    let out = run_in(strategy, None, &args)?;
    Ok(parse_ls_files(&String::from_utf8_lossy(&out.stdout)))
}

/// `mode sha stage<TAB>path` records, NUL-separated. Stage-0 entries only.
pub fn parse_ls_files(out: &str) -> BTreeMap<String, Entry> {
    out.split('\0')
        .filter_map(|rec| {
            let (meta, path) = rec.split_once('\t')?;
            let mut f = meta.split(' ');
            let (mode, sha, stage) = (f.next()?, f.next()?, f.next()?);
            (stage == "0").then(|| (path.to_string(), (mode.to_string(), sha.to_string())))
        })
        .collect()
}

/// Mode and blob at a commit for the given paths (absent paths are left out).
fn entries_at(strategy: &GitStrategy, rev: &str, paths: &[String]) -> Res<BTreeMap<String, Entry>> {
    if paths.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut args = vec!["ls-tree", "-z", "-r", "--full-tree", rev, "--"];
    args.extend(paths.iter().map(String::as_str));
    let out = run_in(strategy, None, &args)?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter_map(|rec| {
            let (meta, path) = rec.split_once('\t')?;
            let mut f = meta.split(' ');
            let (mode, _kind, sha) = (f.next()?, f.next()?, f.next()?);
            Some((path.to_string(), (mode.to_string(), sha.to_string())))
        })
        .collect())
}

/// Blobs at a commit for the given paths (absent paths are left out).
fn blobs_at(strategy: &GitStrategy, rev: &str, paths: &[String]) -> Res<BTreeMap<String, String>> {
    if paths.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut args = vec!["ls-tree", "-z", "-r", "--full-tree", rev, "--"];
    args.extend(paths.iter().map(String::as_str));
    let out = run_in(strategy, None, &args)?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter_map(|rec| {
            let (meta, path) = rec.split_once('\t')?;
            let sha = meta.split(' ').nth(2)?;
            Some((path.to_string(), sha.to_string()))
        })
        .collect())
}

/// Set `paths` in `index` to `entries`; a path missing from `entries` is removed.
fn copy_entries(
    strategy: &GitStrategy,
    index: &Path,
    paths: &[String],
    entries: &BTreeMap<String, Entry>,
) -> Res<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut input = String::new();
    for p in paths {
        match entries.get(p) {
            Some((mode, sha)) => input.push_str(&format!("{mode} {sha} 0\t{p}\0")),
            None => input.push_str(&format!("0 {ZERO} 0\t{p}\0")),
        }
    }
    let mut child = crate::git::git_command(strategy)
        .current_dir(crate::git::work_tree())
        .env("GIT_INDEX_FILE", index)
        .args(["update-index", "-z", "--index-info"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("no stdin for git update-index")?
        .write_all(input.as_bytes())?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        return Err(format!(
            "git update-index failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(())
}

/// A blob's content as text.
fn blob_text(strategy: &GitStrategy, sha: &str) -> Res<String> {
    let out = run_in(strategy, None, &["cat-file", "blob", sha])?;
    if !out.status.success() {
        return Err(format!("git cat-file failed for {sha}").into());
    }
    String::from_utf8(out.stdout).map_err(|_| "HEAD's version is not a text file".into())
}

/// Store text as a blob, as git would for a file at `rel`; returns its id.
fn write_blob(strategy: &GitStrategy, rel: &str, text: &str) -> Res<String> {
    let mut child = crate::git::git_command(strategy)
        .current_dir(crate::git::work_tree())
        .args(["hash-object", "-w", "--stdin", "--path", rel])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("no stdin for git hash-object")?
        .write_all(text.as_bytes())?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        return Err(format!(
            "git hash-object failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The index mode of a file on disk that HEAD does not have.
fn disk_mode(path: &Path) -> String {
    use std::os::unix::fs::PermissionsExt;
    let runnable = std::fs::metadata(path)
        .map(|m| m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false);
    if runnable { "100755" } else { "100644" }.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(sha: &str) -> Entry {
        ("100644".into(), sha.into())
    }

    fn one(path: &str, sha: &str) -> BTreeMap<String, Entry> {
        [(path.to_string(), e(sha))].into()
    }

    #[test]
    fn a_staged_path_keeps_heads_blob_as_base_and_an_unstage_forgets_it() {
        let mut meta = Meta::default();
        let head = one("a", "old");
        let staged: BTreeMap<String, Entry> =
            [("a".to_string(), e("new")), ("b".to_string(), e("b1"))].into();
        let touched = vec!["a".to_string(), "b".to_string()];
        note_staging(&mut meta, &touched, &head, &staged);
        assert_eq!(meta.staged.get("a"), Some(&Some("old".to_string())));
        assert_eq!(meta.staged.get("b"), Some(&None), "b is not in HEAD");

        note_staging(&mut meta, &touched, &head, &head); // back as HEAD has it
        assert!(meta.staged.is_empty(), "{:?}", meta.staged);
    }

    #[test]
    fn a_removal_is_staging() {
        let mut meta = Meta::default();
        let touched = vec!["gone".to_string()];
        note_staging(&mut meta, &touched, &one("gone", "x"), &BTreeMap::new());
        assert_eq!(meta.staged.get("gone"), Some(&Some("x".to_string())));
    }

    #[test]
    fn a_mode_change_alone_is_staging() {
        let mut meta = Meta::default();
        let touched = vec!["run".to_string()];
        let exec: BTreeMap<String, Entry> =
            [("run".to_string(), ("100755".to_string(), "x".to_string()))].into();
        note_staging(&mut meta, &touched, &one("run", "x"), &exec);
        assert_eq!(meta.staged.get("run"), Some(&Some("x".to_string())));
    }

    #[test]
    fn staging_a_path_again_moves_its_base_to_head_as_it_is_now() {
        // Until 2026-11-30 the first base was kept for good, so a path another
        // session had committed since could never be committed by this one.
        let mut meta = Meta::default();
        let touched = vec!["a".to_string()];
        note_staging(&mut meta, &touched, &one("a", "v0"), &one("a", "mine1"));
        assert_eq!(meta.staged.get("a"), Some(&Some("v0".to_string())));
        // Another session commits v1; this one stages the path again.
        note_staging(&mut meta, &touched, &one("a", "v1"), &one("a", "mine2"));
        assert_eq!(meta.staged.get("a"), Some(&Some("v1".to_string())));
        // Also when adding it again changed nothing in the index.
        note_staging(&mut meta, &touched, &one("a", "v2"), &one("a", "mine2"));
        assert_eq!(meta.staged.get("a"), Some(&Some("v2".to_string())));
    }

    #[test]
    fn ls_files_records_are_parsed_and_conflict_stages_skipped() {
        let out = [
            "100644 aaa 0\ta b.txt",
            "100644 bbb 1\tc.txt",
            "100755 ccc 0\td",
            "",
        ]
        .join("\0");
        let got = parse_ls_files(&out);
        assert_eq!(got.len(), 2);
        assert_eq!(got["a b.txt"], e("aaa"));
        assert_eq!(got["d"].0, "100755");
    }
}
