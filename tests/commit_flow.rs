//! End to end: the built `nit` against a throwaway `$HOME`.
//!
//! `nit commit` used to drop git's exit status, so a commit git refused was
//! reported as "committed N path(s)" and the session's record of what it had
//! staged was erased. On 2026-10-11 that hid a refusal for two days: a staged
//! file name with non-ASCII letters reached git C-quoted, git rejected the
//! pathspec, nit said the files were committed, and the files stayed staged
//! with no session owning them. The unit tests could not see any of it, since
//! every one of them stops before git runs. These run git.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Sandbox {
    _dir: tempfile::TempDir,
    home: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        // macOS hands out /var/…, which is a link to /private/var/…; git and
        // nit must agree on one spelling of the work tree.
        let home = dir.path().canonicalize().unwrap();
        fs::create_dir_all(home.join("dotfiles")).unwrap();
        fs::create_dir_all(home.join(".config/nit")).unwrap();
        fs::write(
            home.join("dotfiles/fleet.toml"),
            "[machines.testbox]\nssh_host = \"localhost\"\nrole = [\"dev\"]\n",
        )
        .unwrap();
        fs::write(
            home.join(".config/nit/local.toml"),
            "machine = \"testbox\"\n",
        )
        .unwrap();
        let sandbox = Sandbox { _dir: dir, home };
        let repo = sandbox.repo();
        fs::create_dir_all(repo.parent().unwrap()).unwrap();
        let init = sandbox
            .base("git")
            .args(["init", "-q", "--bare", "-b", "main"])
            .arg(&repo)
            .output()
            .unwrap();
        assert!(init.status.success(), "git init: {}", text(&init.stderr));
        sandbox
    }

    fn repo(&self) -> PathBuf {
        self.home.join(".local/share/nit/repo.git")
    }

    /// A command that sees only the sandbox: its own `$HOME`, no user or
    /// system git config, and a PATH without wrapper directories that resolve
    /// themselves through the real `$HOME`.
    fn base(&self, program: &str) -> Command {
        let path = std::env::var("PATH").unwrap_or_default();
        let kept: Vec<&str> = path.split(':').filter(|p| !p.contains("/shims")).collect();
        let mut cmd = Command::new(program);
        cmd.current_dir(&self.home)
            .env("HOME", &self.home)
            .env("PATH", kept.join(":"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid");
        cmd
    }

    fn nit(&self, args: &[&str]) -> Output {
        self.base(env!("CARGO_BIN_EXE_nit"))
            .args(args)
            .output()
            .unwrap()
    }

    /// `nit` as a named session: two names are two sessions working side by side.
    fn nit_as(&self, session: &str, args: &[&str]) -> Output {
        self.base(env!("CARGO_BIN_EXE_nit"))
            .env("NIT_SESSION_ANCHOR", session)
            .env("NIT_SESSION_STARTED", "t0")
            .args(args)
            .output()
            .unwrap()
    }

    fn ok_as(&self, session: &str, args: &[&str]) -> String {
        let out = self.nit_as(session, args);
        assert!(
            out.status.success(),
            "nit {:?} as {}: {}",
            args,
            session,
            said(&out)
        );
        said(&out)
    }

    /// What this (default) session has staged, as `nit diff --cached` shows it.
    fn my_staged(&self) -> Vec<String> {
        let out = self.nit(&["diff", "--cached", "--name-only", "-z"]);
        assert!(out.status.success(), "{}", said(&out));
        text(&out.stdout)
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(String::from)
            .collect()
    }

    /// A first commit made outside nit, so HEAD exists.
    fn base_commit(&self, files: &[(&str, &str)]) {
        for (name, content) in files {
            self.write(name, content);
            self.git_ok(&["add", name]);
        }
        self.git_ok(&["commit", "-q", "-m", "base"]);
    }

    fn show(&self, rev_path: &str) -> String {
        self.git_ok(&["show", rev_path])
    }

    /// Raw git on the sandbox repository: how "another session" or a hand-run
    /// command touches the index without telling nit.
    fn git(&self, args: &[&str]) -> Output {
        self.base("git")
            .arg("--git-dir")
            .arg(self.repo())
            .arg("--work-tree")
            .arg(&self.home)
            .args(args)
            .output()
            .unwrap()
    }

    fn git_ok(&self, args: &[&str]) -> String {
        let out = self.git(args);
        assert!(
            out.status.success(),
            "git {:?}: {}",
            args,
            text(&out.stderr)
        );
        text(&out.stdout)
    }

    fn write(&self, name: &str, content: &str) {
        let path = self.home.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    /// Staged paths as their real names.
    fn staged(&self) -> Vec<String> {
        self.git_ok(&["diff", "--cached", "--name-only", "-z"])
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(String::from)
            .collect()
    }

    /// Paths of the newest commit as their real names.
    fn committed(&self) -> Vec<String> {
        self.git_ok(&[
            "show",
            "--name-only",
            "--format=",
            "-z",
            "--no-renames",
            "HEAD",
        ])
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(String::from)
        .collect()
    }

    fn commit_count(&self) -> usize {
        let out = self.git(&["rev-list", "--count", "HEAD"]);
        if !out.status.success() {
            return 0; // no commit yet
        }
        text(&out.stdout).trim().parse().unwrap()
    }

    fn subject(&self) -> String {
        self.git_ok(&["log", "-1", "--format=%s"])
            .trim()
            .to_string()
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

fn said(out: &Output) -> String {
    format!("{}{}", text(&out.stdout), text(&out.stderr))
}

fn names(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn a_file_name_with_non_ascii_letters_is_committed() {
    let sb = Sandbox::new();
    sb.write("docs/räksmörgås 2019.txt", "a\n");
    sb.write("docs/plain.txt", "b\n");

    let add = sb.nit(&["add", "docs/räksmörgås 2019.txt", "docs/plain.txt"]);
    assert!(add.status.success(), "{}", said(&add));
    let commit = sb.nit(&["commit", "-m", "two files"]);

    assert!(commit.status.success(), "{}", said(&commit));
    assert_eq!(
        sb.committed(),
        names(&["docs/plain.txt", "docs/räksmörgås 2019.txt"])
    );
    assert!(
        sb.staged().is_empty(),
        "nothing may be left staged: {:?}",
        sb.staged()
    );
}

#[test]
fn a_file_only_made_executable_is_not_stale_and_discard_leaves_it_executable() {
    use std::os::unix::fs::PermissionsExt;
    let sb = Sandbox::new();
    sb.write("bin/tool", "#!/bin/sh\necho hi\n");
    assert!(sb.nit(&["add", "bin/tool"]).status.success());
    assert!(sb.nit(&["commit", "-m", "a tool"]).status.success());
    let path = sb.home.join("bin/tool");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();

    let out = sb.nit(&["discard", "bin/tool"]);

    assert!(!out.status.success(), "{}", said(&out));
    assert!(
        said(&out).contains("only its mode changed"),
        "{}",
        said(&out)
    );
    let mode = fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o111, 0o111, "the file must still be executable");
}

#[test]
fn a_commit_git_refuses_is_reported_as_a_failure_and_the_record_is_kept() {
    let sb = Sandbox::new();
    let hook = sb.repo().join("hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/sh\necho 'hook says no' >&2\nexit 1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
    sb.write("a.txt", "a\n");
    assert!(sb.nit(&["add", "a.txt"]).status.success());

    let refused = sb.nit(&["commit", "-m", "x"]);

    assert!(
        !refused.status.success(),
        "git refused, so nit must fail: {}",
        said(&refused)
    );
    assert!(
        !said(&refused).contains("nit: committed"),
        "must not claim a commit: {}",
        said(&refused)
    );
    assert_eq!(sb.commit_count(), 0);
    assert_eq!(sb.my_staged(), names(&["a.txt"]));

    // The record of what this session staged survived the refusal: once git
    // is willing, the same `nit commit` goes through with no new `nit add`.
    fs::remove_file(&hook).unwrap();
    let retried = sb.nit(&["commit", "-m", "x"]);
    assert!(retried.status.success(), "{}", said(&retried));
    assert_eq!(sb.committed(), names(&["a.txt"]));
}

#[test]
fn a_session_that_staged_nothing_is_refused_and_can_claim_paths_by_naming_them() {
    let sb = Sandbox::new();
    sb.write("theirs.txt", "t\n");
    sb.git_ok(&["add", "theirs.txt"]); // staged outside nit: no session owns it

    let refused = sb.nit(&["commit", "-m", "x"]);

    assert!(
        !refused.status.success(),
        "the whole index must not be committed for a session that staged nothing: {}",
        said(&refused)
    );
    assert!(
        said(&refused).contains("theirs.txt"),
        "the refusal names what is staged: {}",
        said(&refused)
    );
    assert_eq!(sb.commit_count(), 0);

    // Naming an already staged path claims it for this session.
    assert!(sb.nit(&["add", "theirs.txt"]).status.success());
    let claimed = sb.nit(&["commit", "-m", "claimed"]);
    assert!(claimed.status.success(), "{}", said(&claimed));
    assert_eq!(sb.committed(), names(&["theirs.txt"]));
}

#[test]
fn another_sessions_staged_path_is_left_staged_and_named() {
    let sb = Sandbox::new();
    sb.write("theirs.txt", "t\n");
    sb.git_ok(&["add", "theirs.txt"]);
    sb.write("mine.txt", "m\n");
    assert!(sb.nit(&["add", "mine.txt"]).status.success());

    let commit = sb.nit(&["commit", "-m", "mine"]);

    assert!(commit.status.success(), "{}", said(&commit));
    assert_eq!(sb.committed(), names(&["mine.txt"]));
    assert_eq!(sb.staged(), names(&["theirs.txt"]));
    assert!(said(&commit).contains("theirs.txt"), "{}", said(&commit));
}

#[test]
fn adding_a_path_git_rejects_fails() {
    let sb = Sandbox::new();
    let add = sb.nit(&["add", "no-such-file.txt"]);
    assert!(
        !add.status.success(),
        "git could not add it, so nit add must fail: {}",
        said(&add)
    );
}

/// Leaves a merge in progress with `f.txt` in conflict.
fn conflicting_merge(sb: &Sandbox) {
    sb.write("f.txt", "base\n");
    sb.git_ok(&["add", "f.txt"]);
    sb.git_ok(&["commit", "-q", "-m", "base"]);
    sb.git_ok(&["checkout", "-q", "-b", "other"]);
    sb.write("f.txt", "theirs\n");
    sb.git_ok(&["commit", "-q", "-am", "theirs"]);
    sb.git_ok(&["checkout", "-q", "main"]);
    sb.write("f.txt", "ours\n");
    sb.git_ok(&["commit", "-q", "-am", "ours"]);
    let merge = sb.git(&["merge", "-q", "other"]);
    assert!(!merge.status.success(), "the merge must stop on a conflict");
}

#[test]
fn a_merge_with_a_conflict_left_is_not_concluded() {
    let sb = Sandbox::new();
    conflicting_merge(&sb);

    let commit = sb.nit(&["commit", "-m", "merge"]);

    assert!(!commit.status.success(), "{}", said(&commit));
    assert!(said(&commit).contains("f.txt"), "{}", said(&commit));
    assert!(sb.repo().join("MERGE_HEAD").exists());
}

#[test]
fn a_resolved_merge_is_concluded() {
    let sb = Sandbox::new();
    conflicting_merge(&sb);
    sb.write("f.txt", "both\n");
    assert!(sb.nit(&["add", "f.txt"]).status.success());

    let commit = sb.nit(&["commit", "-m", "merge other"]);

    assert!(commit.status.success(), "{}", said(&commit));
    assert!(
        !sb.repo().join("MERGE_HEAD").exists(),
        "the merge must be over"
    );
    let parents = sb.git_ok(&["log", "-1", "--format=%P"]);
    assert_eq!(
        parents.split_whitespace().count(),
        2,
        "a merge commit has two parents"
    );
    assert_eq!(sb.subject(), "merge other");
}

#[test]
fn amend_rewords_the_last_commit_and_leaves_staged_changes_out() {
    let sb = Sandbox::new();
    sb.write("a.txt", "a\n");
    assert!(sb.nit(&["add", "a.txt"]).status.success());
    assert!(sb.nit(&["commit", "-m", "frist"]).status.success());
    sb.write("theirs.txt", "t\n");
    sb.git_ok(&["add", "theirs.txt"]);

    let amend = sb.nit(&["commit", "--amend", "-m", "first"]);

    assert!(amend.status.success(), "{}", said(&amend));
    assert_eq!(sb.commit_count(), 1);
    assert_eq!(sb.subject(), "first");
    assert_eq!(sb.committed(), names(&["a.txt"]));
    assert_eq!(sb.staged(), names(&["theirs.txt"]));
}

#[test]
fn amend_adds_this_sessions_paths_and_keeps_the_message() {
    let sb = Sandbox::new();
    sb.write("a.txt", "a\n");
    assert!(sb.nit(&["add", "a.txt"]).status.success());
    assert!(sb.nit(&["commit", "-m", "first"]).status.success());
    sb.write("b.txt", "b\n");
    assert!(sb.nit(&["add", "b.txt"]).status.success());

    let amend = sb.nit(&["commit", "--amend"]);

    assert!(amend.status.success(), "{}", said(&amend));
    assert_eq!(sb.commit_count(), 1);
    assert_eq!(sb.subject(), "first");
    assert_eq!(sb.committed(), names(&["a.txt", "b.txt"]));
    assert!(sb.staged().is_empty());
}

#[test]
fn amend_is_refused_once_the_commit_is_on_the_remote() {
    let sb = Sandbox::new();
    let remote: &Path = &sb.home.join("remote.git");
    let init = sb
        .base("git")
        .args(["init", "-q", "--bare", "-b", "main"])
        .arg(remote)
        .output()
        .unwrap();
    assert!(init.status.success());
    sb.write("a.txt", "a\n");
    assert!(sb.nit(&["add", "a.txt"]).status.success());
    assert!(sb.nit(&["commit", "-m", "first"]).status.success());
    sb.git_ok(&["remote", "add", "origin", remote.to_str().unwrap()]);
    sb.git_ok(&["push", "-q", "-u", "origin", "main"]);

    let amend = sb.nit(&["commit", "--amend", "-m", "reworded"]);

    assert!(!amend.status.success(), "{}", said(&amend));
    assert_eq!(
        sb.subject(),
        "first",
        "a pushed commit must not be rewritten"
    );
}

#[test]
fn a_path_list_commits_only_those_paths_and_keeps_the_rest_staged() {
    // The decision logger commits its own line from inside a session that
    // may have other work staged; that work must stay staged and stay the
    // session's (2026-10-15, drift steward).
    let sb = Sandbox::new();
    sb.write(".claude/log.jsonl", "{\"a\":1}\n");
    sb.write("docs/draft.md", "half done\n");
    assert!(
        sb.nit(&["add", ".claude/log.jsonl", "docs/draft.md"])
            .status
            .success()
    );

    let abs = sb.home.join(".claude/log.jsonl");
    let commit = sb.nit(&["commit", "-m", "log line", "--", abs.to_str().unwrap()]);

    assert!(commit.status.success(), "{}", said(&commit));
    assert_eq!(sb.committed(), names(&[".claude/log.jsonl"]));
    assert_eq!(sb.my_staged(), names(&["docs/draft.md"]));
    // The rest is still this session's: a plain commit now takes it.
    let rest = sb.nit(&["commit", "-m", "the draft"]);
    assert!(rest.status.success(), "{}", said(&rest));
    assert_eq!(sb.committed(), names(&["docs/draft.md"]));
}

#[test]
fn a_path_list_naming_a_path_this_session_did_not_stage_is_refused() {
    let sb = Sandbox::new();
    sb.write("a.md", "a\n");
    sb.write("b.md", "b\n");
    assert!(sb.nit(&["add", "a.md"]).status.success());
    sb.git_ok(&["add", "b.md"]); // staged without nit: nobody's

    let commit = sb.nit(&["commit", "-m", "x", "--", "b.md"]);

    assert!(!commit.status.success(), "{}", said(&commit));
    assert_eq!(sb.commit_count(), 0);
}

// ─── A private staging area per session (2026-10-18) ──────────────────────
// docs/session_private_index_design_2026-10-18.md

#[test]
fn two_sessions_each_commit_only_their_own_and_the_shared_index_stays_clean() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    sb.write("a.txt", "a\n");
    sb.write("b.txt", "b\n");
    sb.ok_as("A", &["add", "a.txt"]);
    sb.ok_as("B", &["add", "b.txt"]);
    assert!(
        sb.staged().is_empty(),
        "staging never reaches the shared index: {:?}",
        sb.staged()
    );

    sb.ok_as("A", &["commit", "-m", "A's"]);
    assert_eq!(sb.committed(), names(&["a.txt"]));
    sb.ok_as("B", &["commit", "-m", "B's"]);
    assert_eq!(sb.committed(), names(&["b.txt"]));
    assert!(sb.staged().is_empty(), "{:?}", sb.staged());
    assert!(
        sb.git_ok(&["status", "--porcelain", "--untracked-files=no"])
            .trim()
            .is_empty()
    );
}

#[test]
fn a_commit_landing_between_add_and_commit_is_kept() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    sb.write("a.txt", "a\n");
    sb.ok_as("A", &["add", "a.txt"]);
    sb.write("b.txt", "b\n");
    sb.ok_as("B", &["add", "b.txt"]);
    sb.ok_as("B", &["commit", "-m", "B's"]);

    sb.ok_as("A", &["commit", "-m", "A's"]);

    assert_eq!(sb.committed(), names(&["a.txt"]));
    assert_eq!(
        sb.git_ok(&["log", "-1", "--format=%s", "HEAD~1"]).trim(),
        "B's"
    );
    assert_eq!(sb.show("HEAD:b.txt"), "b\n", "B's file survives A's commit");
}

#[test]
fn a_path_another_session_committed_since_staging_is_refused() {
    let sb = Sandbox::new();
    sb.base_commit(&[("x.txt", "base\n")]);
    sb.write("x.txt", "A's version\n");
    sb.ok_as("A", &["add", "x.txt"]);
    sb.write("x.txt", "B's version\n");
    sb.ok_as("B", &["add", "x.txt"]);
    sb.ok_as("B", &["commit", "-m", "B's"]);

    let refused = sb.nit_as("A", &["commit", "-m", "A's"]);

    assert!(!refused.status.success(), "{}", said(&refused));
    assert!(said(&refused).contains("x.txt"), "{}", said(&refused));
    assert_eq!(sb.subject(), "B's", "B's commit stands");
    assert_eq!(sb.show("HEAD:x.txt"), "B's version\n");
}

#[test]
fn a_file_committed_twice_while_another_stays_staged_is_not_blamed_on_someone_else() {
    // 2026-10-25: with connections.md left staged, every commit of a session put the paths it
    // had just committed back into the session's record, based on the commit before. The next
    // commit of the same file was refused as "committed by someone else", naming the session's
    // own commit.
    let sb = Sandbox::new();
    sb.base_commit(&[("doc.md", "v1\n"), ("other.md", "o1\n")]);
    sb.write("doc.md", "v2\n");
    sb.write("other.md", "o2\n");
    sb.ok_as("A", &["add", "doc.md", "other.md"]);
    sb.ok_as("A", &["commit", "-m", "doc v2", "--", "doc.md"]);
    assert_eq!(sb.show("HEAD:doc.md"), "v2\n");

    sb.write("doc.md", "v3\n");
    sb.ok_as("A", &["add", "doc.md"]);
    let second = sb.nit_as("A", &["commit", "-m", "doc v3", "--", "doc.md"]);

    assert!(second.status.success(), "{}", said(&second));
    assert_eq!(sb.show("HEAD:doc.md"), "v3\n");
    assert_eq!(
        sb.show("HEAD:other.md"),
        "o1\n",
        "the other staged file stays out"
    );
}

#[test]
fn what_was_staged_is_committed_not_a_later_edit() {
    let sb = Sandbox::new();
    sb.write("a.txt", "staged\n");
    assert!(sb.nit(&["add", "a.txt"]).status.success());
    sb.write("a.txt", "edited after staging\n");

    let commit = sb.nit(&["commit", "-m", "x"]);

    assert!(commit.status.success(), "{}", said(&commit));
    assert_eq!(sb.show("HEAD:a.txt"), "staged\n");
    assert_eq!(
        fs::read_to_string(sb.home.join("a.txt")).unwrap(),
        "edited after staging\n"
    );
}

#[test]
fn a_removal_staged_with_nit_rm_is_this_sessions() {
    let sb = Sandbox::new();
    sb.base_commit(&[("old.txt", "o\n"), ("keep.txt", "k\n")]);
    let rm = sb.nit(&["rm", "--cached", "-q", "old.txt"]);
    assert!(rm.status.success(), "{}", said(&rm));

    let commit = sb.nit(&["commit", "-m", "untrack old.txt"]);

    assert!(commit.status.success(), "{}", said(&commit));
    assert!(
        sb.git_ok(&["ls-files", "old.txt"]).trim().is_empty(),
        "no longer tracked"
    );
    assert!(sb.home.join("old.txt").exists(), "the file stays on disk");
    assert_eq!(sb.show("HEAD:keep.txt"), "k\n");
}

#[test]
fn untracking_a_rendered_template_target_records_the_removal() {
    // spela's config, 2026-10-18: the commit deployed the template first, and
    // the pathspec commit then took the fresh render over the staged removal.
    let sb = Sandbox::new();
    sb.base_commit(&[(".config/app/config.toml", "a = 1\n")]);
    sb.write("dotfiles/templates/.config/app/config.toml.tmpl", "a = 1\n");
    sb.write(".gitignore", ".config/app/config.toml\n");
    assert!(
        sb.nit(&["rm", "--cached", "-q", ".config/app/config.toml"])
            .status
            .success()
    );
    assert!(
        sb.nit(&[
            "add",
            "dotfiles/templates/.config/app/config.toml.tmpl",
            ".gitignore"
        ])
        .status
        .success()
    );

    let mut commit = sb.nit(&["commit", "-m", "template it"]);
    if !commit.status.success() && said(&commit).contains("re-run nit commit") {
        commit = sb.nit(&["commit", "-m", "template it"]);
    }

    assert!(commit.status.success(), "{}", said(&commit));
    assert!(
        sb.git_ok(&["ls-files", ".config/app/config.toml"])
            .trim()
            .is_empty(),
        "the rendered target must not be tracked"
    );
    assert!(
        sb.home.join(".config/app/config.toml").exists(),
        "the target is rendered"
    );
}

#[test]
fn amending_another_sessions_commit_is_refused() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    sb.write("a.txt", "a\n");
    sb.ok_as("A", &["add", "a.txt"]);
    sb.ok_as("A", &["commit", "-m", "A's"]);
    sb.write("b.txt", "b\n");
    sb.ok_as("B", &["add", "b.txt"]);
    sb.ok_as("B", &["commit", "-m", "B's"]);

    let amend = sb.nit_as("A", &["commit", "--amend", "-m", "A's, reworded"]);

    assert!(!amend.status.success(), "{}", said(&amend));
    assert_eq!(sb.subject(), "B's", "B's commit is untouched");
    assert_eq!(sb.commit_count(), 3);
}

#[test]
fn a_reused_session_id_does_not_inherit_staging() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    sb.write("a.txt", "a\n");
    sb.ok_as("7", &["add", "a.txt"]);

    // Same id, another start time: a new process that got the same PID.
    let out = sb
        .base(env!("CARGO_BIN_EXE_nit"))
        .env("NIT_SESSION_ANCHOR", "7")
        .env("NIT_SESSION_STARTED", "t1")
        .args(["commit", "-m", "x"])
        .output()
        .unwrap();

    assert!(!out.status.success(), "{}", said(&out));
    assert_eq!(
        sb.commit_count(),
        1,
        "nothing of the ended session was committed"
    );
}

#[test]
fn staging_done_by_the_old_nit_is_adopted() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    sb.write("a.txt", "a\n");
    sb.git_ok(&["add", "a.txt"]);
    let list = sb.home.join(".local/share/nit/staged/42.json");
    fs::create_dir_all(list.parent().unwrap()).unwrap();
    fs::write(&list, "[\"a.txt\"]").unwrap();

    let commit = sb.nit_as("42", &["commit", "-m", "from before the upgrade"]);

    assert!(commit.status.success(), "{}", said(&commit));
    assert_eq!(sb.committed(), names(&["a.txt"]));
    assert!(sb.staged().is_empty(), "{:?}", sb.staged());
}

