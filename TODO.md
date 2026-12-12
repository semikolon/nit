# nit — TODO

What comes next for nit. Finished work and how it got here are in git: the commit-safety work
that followed two sessions committing each other's files, the fix for template reviews that outlived
their deploy and the fix for staging part of a file, with their full reasoning, are in
`git show e32321f:TODO.md`. Designs: `docs/session_private_index_design_2026-10-18.md`
(staging and commit), `docs/forward_only_drift_steward_design_2026-07-11.md` (the drift steward).

---

## The header in a rendered file

- [ ] **The header nit writes into a target names `templates/<file name>`**, without its folders or `.tmpl`.
  Fixing it changes every rendered file, so the next deploy rewrites all of them and reloads every
  LaunchAgent whose trigger watches one: do it when that is wanted anyway.

- [ ] **A `.plist.disabled` gets a `#` header**, which is not a comment in a plist, so `plutil` refuses the file
  (*Unexpected character #*; four on the Mac). An agent enabled by renaming its file would not load. Wanted:
  `warning_comment` looks at the name without `.disabled`; only those files change.

## Removing a folder takes three tries

Met while moving the folder of the life simulation's record. `nit add -A -- <dir>` is refused (`unexpected argument '-A'`), so staging
a folder's deletions has no flag; and `nit commit -m … -- <dir>` refuses a directory whose deletions this session
staged with `nit rm -r` (*"1 named path(s) are not staged by this session"*), so every file had to be named.
Wanted: `nit commit -- <dir>` takes the session's staged entries under that directory, deletions included.

## Staging and commit

- [ ] **Darwin takes `a847882`** (Fredrik's yes 2026-12-12). The Mac runs it since that night; Shannon's copy is staged
  on Darwin. Its SHA is written in dotfiles' `.nit-version` on the Mac but not committed: a session's permission
  check refused the commit. Once it is committed and pushed, Darwin rebuilds at its next nightly; then check
  `nit --version` there and delete this item.
- [ ] **nit crashes when its output is cut by `head`.** Printing to a closed pipe panics (*failed printing to stdout:
  Broken pipe*; seen 2026-12-12 with `nit pick … | head -5` and `nit list | rg …`). Sessions cut output all the time, and
  `nit commit 2>&1 | head` would stop wherever it stood, possibly between the git commit and the deploy or before
  the triggers (not tested). Wanted: a failed print is ignored and the work goes on, with a test that closes the pipe
  during a commit that deploys.
- [ ] **A commit runs triggers on another session's uncommitted edit.** `nit commit` hashes every trigger's watched
  files as they are on disk, so an edit nobody committed runs its trigger at the next session's template commit.
  Met 2026-12-12: an uncommitted `.nit-version` rebuilt nit on the Mac when an unrelated session committed.
  `nit update` already lets such triggers wait (`skip_for_triggers`). Wanted: the commit does the same for watched
  files that differ from HEAD after it.
- [ ] **Shannon takes the nit pinned in dotfiles' `.nit-version`.** Shannon is not on the network; its copy is
  not staged: Darwin's nightly rebuild installs a new pin without the cross-stage
  (`~/.local/share/nit/prebuilt/` held up to `1b8ce4f` on 6 December). Before Shannon is plugged in, run
  `~/dotfiles/scripts/stage-nit-prebuilt.sh <the pinned SHA>` on Darwin (a cross build: Darwin's
  memory check first); then Shannon's `rebuild-nit` fetches it: check with `ssh shannon nit --version`.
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
  machine and overwrites files, so it wants its own tests before the calls are swapped for
  `git::run_git_with`.
- [ ] **A staged path that no live session owns is not told apart from one a session is working on.**
  The record of what a session staged dies with the session. Such a path aborts every nightly
  `nit update` as drift, and `nit status` shows it as staged like any other. Wanted: `nit status` and
  the abort message name the staged paths that are in no live session's record, since those wait for nobody.

- [ ] **`nit add --with "<text>"` stages only the added lines that hold the text, and no removed line.** A
  session that names one phrase of a paragraph it wrote commits that one line; the rest of the paragraph
  stays uncommitted with nothing said (found 5 December 2026 in a Fyr session: three dotfiles notes had only
  their first line committed for two days). And an edit that replaces a line commits the new line while the
  old one stays in the committed copy. To build: `--with` takes the whole hunk a matching line stands in,
  removed lines included, or says how many lines of that hunk it left behind. **State it left:**
  `.claude/skills/zoom-out/SKILL.md` is committed with two old lines beside their replacements (the lines
  starting *live (\*"+3 more* and *Yours to decide: each with*); the copy on disk is right, and the rest of
  that file's uncommitted hunk holds another session's lines (the buckets *Built, not running* and
  *Running, not yet seen working*).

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
