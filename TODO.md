# nit — TODO

What comes next for nit. Finished work and how it got here are in git: the commit-safety work
that followed two sessions committing each other's files, the fix for template reviews that outlived
their deploy and the fix for staging part of a file, with their full reasoning, are in
`git show e32321f:TODO.md`. Designs: `docs/session_private_index_design_2026-10-18.md`
(staging and commit), `docs/forward_only_drift_steward_design_2026-07-11.md` (the drift steward).

---

## The header in a rendered file

- [ ] **The header nit writes into a target names `templates/<file name>`**, without its folders or `.tmpl`.
  Fixing it changes every rendered file, so the next deploy rewrites all of them and sets off the triggers that
  watch them (the LaunchAgent reload watches every deployed plist): do it when that is wanted anyway.

- [ ] **A `.plist.disabled` gets a `#` header**, which is not a comment in a plist, so `plutil` refuses the file
  (*Unexpected character #*; four on the Mac). An agent enabled by renaming its file would not load. Wanted:
  `warning_comment` looks at the name without `.disabled`; only those files change.

## Removing a folder takes three tries

Met while moving the folder of the life simulation's record. `nit add -A -- <dir>` is refused (`unexpected argument '-A'`), so staging
a folder's deletions has no flag; and `nit commit -m … -- <dir>` refuses a directory whose deletions this session
staged with `nit rm -r` (*"1 named path(s) are not staged by this session"*), so every file had to be named.
Wanted: `nit commit -- <dir>` takes the session's staged entries under that directory, deletions included.

## Staging and commit

- [ ] **Shannon takes the nit pinned in dotfiles' `.nit-version` (`4041299`).** The Mac runs it (checked 2026-12-17);
  Darwin installs it at its 03:00 run, which also builds Shannon's copy with `cross`, the first pin to show whether it
  does: `ssh darwin ls ~/.local/share/nit/prebuilt`. By hand: `~/dotfiles/scripts/stage-nit-prebuilt.sh <the pinned SHA>`.
  Shannon's `rebuild-nit` fetches it once it is on the network (waits for Fredrik to plug it in): check with
  `ssh shannon nit --version`.
- [ ] **A commit runs triggers on another session's uncommitted edit.** `nit commit` hashes every trigger's watched
  files as they are on disk, so an edit nobody committed goes live at anyone's next template commit. An edited,
  uncommitted `.nit-version` rebuilt nit on the Mac that way, after the session that edited it had been refused the
  commit; `rebuild-nit.sh` says that commit is the opt-in, and today it is not. Until this is fixed, a watched file
  left edited counts as released. `nit update` lets such triggers wait (`skip_for_triggers`). The session's view, not
  ruled on, and the next thing to build here: for a watched file git tracks, go by what HEAD holds, so an uncommitted
  edit neither starts a trigger nor holds one back; for one it does not track (the deployed plists
  `30-reload-launchagents` watches), by the disk as now.
- [ ] **`nit add --mine` takes another session's line that this session's command only quotes** (a search for
  it, or an edit script anchored on it; design doc § Staging only this session's lines, *Where the rule is
  wrong*). Wanted: a rule that tells a command that writes a line from one that only names it. Until then the
  cost is that line committed early.
- [ ] **A refusal should now always name a real edit.** `nit commit` refuses a path another commit
  changed only when the file was edited after staging, or the staged version is missing lines that
  commit added (design doc § Staging again). A refusal on a path whose staged version equals the file
  on disk, with nothing missing, would mean the base is recorded wrong.
- [ ] **`bootstrap.rs` still drops git's exit status** in three places (the pull, the clone step and
  `checkout --force`), written `exec_git_with(..)?` as the commit once was. Bootstrap runs once per
  machine and overwrites files; one end-to-end test covers what it keeps (`tests/update_flow.rs`). A failing
  pull and a failing checkout want theirs before the calls are swapped for `git::run_git_with`.
- [ ] **A staged path that no live session owns is not told apart from one a session is working on.**
  The record of what a session staged dies with the session. Such a path aborts every nightly
  `nit update` as drift, and `nit status` shows it as staged like any other. Wanted: `nit status` and
  the abort message name the staged paths that are in no live session's record, since those wait for nobody.

- [ ] **`nit add --with "<text>"` stages only the added lines that hold the text, and no removed line.** A
  session that names one phrase of a paragraph it wrote commits that one line; the rest of the paragraph
  stays uncommitted with nothing said (three dotfiles notes had only
  their first line committed for two days). And an edit that replaces a line commits the new line while the
  old one stays in the committed copy. To build: `--with` takes the whole hunk a matching line stands in,
  removed lines included (a replaced line as its pair, the `-` with its `+`; a list in dotfiles held each case twice
  until the file was committed whole), or says how many lines of that hunk it left behind.
  `~/.local/bin/stage-lines` (dotfiles, for any other repository) already pairs replaced lines this way: port its
  `changes()`. **State it left:**
  `.claude/skills/zoom-out/SKILL.md` is committed with two old lines beside their replacements (the lines
  starting *live (\*"+3 more* and *Yours to decide: each with*); the copy on disk is right, and the rest of
  that file's uncommitted hunk holds another session's lines (the buckets *Built, not running* and
  *Running, not yet seen working*).
- [ ] **`nit add --mine` misses lines a session wrote through a script.** An edit made by a Python heredoc in Bash
  (`python3 - <<'EOF' … s.replace(a, b)`) holds the new lines only inside the script's text, so `--mine` takes them for
  another session's and leaves them unstaged; twice on 2026-12-17 a commit went out without one of its own lines
  (`audio_player.py`'s `pcm,` return, three `_perf_counter()` calls), found only by `nit diff` afterwards. Next: count a
  changed line as this session's when its stripped text occurs in a Bash command this session ran. Until then a
  session that edits by script stages with `--with`, and runs `nit diff -- <its files>` after the commit.

## Drift steward

What is built: `pull_gate` (the nightly pulls around edits it does not touch), `drift_queue`
(`nit drift-triage`, the evidence per edited file, refreshed after every update), `nit commit -- <paths>`,
`nit discard`; in dotfiles the `drift-steward-nudge` hook, the `drift-steward` skill, and the decisions
log committed by its writer with a union merge. Rulings: design doc § 10.4.

- [ ] **Add a SILENCE condition** (doc §11.4, §12.4): health from the AGE of the last success,
  not the last record; ideally a fleet check on Darwin that also sees a machine gone quiet.
  Shannon once showed `ok` for ten weeks after its last sync.
- [ ] **Is a Codex thread still open?** The queue reads Codex transcripts but prints such writers as
  `codex`, neither running nor ended, because no record of open threads was found. Looked at and ruled
  out: `~/.codex/process_manager/chat_processes.json` lists shell processes Codex started (its entries
  were months old), not open threads. Unread so far: `~/.codex/logs_2.sqlite` and `queue_1.sqlite`.
- [ ] **hemma overlay adapter** (doc §12): one classifier, two adapters, one escalation path.
- [ ] **Deploy targets tracked as sources** (doc §10.3): a mechanical signal (a trigger declares
  its outputs) would let the queue flag them; today the steward recognises them by judgement.

## Fleet builds

- [ ] **No fleet machine should compile nit.** Darwin cross-builds Shannon's copy (`rebuild-nit.sh`,
  `scripts/stage-nit-prebuilt.sh` in dotfiles) as an interim. The end state is the GitHub Actions
  release path `design.md` already intends: `release.yml` cross-builds aarch64, x86_64 and arm64-darwin,
  and a `.nit-version` bump points at a downloadable artifact.