#[test]
fn diff_cached_shows_only_this_sessions_staging() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    sb.write("a.txt", "a\n");
    sb.write("b.txt", "b\n");
    sb.ok_as("A", &["add", "a.txt"]);
    sb.ok_as("B", &["add", "b.txt"]);

    let a = sb.ok_as("A", &["diff", "--cached", "--name-only"]);

    assert!(a.contains("a.txt") && !a.contains("b.txt"), "{a}");
}

#[test]
fn staging_part_of_a_file_on_the_session_index_is_committed_as_staged() {
    // 2026-09-30: a session staged two rows of a file other sessions were also
    // editing; the pathspec commit then took the whole work-tree file.
    let sb = Sandbox::new();
    sb.base_commit(&[("rows.md", "one\ntwo\n")]);
    sb.write(
        "rows.md",
        "one\nTWO\nthree (another session's, unfinished)\n",
    );
    let index = sb.ok_as("A", &["session-index"]);
    let index = index.lines().last().unwrap().trim().to_string();
    let patch = "--- a/rows.md\n+++ b/rows.md\n@@ -1,2 +1,2 @@\n one\n-two\n+TWO\n";
    sb.write("p.patch", patch);
    let apply = sb
        .base("git")
        .env("GIT_INDEX_FILE", &index)
        .args(["--git-dir"])
        .arg(sb.repo())
        .args(["--work-tree"])
        .arg(&sb.home)
        .args(["apply", "--cached", "p.patch"])
        .output()
        .unwrap();
    assert!(apply.status.success(), "{}", said(&apply));

    sb.ok_as("A", &["commit", "-m", "TWO only"]);

    assert_eq!(sb.show("HEAD:rows.md"), "one\nTWO\n");
}

