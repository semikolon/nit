# nit — TODO

What comes next for nit. Finished work and how it got here are in git: the commit-safety work
that followed two sessions committing each other's files, the fix for template reviews that outlived
their deploy and the fix for staging part of a file, with their full reasoning, are in
`git show e32321f:TODO.md`. Designs: `docs/session_private_index_design_2026-10-18.md`
(staging and commit), `docs/forward_only_drift_steward_design_2026-07-11.md` (the drift steward).

---

## Removing a folder takes three tries

Met while moving the folder of the life simulation's record. `nit add -A -- <dir>` is refused (`unexpected argument '-A'`), so staging
a folder's deletions has no flag; and `nit commit -m … -- <dir>` refuses a directory whose deletions this session
staged with `nit rm -r` (*"1 named path(s) are not staged by this session"*), so every file had to be named.
Wanted: `nit commit -- <dir>` takes the session's staged entries under that directory, deletions included.

## Staging and commit

- [ ] **Darwin and Shannon take nit `1b8ce4f` (`nit add --mine`, the fix for the re-add refusal, and a file
  whose mode alone changed no longer called `stale`).** The Mac runs it, signed. Darwin takes it at its nightly
  sync: check with `ssh darwin nit --version`. Shannon is not on the network; its copy is staged on Darwin
  (`~/.local/share/nit/prebuilt/nit-1b8ce4f…-aarch64-unknown-linux-gnu`), so its `rebuild-nit` trigger fetches it
  once Shannon reaches Darwin: check with `ssh shannon nit --version`. On the machine where the pin is
  committed, the commit alone does not rebuild nit (a commit of plain files runs no triggers): run
  `nit run rebuild-nit` there.
- [ ] **`nit add --mine` takes another session's line that this session's command only quotes** (a search for
  it, or an edit script anchored on it; design doc § Staging only this session's lines, *Where the rule is
  wrong*). Wanted: a rule that tells a command that writes a line from one that only names it. Until then the
  cost is that line committed early.
- [ ] **`nit add --mine` can leave out this session's own lines and stage a file that does not parse** (seen
  2026-12-05 in a brf-auto session, `~/.claude/hooks/turn_judge.py`). Every change in the file was that session's,
  made by Python scripts run through Bash, yet `--mine` staged 25 lines and left 5 out: two blank lines, a line
  `"trigger."`, a closing `)`, and a comment line a later `sed` rewrote. The staged copy had an unclosed tuple, so
  the commit would have shipped a `turn_judge.py` that Python cannot import (the TTS daemon loads it). Likely
  cause: lines are attributed by finding their text in the session's tool calls, and short or generic lines
  (`)`, blank) or lines changed by `sed` are not found. Wanted: when every change in a file is unattributed or
  this session's, stage it whole; and for files with a known parser (.py, .json, .toml, .yaml) refuse to stage a
  version that does not parse, naming the lines left out.
- [ ] **A refusal should now always name a real edit.** `nit commit` refuses a path another commit
  changed only when the file was edited after staging, or the staged version is missing lines that
  commit added (design doc § Staging again). A refusal on a path whose staged version equals the file
  on disk, with nothing missing, would mean the base is recorded wrong.
- [ ] **`bootstrap.rs` still drops git's exit status** in three places (the pull, the clone step and
  `checkout --force`), written `exec_git_with(..)?` as the commit once was. Bootstrap runs once per
  machine and overwrites files, so it wants its own tests before the calls are swapped for
  `git::run_git_with`.
- [ ] **A staged path that no live session owns is not told apart from one a session is working on.**
  The record of what a session staged dies with the session. Such a path aborts every nightly
  `nit update` as drift, and `nit status` shows it as staged like any other. Wanted: `nit status` and
  the abort message name the staged paths that are in no live session's record, since those wait for nobody.

## Drift steward

What is built: `pull_gate` (the nightly pulls around edits it does not touch), `drift_queue`
(`nit drift-triage`, the evidence per edited file, refreshed after every update), `nit commit -- <paths>`,
`nit discard`; in dotfiles the `drift-steward-nudge` hook, the `drift-steward` skill, and the decisions
log committed by its writer with a union merge. Rulings: design doc § 10.4.

- [ ] **Add a SILENCE condition** (doc §11.4, §12.4): health from the AGE of the last success,
  not the last record; ideally a fleet check on Darwin that also sees a machine gone quiet.
  Shannon's last successful sync was 2026-06-27 with status `ok` when this was written.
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

- [ ] **`nit add --with <text>` on a changed line stages the new line but not the removal of the old one** (found 3 December 2026 in the dotfiles judge session): renaming two tuple labels in `~/.claude/hooks/jev_eval/judge_live_moments.py` and staging with `--with "<new label>"` committed both the old and the new lines, so the list held each case twice until the file was committed whole. A replaced line should stage as its pair: the `-` it replaces with the `+` the text names.
