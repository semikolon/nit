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

- [ ] **Finish `nit add --mine`** (built 2026-12-01 in `src/mine.rs`, `src/session.rs`, `src/main.rs`; unit tests
  pass; design doc § Staging only this session's lines). Left: end-to-end tests in `tests/commit_flow.rs` with a
  transcript fixture copied from a real session (`NIT_SESSION_TRANSCRIPT` names it; rewrite its home path into the
  sandbox); one run on the real repo; gates; README line; commit and push. Then the rollout (pin in dotfiles,
  `nit run rebuild-nit` on the Mac) needs Fredrik's OK.
- [ ] **nit keeps its identity across rebuilds** (his yes 2026-12-01): `rebuild-nit.sh` in dotfiles signs the
  installed nit with `sign-local <binary> nit` on a Mac, and `~/.claude/hooks/dialog-guard` stops treating a
  rebuilt program as new when it is signed with a certificate and that identity was first seen over 24 hours
  ago (a small state file of identities). Sign the installed nit once, through `when-idle`.
- [ ] **The output-style rule he approved 2026-12-01** goes on `~/dotfiles/TODO.md` § Waiting for the output
  style's next write, with its evidence entry: *"A turn started by a background job's notification replies `...`
  when nothing needs him. Commits, pushes and retries of my own work are never narrated; a failure that needs him
  gets one line."* His words: *"This is a lot of text about your progress on committing files, which is not worth
  my time"*; *"It's detracting from the meaningful decisions I have to make, which are about actual behavior,
  user experience, concepts and whatnot."*

- [ ] **Shannon takes the fix for the re-add refusal at its first sync.** The Mac and Darwin run `993659d`
  (pin moved in dotfiles `b152cc5b`). Shannon was not on the network when it was rolled out; its copy is
  staged on Darwin (`~/.local/share/nit/prebuilt/nit-993659d…-aarch64-unknown-linux-gnu`), so its
  `rebuild-nit` trigger fetches it once Shannon reaches Darwin. Check with `ssh shannon nit --version`.
  On the machine where the pin is committed, the commit alone does not rebuild nit (a commit of plain
  files runs no triggers): run `nit run rebuild-nit` there.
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