#[test]
fn a_path_already_committed_exactly_as_staged_is_not_a_conflict() {
    // The nightly commits an always_commit file; a session that had staged the
    // same content must not be refused for it.
    let sb = Sandbox::new();
    sb.base_commit(&[("x.txt", "base\n")]);
    sb.write("x.txt", "same\n");
    sb.write("y.txt", "y\n");
    sb.ok_as("A", &["add", "x.txt", "y.txt"]);
    sb.ok_as("B", &["add", "x.txt"]);
    sb.ok_as("B", &["commit", "-m", "B's"]);

    let said = sb.ok_as("A", &["commit", "-m", "A's"]);

    assert!(said.contains("already in HEAD"), "{said}");
    assert_eq!(sb.committed(), names(&["y.txt"]));
    // And with nothing else staged, it is a quiet success, not a failure.
    sb.write("z.txt", "z\n");
    sb.ok_as("C", &["add", "z.txt"]);
    sb.ok_as("D", &["add", "z.txt"]);
    sb.ok_as("D", &["commit", "-m", "D's"]);
    let quiet = sb.ok_as("C", &["commit", "-m", "C's"]);
    assert!(quiet.contains("nothing left to commit"), "{quiet}");
    assert_eq!(sb.subject(), "D's");
}

// ---------------------------------------------------------------------------
// Staging a path again puts it on top of HEAD as it is now (2026-11-30).
//
// The refusal above told the session to `nit add` the path again, and that could
// not work: the version a path was staged on was recorded once and never moved,
// so re-adding, `nit reset` and `nit commit -- <path>` were all refused for as
// long as the session lived (5, 12, 15, 25 and 30 November 2026).
// ---------------------------------------------------------------------------

/// A staged `x.txt` with A's line, then B's commit of the same file without it,
/// and the work tree holding both, as two sessions editing one file leave it.
fn b_commits_x_without_as_line(sb: &Sandbox) {
    sb.base_commit(&[("x.txt", "one\ntwo\n")]);
    sb.write("x.txt", "one\ntwo\nA's line\n");
    sb.ok_as("A", &["add", "x.txt"]);
    sb.write("x.txt", "B's line\none\ntwo\n");
    sb.ok_as("B", &["add", "x.txt"]);
    sb.ok_as("B", &["commit", "-m", "B's"]);
    sb.write("x.txt", "B's line\none\ntwo\nA's line\n");
}

#[test]
fn adding_a_path_again_after_another_sessions_commit_commits_it() {
    let sb = Sandbox::new();
    b_commits_x_without_as_line(&sb);
    let refused = sb.nit_as("A", &["commit", "-m", "A's"]);
    assert!(
        !refused.status.success(),
        "without the re-add it is still refused: {}",
        said(&refused)
    );
    assert_eq!(sb.subject(), "B's");

    sb.ok_as("A", &["add", "x.txt"]);
    let commit = sb.nit_as("A", &["commit", "-m", "A's"]);

    assert!(commit.status.success(), "{}", said(&commit));
    assert_eq!(sb.subject(), "A's");
    assert_eq!(sb.show("HEAD:x.txt"), "B's line\none\ntwo\nA's line\n");
}

#[test]
fn a_staged_version_equal_to_the_file_on_disk_commits_without_adding_it_again() {
    // 2026-11-30: another session committed the file with this session's hunks
    // left out. What this session had staged was already the whole work-tree
    // file, so adding it again would have staged the same bytes; the refusal
    // asked for it anyway, and the re-add could not clear it.
    let sb = Sandbox::new();
    sb.base_commit(&[("x.txt", "one\ntwo\n")]);
    let both = "B's line\none\ntwo\nA's line\n";
    sb.write("x.txt", both);
    sb.ok_as("A", &["add", "x.txt"]);
    sb.write("x.txt", "B's line\none\ntwo\n");
    sb.ok_as("B", &["add", "x.txt"]);
    sb.ok_as("B", &["commit", "-m", "B's"]);
    sb.write("x.txt", both);

    let commit = sb.nit_as("A", &["commit", "-m", "A's"]);

    assert!(commit.status.success(), "{}", said(&commit));
    assert!(
        !said(&commit).contains("missing lines"),
        "{}",
        said(&commit)
    );
    assert_eq!(sb.show("HEAD:x.txt"), both);
}

#[test]
fn adding_a_path_again_counts_even_when_it_changes_nothing_in_the_index() {
    // A file edited after staging is refused; put back as it was staged and
    // added again, the add changes no index entry and still has to count.
    let sb = Sandbox::new();
    b_commits_x_without_as_line(&sb);
    assert!(!sb.nit_as("A", &["commit", "-m", "A's"]).status.success());
    sb.write("x.txt", "one\ntwo\nA's line\n");
    sb.write("other.txt", "o\n");

    sb.ok_as("A", &["add", "x.txt", "other.txt"]);
    let commit = sb.nit_as("A", &["commit", "-m", "A's", "--", "other.txt"]);

    assert!(commit.status.success(), "{}", said(&commit));
    let record = fs::read_to_string(sb.home.join(".local/share/nit/sessions/A.json")).unwrap();
    let head_blob = sb.git_ok(&["rev-parse", "HEAD:x.txt"]);
    assert!(
        record.contains(head_blob.trim()),
        "x.txt is now staged on HEAD's version: {record}"
    );
}

/// `x.txt` staged by A with a line at the end; B then commits a line at the
/// top; the file on disk is left as A staged it, without B's line.
fn the_file_on_disk_lost_bs_line(sb: &Sandbox) -> String {
    let body = "1\n2\n3\n4\n5\n6\n7\n";
    sb.base_commit(&[("x.txt", body)]);
    let mine = format!("{body}A's line\n");
    sb.write("x.txt", &mine);
    sb.ok_as("A", &["add", "x.txt"]);
    sb.write("x.txt", &format!("B's line\n{body}"));
    sb.ok_as("B", &["add", "x.txt"]);
    sb.ok_as("B", &["commit", "-m", "B's"]);
    sb.write("x.txt", &mine);
    mine
}

#[test]
fn a_staged_version_missing_the_other_commits_lines_is_refused_and_named() {
    let sb = Sandbox::new();
    the_file_on_disk_lost_bs_line(&sb);

    let refused = sb.nit_as("A", &["commit", "-m", "A's"]);

    assert!(!refused.status.success(), "{}", said(&refused));
    assert!(
        said(&refused).contains("missing lines"),
        "{}",
        said(&refused)
    );
    assert!(said(&refused).contains("B's"), "{}", said(&refused));
    assert_eq!(sb.subject(), "B's");
}

#[test]
fn adding_such_a_path_again_says_what_is_missing_and_then_commits() {
    let sb = Sandbox::new();
    let mine = the_file_on_disk_lost_bs_line(&sb);
    assert!(!sb.nit_as("A", &["commit", "-m", "A's"]).status.success());

    let add = sb.ok_as("A", &["add", "x.txt"]);
    assert!(add.contains("missing lines"), "{add}");
    let commit = sb.nit_as("A", &["commit", "-m", "A's"]);

    assert!(commit.status.success(), "{}", said(&commit));
    assert_eq!(sb.show("HEAD:x.txt"), mine, "committed as staged");
}

#[test]
fn a_staged_removal_of_a_path_another_session_committed_is_named_with_its_way_through() {
    let sb = Sandbox::new();
    sb.base_commit(&[("old.txt", "o\n")]);
    sb.ok_as("A", &["rm", "--cached", "-q", "old.txt"]);
    sb.write("old.txt", "o\nB's line\n");
    sb.ok_as("B", &["add", "old.txt"]);
    sb.ok_as("B", &["commit", "-m", "B's"]);

    let refused = sb.nit_as("A", &["commit", "-m", "untrack"]);
    assert!(!refused.status.success(), "{}", said(&refused));
    assert!(said(&refused).contains("nit reset"), "{}", said(&refused));

    sb.ok_as("A", &["reset", "-q", "--", "old.txt"]);
    sb.ok_as("A", &["rm", "--cached", "-q", "old.txt"]);
    let commit = sb.nit_as("A", &["commit", "-m", "untrack"]);
    assert!(commit.status.success(), "{}", said(&commit));
    assert!(sb.git_ok(&["ls-files", "old.txt"]).trim().is_empty());
}

#[test]
fn a_mode_change_alone_is_committed() {
    let sb = Sandbox::new();
    sb.base_commit(&[("run.sh", "#!/bin/sh\n")]);
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(sb.home.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    sb.ok_as("A", &["add", "run.sh"]);

    let commit = sb.nit_as("A", &["commit", "-m", "make it runnable"]);

    assert!(commit.status.success(), "{}", said(&commit));
    assert!(
        sb.git_ok(&["ls-tree", "HEAD", "run.sh"])
            .starts_with("100755"),
        "{}",
        sb.git_ok(&["ls-tree", "HEAD", "run.sh"])
    );
}

#[test]
fn unstaging_a_path_another_session_committed_forgets_it() {
    let sb = Sandbox::new();
    b_commits_x_without_as_line(&sb);

    sb.ok_as("A", &["reset", "-q", "--", "x.txt"]);

    let staged = sb.ok_as("A", &["diff", "--cached", "--name-only"]);
    assert!(staged.trim().is_empty(), "nothing is staged: {staged}");
    // And staged afresh it commits, with no trace of the earlier refusal.
    sb.ok_as("A", &["add", "x.txt"]);
    let commit = sb.nit_as("A", &["commit", "-m", "A's"]);
    assert!(commit.status.success(), "{}", said(&commit));
    assert_eq!(sb.show("HEAD:x.txt"), "B's line\none\ntwo\nA's line\n");
}

#[test]
fn a_path_committed_with_raw_git_from_the_session_index_can_be_committed_again() {
    // The way through until 2026-11-30 was a raw `git commit` on the session's
    // index. The session's next commit of the same path was then refused,
    // naming that raw commit as someone else's.
    let sb = Sandbox::new();
    sb.base_commit(&[("x.txt", "v1\n")]);
    sb.write("x.txt", "v2\n");
    sb.ok_as("A", &["add", "x.txt"]);
    let index = sb.ok_as("A", &["session-index"]);
    let index = index.lines().last().unwrap().trim().to_string();
    let raw = sb
        .base("git")
        .env("GIT_INDEX_FILE", &index)
        .arg("--git-dir")
        .arg(sb.repo())
        .arg("--work-tree")
        .arg(&sb.home)
        .args(["commit", "-q", "-m", "raw"])
        .output()
        .unwrap();
    assert!(raw.status.success(), "{}", said(&raw));

    sb.write("x.txt", "v3\n");
    sb.ok_as("A", &["add", "x.txt"]);
    let commit = sb.nit_as("A", &["commit", "-m", "v3"]);

    assert!(commit.status.success(), "{}", said(&commit));
    assert_eq!(sb.show("HEAD:x.txt"), "v3\n");
}

#[test]
fn a_refused_commit_does_not_make_what_landed_meanwhile_this_sessions() {
    // A commit waits for the lock (a pull, or another session's commit, holds
    // it), HEAD moves, and the commit is then refused. The session's index had
    // been rebuilt on the new HEAD while its record still named the old one, so
    // the next command read every path the other commits had changed as staged
    // by this session, and a later commit would have reverted them.
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let sb = Sandbox::new();
    sb.base_commit(&[("x.txt", "one\n"), ("d.txt", "d1\n")]);
    sb.write("x.txt", "one\nA's line\n");
    sb.ok_as("A", &["add", "x.txt"]);

    let lock_path = sb.home.join(".local/share/nit/commit.lock");
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .unwrap();
    lock.lock().unwrap();
    let mut waiting = sb
        .base(env!("CARGO_BIN_EXE_nit"))
        .env("NIT_SESSION_ANCHOR", "A")
        .env("NIT_SESSION_STARTED", "t0")
        .args(["commit", "-m", "A's"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut err = BufReader::new(waiting.stderr.take().unwrap());
    let mut line = String::new();
    while !line.contains("waiting for another nit commit") {
        line.clear();
        assert!(err.read_line(&mut line).unwrap() > 0, "nit never waited");
    }
    // What lands while A waits: the same file, and one A never touched.
    sb.write("x.txt", "B's line\none\n");
    sb.write("d.txt", "d2\n");
    sb.git_ok(&["add", "x.txt", "d.txt"]);
    sb.git_ok(&["commit", "-q", "-m", "B's"]);
    sb.write("x.txt", "B's line\none\nA's line\n");
    lock.unlock().unwrap();
    let mut rest = String::new();
    std::io::Read::read_to_string(&mut err, &mut rest).unwrap();
    assert!(!waiting.wait().unwrap().success(), "refused: {rest}");

    sb.write("d.txt", "d3\n");
    sb.git_ok(&["add", "d.txt"]);
    sb.git_ok(&["commit", "-q", "-m", "B's again"]);

    let staged = sb.ok_as("A", &["diff", "--cached", "--name-only"]);
    assert_eq!(staged.trim(), "x.txt", "only A's own path is A's");
}

// ---------------------------------------------------------------------------
// The review gate asks only when a deployed file holds something to lose
// (2026-10-18). Until then every source edit after a review blocked, and the
// review a session wrote before a deploy outlived it, so the next commit of the
// same template was refused with nothing drifted.
// ---------------------------------------------------------------------------

const SRC: &str = "dotfiles/templates/.config/app/conf.toml.tmpl";
const TARGET: &str = ".config/app/conf.toml";

impl Sandbox {
    /// What deploys replaced in the target and kept, oldest first.
    fn kept(&self) -> String {
        kept_of(&self.home, TARGET)
    }

    fn target(&self) -> String {
        fs::read_to_string(self.home.join(TARGET)).unwrap_or_default()
    }

    fn commit_template_once(&self, session: &str, value: &str, stage: &str, msg: &str) -> Output {
        self.write(SRC, value);
        self.ok_as(session, &["add", stage]);
        self.nit_as(session, &["commit", "-m", msg])
    }
}

fn kept_of(home: &Path, target: &str) -> String {
    let dir = home.join(".local/share/nit/replaced").join(target);
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "diff"))
        .collect();
    files.sort();
    files
        .iter()
        .map(|f| fs::read_to_string(f).unwrap())
        .collect()
}

#[test]
fn an_untouched_template_commits_in_one_call_every_time() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    for (n, value, stage) in [
        (1, "a = 1\n", SRC),
        (2, "a = 2\n", SRC),
        (3, "a = 3\n", TARGET),
    ] {
        let out = sb.commit_template_once("A", value, stage, &format!("edit {n}"));
        assert!(out.status.success(), "commit {n}: {}", said(&out));
        assert!(
            sb.target().contains(value.trim()),
            "commit {n} deployed: {:?}\n{}",
            sb.target(),
            said(&out)
        );
    }
}

#[test]
fn a_hand_edited_target_is_shown_once_then_the_template_wins() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    assert!(
        sb.commit_template_once("A", "a = 1\n", SRC, "first")
            .status
            .success()
    );
    sb.write(TARGET, &format!("{}b = 9\n", sb.target()));

    let first = sb.commit_template_once("A", "a = 2\n", SRC, "second");
    assert!(!first.status.success(), "a hand edit must be shown first");
    assert!(said(&first).contains("b = 9"), "{}", said(&first));
    assert!(sb.target().contains("b = 9"), "nothing deployed yet");

    let second = sb.nit_as("A", &["commit", "-m", "second"]);
    assert!(second.status.success(), "{}", said(&second));
    assert!(sb.target().contains("a = 2") && !sb.target().contains("b = 9"));
    assert!(sb.kept().contains("b = 9"), "the hand edit is kept");
}

#[test]
fn a_target_edited_again_after_it_was_shown_is_shown_again() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    assert!(
        sb.commit_template_once("A", "a = 1\n", SRC, "first")
            .status
            .success()
    );
    sb.write(TARGET, &format!("{}b = 9\n", sb.target()));
    assert!(
        !sb.commit_template_once("A", "a = 2\n", SRC, "second")
            .status
            .success()
    );
    sb.write(TARGET, &format!("{}c = 7\n", sb.target()));

    let again = sb.nit_as("A", &["commit", "-m", "second"]);
    assert!(!again.status.success(), "the newer edit has not been seen");
    assert!(said(&again).contains("c = 7"), "{}", said(&again));
    assert!(sb.nit_as("A", &["commit", "-m", "second"]).status.success());
}

#[test]
fn another_sessions_look_at_a_hand_edit_does_not_count() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    assert!(
        sb.commit_template_once("A", "a = 1\n", SRC, "first")
            .status
            .success()
    );
    sb.write(TARGET, &format!("{}b = 9\n", sb.target()));
    sb.write(SRC, "a = 2\n");
    sb.ok_as("B", &["add", SRC]);
    assert!(
        !sb.nit_as("B", &["commit", "-m", "B looks"])
            .status
            .success()
    );

    sb.ok_as("A", &["add", SRC]);
    let a = sb.nit_as("A", &["commit", "-m", "A commits"]);
    assert!(
        !a.status.success(),
        "A has not seen the hand edit: {}",
        said(&a)
    );
}

#[test]
fn a_file_nit_never_wrote_is_shown_before_it_is_replaced() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    sb.write(TARGET, "mine = 1\n");

    let first = sb.commit_template_once("A", "a = 1\n", SRC, "template it");
    assert!(
        !first.status.success(),
        "an existing file must be shown first"
    );
    assert!(said(&first).contains("mine = 1"), "{}", said(&first));
    assert_eq!(sb.target(), "mine = 1\n", "nothing replaced yet");

    assert!(
        sb.nit_as("A", &["commit", "-m", "template it"])
            .status
            .success()
    );
    assert!(sb.target().contains("a = 1"));
    assert!(sb.kept().contains("mine = 1"), "what it held is kept");
}

// ---------------------------------------------------------------------------
// Only a command that prints what a deploy would replace counts as having seen it
// (2026-12-12). `nit add` of the deployed file and `nit add .` recorded a review without
// printing anything, and `nit pick` recorded one for a file nit never wrote that it listed
// as clean, so the next commit replaced that file in one call with nothing shown.
// ---------------------------------------------------------------------------

/// Commit `a = 1` from the template, then edit the deployed file by hand.
fn deployed_then_hand_edited(sb: &Sandbox, line: &str) {
    sb.base_commit(&[("seed.txt", "s\n")]);
    assert!(
        sb.commit_template_once("A", "a = 1\n", SRC, "first")
            .status
            .success()
    );
    sb.write(TARGET, &format!("{}{line}", sb.target()));
}

#[test]
fn adding_the_deployed_file_does_not_count_as_seeing_a_hand_edit() {
    let sb = Sandbox::new();
    deployed_then_hand_edited(&sb, "b = 9\n");

    let first = sb.commit_template_once("A", "a = 2\n", TARGET, "second");
    assert!(!first.status.success(), "not seen yet: {}", said(&first));
    assert!(said(&first).contains("b = 9"), "{}", said(&first));
    assert!(sb.target().contains("b = 9"), "nothing deployed yet");

    assert!(sb.nit_as("A", &["commit", "-m", "second"]).status.success());
    assert!(sb.target().contains("a = 2"));
}

#[test]
fn add_dot_does_not_count_as_seeing_a_hand_edit() {
    let sb = Sandbox::new();
    deployed_then_hand_edited(&sb, "b = 9\n");
    sb.write(SRC, "a = 2\n");
    let add = sb.ok_as("A", &["add", "."]);
    assert!(
        add.contains(TARGET),
        "the template holding an edit is named: {add}"
    );

    let first = sb.nit_as("A", &["commit", "-m", "second", "--", SRC]);
    assert!(!first.status.success(), "not seen yet: {}", said(&first));
    assert!(said(&first).contains("b = 9"), "{}", said(&first));
}

#[test]
fn pick_shows_a_file_nit_never_wrote_and_that_counts_as_seeing_it() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    sb.write(TARGET, "mine = 1\n");
    sb.write(SRC, "a = 1\n");
    sb.ok_as("A", &["add", SRC]);

    let pick = sb.ok_as("A", &["pick"]);
    assert!(pick.contains("mine = 1"), "shown, not called clean: {pick}");

    let commit = sb.nit_as("A", &["commit", "-m", "template it"]);
    assert!(commit.status.success(), "seen in pick: {}", said(&commit));
    assert!(sb.target().contains("a = 1"));
}

#[test]
fn pick_shows_the_edit_on_disk_now_not_only_an_older_one_it_kept() {
    let sb = Sandbox::new();
    deployed_then_hand_edited(&sb, "b = 9\n");
    assert!(
        !sb.commit_template_once("A", "a = 2\n", SRC, "second")
            .status
            .success()
    );
    assert!(sb.nit_as("A", &["commit", "-m", "second"]).status.success());
    sb.write(TARGET, &format!("{}c = 7\n", sb.target()));

    let pick = sb.ok_as("A", &["pick", TARGET]);
    assert!(pick.contains("c = 7"), "the edit on disk now: {pick}");
    assert!(
        pick.contains("b = 9"),
        "and the older one, still kept: {pick}"
    );
}

#[test]
fn apply_keeps_what_it_replaces_in_a_file_nit_never_wrote() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    sb.write(TARGET, "mine = 1\n");
    sb.write(SRC, "a = 1\n");

    let out = sb.ok_as("A", &["apply", TARGET]);
    assert!(sb.target().contains("a = 1"), "{out}");
    assert!(
        sb.kept().contains("mine = 1"),
        "what it held is kept: {out}"
    );
    assert!(out.contains("nit pick"), "and said: {out}");
}

#[test]
fn a_target_that_is_not_text_is_shown_and_kept_byte_for_byte() {
    // `defaults write` rewrites a plist in Apple's binary form. Read as text it looked
    // like a missing file, so the template went over it with nothing shown or kept.
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    assert!(
        sb.commit_template_once("A", "a = 1\n", SRC, "first")
            .status
            .success()
    );
    let binary: &[u8] = b"bplist00\xd1\x01\x02ZStartInterval\xff\x08";
    fs::write(sb.home.join(TARGET), binary).unwrap();

    let first = sb.commit_template_once("A", "a = 2\n", SRC, "second");
    assert!(!first.status.success(), "shown first: {}", said(&first));
    assert!(said(&first).contains("StartInterval"), "{}", said(&first));
    assert_eq!(fs::read(sb.home.join(TARGET)).unwrap(), binary, "untouched");

    assert!(sb.nit_as("A", &["commit", "-m", "second"]).status.success());
    let dir = sb.home.join(".local/share/nit/replaced").join(TARGET);
    let original = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "orig"))
        .expect("the exact file is kept");
    assert_eq!(fs::read(original).unwrap(), binary);
}

#[test]
fn dismissing_prints_and_removes_every_kept_copy() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    for (n, line) in [(1, "b = 1\n"), (2, "b = 2\n")] {
        sb.commit_template_once("A", &format!("a = {n}\n"), SRC, "template");
        sb.nit_as("A", &["commit", "-m", "template"]);
        sb.write(TARGET, &format!("{}{line}", sb.target()));
        sb.commit_template_once("A", &format!("a = {n}{n}\n"), SRC, "over it");
        assert!(
            sb.nit_as("A", &["commit", "-m", "over it"])
                .status
                .success()
        );
    }
    assert!(sb.kept().contains("+b = 1") && sb.kept().contains("+b = 2"));

    let out = sb.ok_as("A", &["pick", "--dismiss", TARGET]);
    assert!(out.contains("b = 1") && out.contains("b = 2"), "{out}");
    assert_eq!(sb.kept(), "");
    assert!(
        !sb.nit_as("A", &["pick", "--dismiss", TARGET])
            .status
            .success()
    );
}

// ---------------------------------------------------------------------------
// The stop is for changed settings (2026-12-12). It had fired twice for a file nit never
// wrote, both times on a LaunchAgent a session had written by hand and then made a
// template of: the same plist in other words. One session cut the output to its last two
// lines, saw no diff, and ran the commit again.
//
// The pair is real, from 2026-12-11; only the home path and the label's owner are changed.
// ---------------------------------------------------------------------------

// Not in ~/Library/LaunchAgents, which nit leaves alone on Linux.
const AGENT: &str = ".config/agents/com.example.imessage-contacts-patch.plist";
const BY_HAND: &str = include_str!("fixtures/agent_by_hand.plist");
const RENDERED: &str = include_str!("fixtures/agent_rendered.plist");

/// The agent on disk as `by_hand`, and the template that renders `RENDERED` staged.
fn agent_then_its_template(sb: &Sandbox, by_hand: &str) {
    sb.base_commit(&[("seed.txt", "s\n")]);
    sb.write(AGENT, by_hand);
    let (_header, body) = RENDERED.split_once('\n').unwrap();
    let src = format!("dotfiles/templates/{AGENT}.tmpl");
    sb.write(&src, body);
    sb.ok_as("A", &["add", &src]);
}

fn last_line(out: &Output) -> String {
    said(out).trim_end().lines().last().unwrap().to_string()
}

#[test]
fn a_file_with_the_same_settings_goes_through_with_its_text_kept() {
    let sb = Sandbox::new();
    agent_then_its_template(&sb, BY_HAND);

    let out = sb.nit_as("A", &["commit", "-m", "template it"]);

    assert!(out.status.success(), "{}", said(&out));
    let on_disk = fs::read_to_string(sb.home.join(AGENT)).unwrap();
    assert!(on_disk.contains("Managed by nit"), "{on_disk}");
    let about: Vec<String> = said(&out)
        .lines()
        .filter(|l| l.starts_with("nit:") && l.contains(AGENT))
        .map(String::from)
        .collect();
    assert_eq!(about.len(), 1, "one line says so: {}", said(&out));
    assert!(about[0].contains("same settings"), "{}", about[0]);
    let kept = kept_of(&sb.home, AGENT);
    assert!(
        kept.contains("Permanent by design"),
        "the comment too: {kept}"
    );
}

#[test]
fn one_different_setting_stops_and_the_last_line_names_it() {
    let sb = Sandbox::new();
    let by_hand = BY_HAND.replace("<integer>30</integer>", "<integer>60</integer>");
    assert_ne!(by_hand, BY_HAND);
    agent_then_its_template(&sb, &by_hand);

    let out = sb.nit_as("A", &["commit", "-m", "template it"]);

    assert!(!out.status.success(), "{}", said(&out));
    let last = last_line(&out);
    assert!(last.contains("ThrottleInterval 60 \u{2192} 30"), "{last}");
    assert!(!last.contains("RunAtLoad"), "only what differs: {last}");
    assert_eq!(fs::read_to_string(sb.home.join(AGENT)).unwrap(), by_hand);
    assert!(sb.nit_as("A", &["commit", "-m", "again"]).status.success());
}

#[test]
fn the_last_line_names_the_hand_edit_not_the_templates_own_change() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    let first = sb.commit_template_once("A", "a = 1\nc = 3\n", SRC, "first");
    assert!(first.status.success(), "{}", said(&first));
    sb.write(TARGET, "# by hand\na = 1\nc = 4\nd = 5\n");

    let out = sb.commit_template_once("A", "a = 2\nc = 3\n", SRC, "second");

    assert!(!out.status.success(), "{}", said(&out));
    let last = last_line(&out);
    assert!(last.contains("c 4 \u{2192} 3"), "{last}");
    assert!(last.contains("d 5 \u{2192} gone"), "{last}");
    assert!(!last.contains("a 1"), "{last}");
}

#[test]
fn a_hand_edit_of_comments_alone_does_not_stop_a_template_that_says_the_same() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    let first = sb.commit_template_once("A", "a = 1\n", SRC, "first");
    assert!(first.status.success(), "{}", said(&first));
    sb.write(TARGET, "# why it is one\na=1\n");

    let out = sb.commit_template_once("A", "# one\na = 1\n", SRC, "a comment");

    assert!(out.status.success(), "{}", said(&out));
    assert!(sb.kept().contains("why it is one"));
}

#[test]
fn in_a_file_without_settings_the_last_line_names_the_lines_that_would_go() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    sb.write(".zshenv", "export MINE=1\nexport BOTH=1\n");
    sb.write("dotfiles/templates/.zshenv.tmpl", "export BOTH=1\n");
    sb.ok_as("A", &["add", "dotfiles/templates/.zshenv.tmpl"]);

    let out = sb.nit_as("A", &["commit", "-m", "template it"]);

    assert!(!out.status.success(), "{}", said(&out));
    let last = last_line(&out);
    assert!(last.contains("export MINE=1"), "{last}");
    assert!(!last.contains("BOTH"), "{last}");
}

// ---------------------------------------------------------------------------
// Output nobody reads to the end (2026-12-12). `nit … | head` closes the pipe while nit
// is still working. Rust's `println!` panics on that, and git is ended by it, so a commit
// could be made and reported as refused, with its templates never deployed.
// ---------------------------------------------------------------------------

/// `nit` with its output going to a pipe whose reader has already gone.
fn nit_unread(sb: &Sandbox, session: &str, args: &[&str]) -> bool {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    sb.base(env!("CARGO_BIN_EXE_nit"))
        .env("NIT_SESSION_ANCHOR", session)
        .env("NIT_SESSION_STARTED", "t0")
        .args(args)
        .stdout(writer.try_clone().unwrap())
        .stderr(writer)
        .status()
        .unwrap()
        .success()
}

#[test]
fn a_commit_whose_output_is_cut_still_deploys_and_runs_its_triggers() {
    let sb = Sandbox::new();
    sb.base_commit(&[("seed.txt", "s\n")]);
    sb.write(
        "dotfiles/triggers.toml",
        &format!(
            "[[trigger]]\nname = \"mark\"\nscript = \"scripts/mark.sh\"\nwatch = [\"{SRC}\"]\n"
        ),
    );
    sb.write("dotfiles/scripts/mark.sh", "touch \"$HOME/trigger-ran\"\n");
    sb.write(SRC, "a = 1\n");
    assert!(nit_unread(&sb, "A", &["add", SRC]), "add");
    assert_eq!(
        sb.ok_as("A", &["diff", "--cached", "--name-only"]).trim(),
        SRC
    );

    assert!(nit_unread(&sb, "A", &["commit", "-m", "unread"]), "commit");

    assert_eq!(sb.subject(), "unread");
    assert!(sb.target().contains("a = 1"), "deployed: {:?}", sb.target());
    assert!(sb.home.join("trigger-ran").exists(), "its trigger ran");
    assert_eq!(sb.ok_as("A", &["diff", "--cached", "--name-only"]), "");
}

#[test]
fn a_diff_printed_to_nobody_does_not_count_as_seen() {
    let sb = Sandbox::new();
    deployed_then_hand_edited(&sb, "b = 9\n");
    sb.write(SRC, "a = 2\n");
    sb.ok_as("A", &["add", SRC]);

    assert!(!nit_unread(&sb, "A", &["commit", "-m", "second"]));
    assert!(nit_unread(&sb, "A", &["pick"]), "pick itself ends well");

    let shown = sb.nit_as("A", &["commit", "-m", "second"]);
    assert!(!shown.status.success(), "still unseen: {}", said(&shown));
    assert!(said(&shown).contains("b = 9"));
    assert!(sb.nit_as("A", &["commit", "-m", "second"]).status.success());
}

// ---------------------------------------------------------------------------
// `nit add --mine`: only this session's lines of a file other sessions also edit
// (2026-12-01, src/mine.rs).
//
// The transcript row and the line are real: a Python edit this session ran on a
// shared TODO file on 2026-11-30, as Claude Code recorded it, and the line it
// wrote. Only the home path was replaced.
// ---------------------------------------------------------------------------

const TODO: &str = "dotfiles/TODO.md";

fn real_line() -> String {
    fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/mine_line.txt"
    ))
    .unwrap()
}

/// The real transcript, with its home path pointing into the sandbox.
fn real_transcript(sb: &Sandbox) -> PathBuf {
    let raw = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/mine_transcript.jsonl"
    ))
    .unwrap();
    let path = sb.home.join("transcript.jsonl");
    fs::write(&path, raw.replace("{HOME}", &sb.home.to_string_lossy())).unwrap();
    path
}

fn nit_with_transcript(sb: &Sandbox, session: &str, transcript: &Path, args: &[&str]) -> Output {
    sb.base(env!("CARGO_BIN_EXE_nit"))
        .env("NIT_SESSION_ANCHOR", session)
        .env("NIT_SESSION_STARTED", "t0")
        .env("NIT_SESSION_TRANSCRIPT", transcript)
        .args(args)
        .output()
        .unwrap()
}

/// A shared file with this session's real line and another session's line, both uncommitted.
fn shared_file_with_two_sessions_lines(sb: &Sandbox) -> (String, String) {
    let head = "# TODO\n\n- [ ] an item that is in HEAD already\n";
    sb.base_commit(&[(TODO, head)]);
    let theirs = "- [ ] another session's unfinished item, not to be committed by this one\n";
    let mine = real_line();
    sb.write(TODO, &format!("{head}{theirs}{mine}"));
    (format!("{head}{mine}"), format!("{head}{theirs}{mine}"))
}

#[test]
fn add_mine_stages_only_the_lines_this_session_wrote() {
    let sb = Sandbox::new();
    let (head_plus_mine, on_disk) = shared_file_with_two_sessions_lines(&sb);
    let t = real_transcript(&sb);

    let add = nit_with_transcript(&sb, "A", &t, &["add", "--mine", TODO]);
    assert!(add.status.success(), "{}", said(&add));
    assert!(
        said(&add).contains("1 other changed line(s) left"),
        "{}",
        said(&add)
    );
    let commit = nit_with_transcript(&sb, "A", &t, &["commit", "-m", "A's line"]);

    assert!(commit.status.success(), "{}", said(&commit));
    assert_eq!(sb.show(&format!("HEAD:{TODO}")), head_plus_mine);
    assert_eq!(
        fs::read_to_string(sb.home.join(TODO)).unwrap(),
        on_disk,
        "the work tree keeps both sessions' lines"
    );
}

#[test]
fn lines_staged_with_mine_survive_another_sessions_commit_of_the_same_file() {
    let sb = Sandbox::new();
    let (_, on_disk) = shared_file_with_two_sessions_lines(&sb);
    let t = real_transcript(&sb);
    let add = nit_with_transcript(&sb, "A", &t, &["add", "--mine", TODO]);
    assert!(add.status.success(), "{}", said(&add));

    // The other session commits its own line of the same file first.
    sb.ok_as(
        "B",
        &["add", "--with", "another session's unfinished item", TODO],
    );
    sb.ok_as("B", &["commit", "-m", "B's line"]);
    assert!(
        !sb.show(&format!("HEAD:{TODO}"))
            .contains("canonical wrapper map")
    );

    let commit = nit_with_transcript(&sb, "A", &t, &["commit", "-m", "A's line"]);

    assert!(commit.status.success(), "no refusal: {}", said(&commit));
    assert!(
        said(&commit).contains("staged again on the new version"),
        "{}",
        said(&commit)
    );
    assert_eq!(
        sb.show(&format!("HEAD:{TODO}")),
        on_disk,
        "HEAD holds both lines"
    );
    assert_eq!(sb.subject(), "A's line");
}

#[test]
fn add_mine_says_so_when_the_session_wrote_none_of_the_changes() {
    let sb = Sandbox::new();
    sb.base_commit(&[(TODO, "# TODO\n")]);
    sb.write(
        TODO,
        "# TODO\n- [ ] a line some other session wrote, whole and long enough\n",
    );
    let t = real_transcript(&sb);

    let add = nit_with_transcript(&sb, "A", &t, &["add", "--mine", TODO]);

    assert!(!add.status.success(), "{}", said(&add));
    assert!(said(&add).contains("--with"), "{}", said(&add));
    let staged = nit_with_transcript(&sb, "A", &t, &["diff", "--cached", "--name-only"]);
    assert!(
        said(&staged).trim().is_empty(),
        "nothing is staged: {}",
        said(&staged)
    );
}

#[test]
fn add_mine_without_a_transcript_names_the_other_way() {
    let sb = Sandbox::new();
    sb.base_commit(&[(TODO, "# TODO\n")]);
    sb.write(TODO, "# TODO\n- [ ] a line\n");

    let add = sb.nit_as("A", &["add", "--mine", TODO]);

    assert!(!add.status.success(), "{}", said(&add));
    assert!(said(&add).contains("no transcript"), "{}", said(&add));
}

#[test]
fn adding_the_file_whole_after_mine_takes_everything() {
    let sb = Sandbox::new();
    let (_, on_disk) = shared_file_with_two_sessions_lines(&sb);
    let t = real_transcript(&sb);
    assert!(
        nit_with_transcript(&sb, "A", &t, &["add", "--mine", TODO])
            .status
            .success()
    );

    assert!(
        nit_with_transcript(&sb, "A", &t, &["add", TODO])
            .status
            .success()
    );
    let commit = nit_with_transcript(&sb, "A", &t, &["commit", "-m", "the whole file"]);

    assert!(commit.status.success(), "{}", said(&commit));
    assert_eq!(sb.show(&format!("HEAD:{TODO}")), on_disk);
}

// ---------------------------------------------------------------------------
// `nit add --mine` on a file a session edited only through Python scripts run in
// Bash (2026-12-05). The texts and the three transcript rows are real: a brf-auto
// session added a block to ~/.claude/hooks/turn_judge.py and later reworded one
// of its lines with sed; `--mine` took 25 of the 30 changed lines and left a
// closing `)`, a line `"trigger."`, two blank lines and the reworded comment, so
// the staged copy did not parse. The files are cut to the changed stretches with
// six lines around each; the home path and a name were replaced, and the third
// command is cut to its sed part (the rest edited another file).
// ---------------------------------------------------------------------------

const PY: &str = ".claude/hooks/turn_judge.py";

fn fixture(name: &str) -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap()
}

fn transcript_from(sb: &Sandbox, name: &str) -> PathBuf {
    let path = sb.home.join("transcript.jsonl");
    fs::write(
        &path,
        fixture(name).replace("{HOME}", &sb.home.to_string_lossy()),
    )
    .unwrap();
    path
}

#[test]
fn add_mine_takes_every_line_a_python_script_wrote() {
    let sb = Sandbox::new();
    sb.base_commit(&[(PY, &fixture("mine_py_head.txt"))]);
    let work = fixture("mine_py_work.txt");
    sb.write(PY, &work);
    let t = transcript_from(&sb, "mine_py_transcript.jsonl");

    let add = nit_with_transcript(&sb, "A", &t, &["add", "--mine", PY]);

    assert!(add.status.success(), "{}", said(&add));
    assert!(
        said(&add).contains("every change in it is this session's"),
        "{}",
        said(&add)
    );
    let commit = nit_with_transcript(&sb, "A", &t, &["commit", "-m", "the block"]);
    assert!(commit.status.success(), "{}", said(&commit));
    assert_eq!(sb.show(&format!("HEAD:{PY}")), work);
}

/// One Bash call in the shape Claude Code records, writing `body` into ~/proj/gen.py.
fn script_transcript(sb: &Sandbox, body: &str) -> PathBuf {
    let command = format!("cd ~/proj && python3 - <<'EOF'\nopen('gen.py','w').write({body})\nEOF");
    let row = serde_json::json!({"type": "assistant", "message": {"content": [
        {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": command}}]}});
    let path = sb.home.join("transcript.jsonl");
    fs::write(&path, format!("{row}\n")).unwrap();
    path
}

#[test]
fn add_mine_takes_a_line_between_its_own_when_the_file_would_not_parse() {
    let sb = Sandbox::new();
    let rel = "proj/gen.py";
    sb.base_commit(&[(rel, "x = 1\n")]);
    // `    return dict(` was produced by code (`opener()`), so no tool call holds it.
    let work = "x = 1\ndef build_the_table():\n    return dict(\n        beta_from_the_command=2,\n    )\n";
    sb.write(rel, work);
    let t = script_transcript(
        &sb,
        "'x = 1\\ndef build_the_table():\\n' + opener() + '        beta_from_the_command=2,\\n    )\\n'",
    );

    let add = nit_with_transcript(&sb, "A", &t, &["add", "--mine", rel]);

    assert!(add.status.success(), "{}", said(&add));
    assert!(
        said(&add).contains("standing between them were taken"),
        "{}",
        said(&add)
    );
    let commit = nit_with_transcript(&sb, "A", &t, &["commit", "-m", "gen"]);
    assert!(commit.status.success(), "{}", said(&commit));
    assert_eq!(sb.show(&format!("HEAD:{rel}")), work);
}

#[test]
fn add_mine_refuses_a_staged_version_that_would_not_parse() {
    let sb = Sandbox::new();
    let rel = "proj/gen.py";
    sb.base_commit(&[(rel, "x = 1\n")]);
    // The closing line was produced by code and stands after every line the transcript holds.
    let work = "x = 1\nTHE_TABLE_THIS_SESSION_BUILT = {\n    \"alpha_from_the_command\": 1,\n    \"beta_written_by_code_alone\": 2}\n";
    sb.write(rel, work);
    let t = script_transcript(
        &sb,
        "'x = 1\\nTHE_TABLE_THIS_SESSION_BUILT = {\\n    \"alpha_from_the_command\": 1,\\n' + rest()",
    );

    let add = nit_with_transcript(&sb, "A", &t, &["add", "--mine", rel]);

    assert!(!add.status.success(), "{}", said(&add));
    assert!(
        said(&add).contains("would not parse as staged"),
        "{}",
        said(&add)
    );
    assert!(
        said(&add).contains("beta_written_by_code_alone"),
        "{}",
        said(&add)
    );
}

// An edit that adds a second branch with nearly the same body as the first (2026-12-17). The shape is
// that edit's, with the names replaced. Four of the new branch's lines stand in the edit's old text
// already, so `--mine` left them, and what it staged still parsed: `entered_at=held.entered_at,` alone
// is a valid assignment. The commit would have gone through without the branch's effect.

const TWIN: &str = "proj/twin.py";

const ONE_BRANCH: &str = r#"def update(self, reason):
    if reason:
        if self.mode != "holding":
            self.state = State(
                mode="holding",
                entered_at=now(),
                reason=reason
            )
        return
"#;

const TWO_BRANCHES: &str = r#"def update(self, reason):
    if reason:
        held = self.state
        if self.mode != "holding":
            self.state = State(
                mode="holding",
                entered_at=now(),
                reason=reason
            )
        elif held.reason != reason:
            # Still holding, for another reason than before
            self.state = State(
                mode="holding",
                entered_at=held.entered_at,
                reason=reason
            )
        return
"#;

/// One Edit call in the shape Claude Code records.
fn edit_transcript(sb: &Sandbox, rel: &str, old: &str, new: &str) -> PathBuf {
    let row = serde_json::json!({"type": "assistant", "message": {"content": [
        {"type": "tool_use", "id": "t1", "name": "Edit",
         "input": {"file_path": sb.home.join(rel), "old_string": old, "new_string": new}}]}});
    let path = sb.home.join("transcript.jsonl");
    fs::write(&path, format!("{row}\n")).unwrap();
    path
}

#[test]
fn add_mine_takes_the_lines_an_edit_wrote_a_second_time() {
    let sb = Sandbox::new();
    sb.base_commit(&[(TWIN, ONE_BRANCH)]);
    sb.write(TWIN, TWO_BRANCHES);
    let t = edit_transcript(&sb, TWIN, ONE_BRANCH, TWO_BRANCHES);

    let add = nit_with_transcript(&sb, "A", &t, &["add", "--mine", TWIN]);
    assert!(add.status.success(), "{}", said(&add));
    let commit = nit_with_transcript(&sb, "A", &t, &["commit", "-m", "the second branch"]);
    assert!(commit.status.success(), "{}", said(&commit));

    assert_eq!(sb.show(&format!("HEAD:{TWIN}")), TWO_BRANCHES);
}

#[test]
fn add_mine_takes_out_all_of_a_branch_that_has_a_twin() {
    let sb = Sandbox::new();
    sb.base_commit(&[(TWIN, TWO_BRANCHES)]);
    sb.write(TWIN, ONE_BRANCH);
    let t = edit_transcript(&sb, TWIN, TWO_BRANCHES, ONE_BRANCH);

    let add = nit_with_transcript(&sb, "A", &t, &["add", "--mine", TWIN]);
    assert!(add.status.success(), "{}", said(&add));
    let commit = nit_with_transcript(&sb, "A", &t, &["commit", "-m", "one branch again"]);
    assert!(commit.status.success(), "{}", said(&commit));

    assert_eq!(sb.show(&format!("HEAD:{TWIN}")), ONE_BRANCH);
}

#[test]
fn add_mine_leaves_another_sessions_lines_that_read_like_ones_it_wrote_twice() {
    // The other session's block repeats three of this session's repeated lines, at the same
    // indentation, in another part of the file. No line beside them is this session's.
    let between = "\n\ndef unrelated_function_between_the_two_edits():\n    return None\n\n\n";
    let reset_before =
        "def reset(self, reason):\n    if self.stale:\n        if reason:\n            pass\n";
    let reset_theirs = "def reset(self, reason):\n    if self.stale:\n        if reason:\n            self.state = State(\n                mode=\"holding\",\n                entered_at=then(),\n                reason=reason\n            )\n";
    let sb = Sandbox::new();
    sb.base_commit(&[(TWIN, &format!("{ONE_BRANCH}{between}{reset_before}"))]);
    let on_disk = format!("{TWO_BRANCHES}{between}{reset_theirs}");
    sb.write(TWIN, &on_disk);
    let t = edit_transcript(&sb, TWIN, ONE_BRANCH, TWO_BRANCHES);

    let add = nit_with_transcript(&sb, "A", &t, &["add", "--mine", TWIN]);
    assert!(add.status.success(), "{}", said(&add));
    let commit = nit_with_transcript(&sb, "A", &t, &["commit", "-m", "only mine"]);
    assert!(commit.status.success(), "{}", said(&commit));

    assert_eq!(
        sb.show(&format!("HEAD:{TWIN}")),
        format!("{TWO_BRANCHES}{between}{reset_before}")
    );
    assert_eq!(fs::read_to_string(sb.home.join(TWIN)).unwrap(), on_disk);
}
