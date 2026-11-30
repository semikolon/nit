# nit — TODO

> nit's forward-work has historically been tracked in `docs/MIGRATION_CHECKLIST.md`
> (v2 drift-promotion to source, fleet rollout mechanism, etc.). This file is the
> project TODO. The entry below was logged here per explicit user request
> (2026-05-17) as a **self-contained, incident-driven task cluster** for a
> dedicated future CC session — it deliberately carries full incident context
> because the redesign tasks cannot be designed correctly without it.

---

## Removing a folder takes three tries (found 2026-11-23, moving the life-simulation record)

`nit add -A -- <dir>` is refused (`unexpected argument '-A'`), so staging a folder's deletions has no flag; and
`nit commit -m … -- <dir>` refuses a directory whose deletions this session staged with `nit rm -r` (*"1 named path(s)
are not staged by this session"*), so every file had to be named. Wanted: `nit commit -- <dir>` takes the session's
staged entries under that directory, deletions included.

## `nit add` again does not clear "committed by someone else" (open; seen 5, 12, 15, 25 and 30 November 2026)

- [ ] **The refusal tells the session to `nit add` the path again, and that cannot work.** `note_changes` (`src/session.rs`) records the base a path was staged on once (`meta.staged.entry(p).or_insert_with(...)`, also the `extra` insert in `rebuild`), and the test `restaging_keeps_the_first_base` holds it there. So re-adding, `nit reset`, `git restore --staged` or `nit commit -- <path>` leaves the old base, and the commit is refused for as long as the session's record keeps the path. Fix: when `nit add` stages a path whose recorded base differs from HEAD's blob, move the base to HEAD's blob (the session has just staged on top of the new version); test that a re-add after another session's commit goes through, and that a commit without the re-add is still refused.
  - **Until fixed, the way through:** one `nit add` and `nit commit` under a fresh session identity (`NIT_SESSION_ANCHOR=<any new name> NIT_SESSION_STARTED=<now>`), whose record starts from the present HEAD. The stale entry stays in the first session's record until that session next commits the path.
  - **Not by raw `git commit`** with `GIT_INDEX_FILE=$(nit session-index)`: it leaves the **shared** index holding the pre-commit version, a staged revert of the commit just made (cleared with `git reset -q HEAD -- <path>` on the shared index), and the session's next commit of the path is refused again, naming that raw commit as someone else's.
  - **Reproduced 2026-11-30, five failing tests in `tests/commit_flow.rs` (uncommitted), design put to Fredrik, not ruled.** Read against the founding spec (`~/dotfiles/.claude/specs/nit/requirements.md` AC-1.4: two agents on one plain file get git's standard merge handling, *no novel tooling*; `design.md`: *"Gates that block and instruct get bypassed"*), the refusal is itself the departure: it blocks and instructs a step nit can check is empty, and it was bypassed three ways in November (the record edited by hand, a fresh session identity, a raw commit). Proposed: (1) a commit goes through without a re-add when the staged version has the same bytes as the file on disk now (a re-add would stage the same bytes; one shared work tree means the disk file already holds the other session's edit); (2) otherwise it is refused as today, and `nit add`, `nit reset` or `nit restore` on the path then puts it on top of HEAD as it is now; (3) in both cases nit prints the path and the commit when a three-way comparison shows the staged version lacks lines the other commit added (his pick 2026-11-30: *"With the notice"*). Rejected: committing git's three-way merge of the staged version and HEAD. It collides with README's *No auto-merge, ever*, and measured with `git merge-file` it reports a conflict on the commonest case (two sessions appending at the same place, also when one version contains the other). Rejected too: judging by a two-way diff (*HEAD only adds to what is staged*), which restores a line the other commit deleted.
  - **The related half's cause, reproduced 2026-11-30:** `session-index` already re-seeds from HEAD. A `nit commit` that waits for the commit lock while HEAD moves and is then refused has rebuilt the session's index on the new HEAD without saving the record, which still names the old one; the next command reads every path committed in between as staged by this session. Fix: the record is written together with the index, and an index entry equal to HEAD is never taken up as staging.
  - **A related half, as first described:** `GIT_INDEX_FILE=$(nit session-index) git apply --cached` onto a session index seeded from an older HEAD makes the next nit command record every path whose entry differs from HEAD as this session's, paths other sessions committed since included (a commit would revert them; the refusal above stops it). Fix: re-seed the session index from HEAD, keeping only the session's own staged paths, before `session-index` hands it out. Without the fix the way out is emptying `staged` in the session's json, which Claude Code's auto mode (its permission classifier) rightly refuses.

## Commit gaps: closed by a private staging area per session (2026-10-18)

The three gaps met while templating spela's config (a template target's removal recorded as its
render; a `nit rm --cached` removal that was nobody's; an amend that rewrote another session's
commit), and the 2026-09-30 partial-staging case below, are closed structurally rather than one
by one: each session stages into its own index. `docs/session_private_index_design_2026-10-18.md`.

- [ ] **Watch the first days on the fleet**: a session that hits "were committed by someone else
  since this session staged them" should be rare and always real (another commit put different
  content in that path). A refusal on a path nobody else touched would mean the compare-and-swap
  base is recorded wrong. The one known false-refusal case, HEAD already holding exactly what
  was staged, is handled since `e05da1cc`.

## A session's template review outlives the commit that deployed it (found 2026-10-18)

- [x] **Fixed 2026-10-18 by the proposal below** (review only when something can be lost; acks under the session identity; a missing `[templates]` table no longer disables templates). **The ack written for a template commit is never refreshed after the deploy.** Seen with
  a LaunchAgent template: the first `nit commit` wrote an ack (target and
  render before the change), the second deployed the new render, and the same session's next
  commit of that template, after one more source edit, was refused with *"both source and target
  changed since review"* although `nit pick --diff` showed no drift. The ack still held the
  pre-deploy target hash. `nit add <target>` refreshes it (`write_ack_for_mapping`), `nit add
  <source>` does not, so the refusal depends on which path was staged. Fix: after a commit
  deploys a template, write the ack for the deployed state (target = what was just written),
  or drop the session's ack for it; plus a test that commits the same template twice in one
  session, staged by its source path. (`src/main.rs` around the ack gate and step 6.)
  **The fix (2026-10-18, built on his word "Build it"): ask for a review only when something
  can be lost.** The ack exists so a session never overwrites edits to a deployed file it has
  not seen (design.md § ack). Refreshing the ack after deploy is not enough: the next source
  edit then hits "source changed since review", by design. So: when the target equals what nit
  last wrote there (`is_real_drift` false, the test step 6 already uses), commit proceeds with no
  ack at all; only when the target holds edits nobody committed does the gate require this
  session's ack, matched on the target hash alone. The session's own source edits stop being a
  reason to block, the first commit of an undrifted template stops failing once as ceremony, and
  the Apr-21 rule (no ack reuse across sessions) is unchanged. Tests: commit one template three
  times in a session, staged by source and by target path; a drifted target still blocks until
  acked; a target edited after the ack blocks again.

- [ ] **Confirm the fleet runs `066fea0`** after the 2026-10-19 nightly syncs: `hemma status`, or
  `ssh darwin nit --version` and `ssh shannon nit --version`. Shannon fetches the aarch64 copy
  Darwin builds in the same nightly; if its sync ran first it stays on the old nit and retries
  the next night (the rebuild trigger exits non-zero until the pin is applied).

## Left open by the commit fix of 2026-10-13

`nit commit` now fails when git does, reads staged names with `-z`, concludes a merge, has
`--amend`, and refuses a session that staged nothing (`tests/commit_flow.rs` runs the built binary
against a throwaway `$HOME`). It is on the Mac, Darwin and Shannon since the same evening (pin `bca2bd6`).
Two things it did not close:

- **`bootstrap.rs` still drops git's exit status** in three places (the pull, the clone step and
  `checkout --force`), written `exec_git_with(..)?` like the commit was. Bootstrap runs once per
  machine and overwrites files, so it wants its own tests before the calls are swapped for
  `git::run_git_with`.
- **A staged path that no live session owns is not told apart from one a session is working on.**
  The record of what a session staged dies with the session, and until 2026-10-13 it was also
  erased by a commit git had refused. Such a path aborts every nightly `nit update` as drift, and
  `nit status` shows it as staged like any other. Wanted: `nit status` and the abort message name
  the staged paths that are in no live session's record, since those wait for nobody.

## `nit commit` commits a staged path whole, so a hunk-level stage cannot survive it (2026-09-30) — CLOSED 2026-10-18

Closed by the private staging area: the commit takes the staged blob, never the work tree, and
partial staging goes through `GIT_INDEX_FILE=$(nit session-index) git apply --cached`. History:

Two CC sessions edited `~/.claude/glossary/deliberus.md` at once. One staged only its own two rows
(`git apply --cached`, since nit has no partial-stage or unstage wrapper) and ran `nit commit`, which
reported `1 file changed, 5 insertions(+), 2 deletions(-)`: the whole working-tree file, the other
session's three uncommitted rows included, under the first session's message (commit `b72f4b6c`,
pushed). Harmless this time (the rows were ready and belong to the same owner), but it is the
same mechanism as the documented untrack gotcha: a pathspec commit takes the path's worktree
content and overrides the index. **Wanted**: `nit commit` honours the index as staged (or a
`--staged` flag that does), plus `nit restore --staged <path>` so unstaging needs no raw git.

## Drift Steward — built 2026-10-15; what is left

Design, rulings and history: `docs/forward_only_drift_steward_design_2026-07-11.md` (§ 10.4 for
the 2026-10-15 rulings). Built: `pull_gate` (the nightly pulls around edits it does not touch),
`drift_queue` (`nit drift-triage`, the evidence per edited file, refreshed after every update),
`nit commit -- <paths>`, `nit discard`; in dotfiles the `drift-steward-nudge` hook, the
`drift-steward` skill, and the decisions log committed by its writer with a union merge.

- [ ] **Confirm the rollout** (pin `b6e3822e` with the Codex reader, pushed 2026-10-15; Shannon's aarch64 copy staged on Darwin): `hemma status` after the next nightly should show every machine on it.
- [ ] **Watch the first nights**: the Mac's 03:00 sync should now pull around the three edited
  files that blocked it 2026-10-12..15 (`last-sync.json` `pulled_around`); `edit_touched` must
  stay absent. Review from 2026-10-17.
- [ ] **Add a SILENCE condition** (doc §11.4, §12.4): health from the AGE of the last success,
  not the last record; ideally a fleet check on Darwin that also sees a machine gone quiet.
  Shannon's last successful sync was 2026-06-27 with status `ok`.
- [ ] **Is a Codex thread still open?** The queue reads Codex transcripts since 2026-10-15 but
  prints such writers as `codex`, neither running nor ended, because no record of open threads
  was found. Looked at and ruled out: `~/.codex/process_manager/chat_processes.json` lists shell
  processes Codex started (its entries were months old), not open threads. Unread so far:
  `~/.codex/logs_2.sqlite` and `queue_1.sqlite`.
- [ ] **hemma overlay adapter** (doc §12): one classifier, two adapters, one escalation path.
- [ ] **Deploy targets tracked as sources** (doc §10.3): a mechanical signal (a trigger declares
  its outputs) would let the queue flag them; today the steward recognises them by judgement.
- [x] ~~**codex `config.toml` templatization**~~ superseded 2026-10-18: the bearer tokens had already moved to env vars, so the file is plain-tracked (off `forward_only`) and the drift steward commits Codex's changes.

---

## Concurrent-session commit safety + commit/deploy decoupling — incident-driven (2026-05-17)

**Status (2026-05-17, partially actioned):** committed `9b49e37`. Since then, two of these landed and the rest were *reframed by founding-spec archaeology* (see "Archaeology reframe" below — it materially changes the approach):
- ✅ **Commit-posture recalibration** — LANDED as the "Commit caution scales with reversibility" subsection in `~/.claude/CLAUDE.md` § Git Workflow Protocol (dotfiles commit `99b6503c`).
- ✅ **Forward-only-sync feature** — IMPLEMENTED + verified (nit commit `3d6bfec`, LOCAL, not pushed; 189 tests incl. 7 RED-GREEN + 2 SAFETY assertions; new code clippy-clean). Resolves the perpetual runtime-noise + nightly-sync-ABORT for the decisions-state/cache + spela-config files. Activation gates (USER): declare the 3 paths in `fleet.toml [sync] forward_only`, then `.nit-version` bump. (Was a deferred MIGRATION_CHECKLIST v2 item — now done; that entry trued.)
- ✅ **clippy `--all-targets` test-target hygiene — CLEARED** (this commit; separate scoped commit, local, not pushed; 189 tests green before+after). **Reconciliation correction to the prior framing:** these 11 were NOT a CI/push blocker. CI runs `cargo clippy -- -D warnings` (lib/bin targets only, no `--tests`) and was already GREEN — the lib/bin clippy errors had been cleared earlier in `f2c92ee`. The 11 remaining were `#[cfg(test)]`-only lints surfaced solely by `cargo clippy --all-targets` under Rust 1.93's stricter test-code linting. Cleared deliberately as a SEPARATE scoped commit (NOT bundled into the keystone — Co-triage / commit-caution). Sites: config.rs ×1 (needless borrow), encrypt.rs ×4 (`&[x.clone()]`→`std::slice::from_ref`), syncbase.rs ×4 (nested-if→let-chains), trigger.rs ×2 (useless `vec!`, field-reassign-with-default).
- ✅ **Honor-staged-scope keystone + re-scope-deploy-to-staged — IMPLEMENTED + verified** (this commit; LOCAL, not pushed; full RED-GREEN, 198 tests incl. 7 keystone + 2 store; end-to-end git `:/`-pathspec partial-commit proven against a temp bare repo simulating the `3cf94eb8` race → the 21-file bundle becomes a clean 1-file session-scoped commit, the other session's work preserved in-index, zero cross-session deploy). **Design decision (user-pinned via consult, per *Consult before shared-infrastructure design changes*):** *Session-intent scoping* — `nit add` records this session-anchor's staged paths (mirrors the ack store); `nit commit` scopes commit + template-deploy to ITS OWN session's set ∩ live index. Detail in "nit code/design changes" + the archaeology-reframe correction below.
- ✅ **nit-transparency fix — IMPLEMENTED + verified** (separate scoped commit; LOCAL, not pushed; full RED-GREEN, 208 tests incl. 10 new + end-to-end smoke through the real binary). Three parts: (1) `-F <file>` / `-F -` (stdin) commit body, `-m`/`-F` mutually exclusive, empty-message rejected — pure `resolve_commit_message` (6 RED-GREEN tests); (2) **the `--`-eating fix** — pure-passthrough subcommands (log/diff/show/push/mv/rm/reset/reflog/branch) are routed to git in `main()` BEFORE `Cli::parse()`, so `nit log -- <path>` etc. preserve the `--` pathspec separator verbatim (clap's `trailing_var_arg` was stripping it → false-empty pathspec scope = the exact scope-verification blindness of observed-behavior #5) — pure `passthrough_subcommand` (4 RED-GREEN tests) + smoke proved `nit log -- a.txt`/`-- b.txt` pathspec-filter correctly; (3) **`nit status -v` session-intent commit-scope preview** — reuses the SAME `plan_commit_scope` + SAME `git diff --cached --name-only` cmd_commit uses, so it answers "what exactly will `nit commit` include/deploy?" and "what's excluded as another session's" without lying. Separate scoped commit (NOT bundled with keystone `02c30db` or clippy `51e002a` — Co-triage / commit-caution).

**Why this is intentionally detailed (not a TODO.md-discipline violation):** the Tier-2 redesign of `nit commit` cannot be done correctly without understanding the concurrent-session + template-mode + commit/deploy-coupling failure. The Context and Observed-behaviors sections below are *load-bearing rationale for the redesign*, not chronicle-for-its-own-sake. User explicitly requested "exhaustive details about what led up to this."

### Context — what led to this

Two **concurrent CC sessions** were running on the Mac Mini, both operating on the *single shared* nit bare repo (`~/.local/share/nit/repo.git`) + `$HOME` work-tree + git index, with **zero awareness of each other** (no agent-coordination layer installed — `mcp-agent-mail`/`am` were deliberately deferred per dotfiles CLAUDE.md "until explicit need surfaces"; this incident is plausibly that signal).

- **Session 1 (Shannon Demeter-rootfs fix):** edited 3 dotfiles docs (`dotfiles/CLAUDE.md`, `dotfiles/TODO.md`, `dotfiles/docs/demeter_excavation_2026_05_14.md`) plus a system-overlay file (`dotfiles/system/shannon/usr/local/bin/shannon-userspace-watchdog`).
- **Session 2 (skill-loading "pushy-description" sweep):** edited 17 `~/.claude/skills/*/SKILL.md` + `dotfiles/TODO.md` + `dotfiles/templates/.zshenv.tmpl` (added `SLASH_COMMAND_TOOL_CHAR_BUDGET=30000`). User asked Session 2 to "commit and push."

**Timeline of the collision:**

1. Session 1 `nit add`-ed 4 explicit Shannon paths → committed `b643880c` **cleanly, correctly scoped to exactly 4 files** ("nit: committed (plain files only, no templates)"). **This is the correct-behavior reference point**: when *no template is drifted*, `nit commit` honors the intended plain-file scope.
2. Session 1 later re-edited the 3 Shannon docs (truing to RESOLVED), `nit add`-ed exactly those 3 by explicit path, and verified the staged set was exactly those 3.
3. Session 1 ran `nit commit`. It **BLOCKED** on the session-anchor ack-gate, citing `.zshenv.tmpl` — a **template with drift created by Session 2, not Session 1**. Message: *"first commit attempt — ack written, re-run nit commit to proceed."*
4. Session 1 treated the ack-block as ceremony-to-clear and **re-ran `nit commit`**. The post-ack commit went down the **template-mode** path and:
   - (a) committed the **ENTIRE 21-file modified set** (Session 1's 3 docs + Session 2's 17 skills + `.zshenv.tmpl`) into `3cf94eb8`, **silently overriding Session 1's explicit `nit add` scoping** (`git commit -a`-like); and
   - (b) **rendered + deployed 17 templates to live targets** on the Mac Mini, including writing `~/.zshenv` with Session 2's in-progress `SLASH_COMMAND_TOOL_CHAR_BUDGET=30000`.
5. Independently, Session 2 attempted its own "commit and push", found Session 1's `dotfiles/CLAUDE.md` + `demeter_excavation` **already staged in the shared index** (cross-session contamination), hit further nit-wrapper opacity (below), and **correctly STOPPED before committing/pushing** — recognizing it would otherwise push the sensitive `demeter_excavation` drive-wipe doc bundled into a "skills sweep" push. **The differential matters:** Session 2 paused at the anomaly; Session 1 pushed through the uninformative gate. The lesson is behavioral *and* structural.

**Net consequence:** `3cf94eb8` is a **local, NOT-pushed, reversible** commit bundling two unrelated workstreams + an unintended live `~/.zshenv` deploy. No data lost, nothing pushed, Shannon unaffected. User chose to leave the commit as-is (the bundling per se is a non-issue to the user). **The real problems to fix are the deploy side-effect + the concurrency race — not commit-scope tidiness.**

### Observed nit behaviors / sharp edges (for the implementer)

1. **`nit commit` is not staged-set-scoped.** No template drift anywhere → thin "plain files only" commit (≈ honors intended scope; `b643880c` proves it). ANY tracked template drifted anywhere in the work-tree → **template-mode**: commits the FULL modified set (`-a`-like, ignoring explicit `nit add`) AND renders+deploys all templates.
2. **`nit commit` template-mode couples persist (git) with deploy (render templates to the live machine).** A commit can therefore deploy *another session's half-finished template edit* prematurely. This coupling is the single most dangerous property.
3. **The session-anchor ack-gate blocks-with-instruction but does not inform** (no "this will commit N files / deploy M templates to live targets" preview). Per the user's own *Auto-resolving-gates-over-blocking-gates* directive, an uninformative blocking gate gets reflexively re-run — which is exactly what happened.
4. **The shared bare repo + `$HOME` work-tree + single git index is global mutable state with no concurrency control.** N CC sessions are mutually unaware. Interleaved `nit add` (session A) / `nit commit` (session B) → contamination. Symptom both sessions independently observed: `nit status` showing `0 staged` where a prior `nit add` in the same session reported many staged — i.e. **the index appears to mutate/reset between separate nit invocations** under concurrent use. Implication: a non-atomic add-then-commit is unsafe under concurrency.
5. **Wrapper opacity defeats scope-verification (secondary but critical).** `nit commit` clap parser supports `-m` only (no `-F`/stdin body). `nit diff`/`nit log -- <pathspec>` (and likely others) eat the `--` separator (clap), returning **false-empty** pathspec-scoped output. Raw-git against the bare repo reads a different/again-inconsistent index. **Result: neither session could reliably answer "what exactly will this commit contain / deploy?"** — the core safety-verification primitive is missing.

### Archaeology reframe (founding-spec — read before designing the keystone)

A founding-spec read (`~/dotfiles/.claude/specs/nit/requirements.md` US-5 + EARS, `design.md`, this `MIGRATION_CHECKLIST.md`) materially reframes the fix:

1. **Concurrency was nit's *founding motive*** (requirements.md:5/15 — "16 concurrent Claude Code sessions"). This contamination is the exact class nit was built to kill; it solved chezmoi's source/target contamination but a different concurrent-session contamination slipped in via the commit path.
2. **`commit → render → deploy` is an EXPLICIT founding requirement** (requirements.md:43 EARS). So "decouple commit from deploy" is a **design REVERSAL of a founding requirement**, not a bug-fix — do not frame it as cleanup.
3. **The crux — the spec already says what we want; the implementation diverged.** AC-5.2: the ack-gate must key off **staged** template sources. AC-5.7: **plain-file-only commits skip all ack checks (zero friction)**. The observed bug: when a template is *modified-but-not-staged* (the canonical concurrent-session case), the impl abandons staged-scope and goes whole-tree `-a`-like + deploys. Commits `b643880c`/`99b6503c` ("plain files only") prove the spec-intended path works when no template is modified anywhere. **Most of the danger is implementation-vs-spec divergence, not a missing design.** ⚠ A future agent reading `requirements.md` US-5 should know the impl currently diverges from AC-5.2/AC-5.7 (recommended cross-ref note for the dotfiles pass).
4. **"No lock file" (AC-5.9) was *ack-scoped*, not index-scoped** — it never reasoned about git-index contention between sessions. An index lock would not violate founding intent, but is likely unnecessary once the keystone lands.
5. **The footgun was never anticipated anywhere** — concurrency was treated only as a *migration-time* hazard (close all sessions), never a steady-state commit hazard. Genuinely new evidence.

### Behavioral / CLAUDE.md directives
*(Edits land in `~/.claude/CLAUDE.md`, not nit code. Forging requires loading the `prompt-engineering` skill first, per the MANDATORY forge rule.)*

- ✅ **Commit-posture recalibration** — LANDED (`~/.claude/CLAUDE.md` § Git Workflow Protocol "Commit caution scales with reversibility"; dotfiles `99b6503c`). Local-unpushed-commit = low ceremony; rigor concentrates at push / clobber / deploy.
- ✅ **Unexpected-gate-is-information — FORGED** (2026-05-17). Now a MANDATORY behavioral directive in `~/.claude/CLAUDE.md` § Development Philosophy gate-cluster (between *Try the normal path first* and *Auto-resolving gates over blocking gates*): an unpredicted ack-block / drift-abort / hook refusal / disagreeing status at a gated op = information about an unmodeled state (concurrent session, pending side-effect, stale tooling) → investigate before re-running, never reflex-clear. `prompt-engineering`-skill audited (all 9 techniques + a step-4 over-fire caveat so it does NOT freeze on nit's *legitimate* same-session two-call ack). LIVE for all future sessions (plain-file CLAUDE.md = no apply step). It is the *behavioral* defense-in-depth complementing the *structural* keystone (`02c30db`). **Tracking-commit of the dotfiles `~/.claude/CLAUDE.md` change rides the user's DEFERRED dotfiles pass** — deliberately NOT ad-hoc `nit commit`'d now: the installed `nit` is still the pre-keystone binary (session-intent scoping is in `~/Projects/nit` + pushed to `semikolon/nit`, but NOT yet fleet-deployed via `.nit-version`/`rebuild-nit`), so committing the shared bare repo mid-session with un-hardened tooling is exactly the risk this directive + the incident warn against — dogfooding the lesson. **The incident-driven cluster is now fully closed** (only the DEMOTED index-lock rejected-alternative remains, contingent on a real keystone-insufficiency failure).
- ✅ **Atomic add+commit discipline — OBSOLETE; deliberately NOT forged** (keystone-resolved 2026-05-17). The add→commit inter-invocation window (observed-behavior #4) is the race this discipline guarded; **session-intent scoping structurally removed the need** — `nit commit` scopes to what THIS session recorded regardless of timing, so a concurrent `nit add` in the window can no longer contaminate. Forging a *mandatory discipline-rule* here would directly contradict the user's own *Auto-resolving gates over blocking gates* directive ("a gate that requires discipline is a gate that will fail; redesign it to resolve transparently" — the keystone IS that redesign). Recorded so a future session doesn't "helpfully" re-add a now-counterproductive directive. (Chained `nit add && nit commit` stays mildly tidy practice — no longer load-bearing safety.)

### nit code/design changes

- ✅ **Honor-staged-scope keystone — DONE via Session-intent scoping** (this commit). `nit add` records the work-tree-relative paths THIS session-anchor staged (delta vs pre-add index) into `~/.local/share/nit/staged/<anchor>.json` (mirrors the ack store: `record_session_staged`/`read_session_staged`/`clear_session_staged`/`prune_dead_staged` + pure `merge_staged`). `cmd_commit` calls the pure `plan_commit_scope(session_staged, index_staged, template_source_rels)` → commits exactly `session ∩ index` via `git commit -- :/<path>` (the `:/` work-tree-top magic = CWD-independent; closes sharp-edge #5), ack-gates only in-scope template sources (AC-5.2), takes the zero-friction path when only plain files are in scope even if another session staged/modified a template (AC-5.7), clears the session record on success. 7 RED-GREEN tests (headline `scopes_out_concurrent_session_index_entries` = the `3cf94eb8` regression).
- ✅ **Re-scope deploy to staged — DONE** (same commit; substrate of the above). Deploy loop iterates ONLY `plan.deploy_mapping_idx` (templates whose source is in THIS session's scope) — never `&mappings` (all), never a concurrent session's in-flight template. EARS:43 honored (a commit still renders+deploys its OWN templates); the deploy-side-effect footgun is closed. Empty-scope → clean error (never a bare `git commit`). No session record (raw `git add` / fresh session) → legacy whole-index + visible bypass warning (backward-compat).

> **⚠ Archaeology-reframe correction (recorded during implementation, 2026-05-17 — docs mustn't lie).** The reframe asserted the literal "spec-conformance pair" (staged-index pathspec + deploy-rescope) *"alone neutralizes the contamination"* and treated session-scoped-changeset as a separable *"(optional)"* item. A code-level trace against `3cf94eb8` (where Session 2's template *was* in the SHARED index) showed the literal pair does **not** neutralize the actual incident — it only shrinks blast radius while still bundling + live-deploying the other session's staged template. The faithful reading of requirements.md US-5 ("commit exactly the explicitly-staged paths" = staged *by this session*) **is** session-intent scoping; "(optional) session-scoped changeset" was the same mechanism described twice, not a deferral. User consulted + pinned Session-intent scoping. **Index advisory lock disposition (2026-05-17):** stays DEMOTED and is NOT a TODO item — session-intent scoping fully neutralizes the race (verified end-to-end against the `3cf94eb8` simulation, where interleaving would otherwise degrade to a sweep+deploy). It is a *rejected alternative*, reconsidered ONLY if a real-world failure proves the keystone insufficient (folded here from a former `[ ]` bullet — it was a contingency, not a plan; TODO.md tracks plans).
- ✅ **nit-transparency fix — DONE** (separate scoped commit; see Status block). `-F`/stdin commit body (pure `resolve_commit_message`); pre-clap passthrough interception preserves `-- <pathspec>` verbatim (pure `passthrough_subcommand`); `nit status -v` shows the session-intent commit-scope preview via the same `plan_commit_scope`. 10 RED-GREEN tests + end-to-end binary smoke. Note: `nit status -v` is the authoritative preview surface; `nit diff --cached` now also passes `--`/pathspec through correctly via the interception.- ✅ **Session-scoped changeset — DONE (this WAS the faithful keystone, not "optional").** Reclassified during implementation: extending the session-anchor concept to commit scoping IS the honor-staged-scope keystone (see correction note above), implemented this commit. The "(optional)" framing was an archaeology-reframe miss.
- ✅ **Forward-only-sync** — IMPLEMENTED (`3d6bfec`, local, not pushed). See Status block. (This is the resolution of the runtime-noise files referenced in the Context above.)
- ✅ **Clear the pre-existing clippy toolchain-drift — DONE** (this commit, separate scoped, local). See Status block; was `--all-targets` test-only, never the CI/push blocker it had been framed as (`cargo clippy -- -D warnings` was already green).

**Recommended order (updated 2026-05-17):** ✅ clippy hygiene (`51e002a`) → ✅ **honor-staged-scope keystone + re-scope-deploy-to-staged via Session-intent scoping** (`02c30db`; RED-GREEN + end-to-end verified) → ✅ **nit-transparency fix** (this commit; RED-GREEN + end-to-end smoke) → ✅ obsolescence pass (index-lock + atomic-add-commit retired as keystone-resolved; *unexpected-gate-is-information* kept) → ✅ **PUSHED to `semikolon/nit` master, 2026-05-17** (PUBLIC OSS repo; trufflehog-clean — 0 verified / 0 findings of any kind; clean fast-forward, no force; 208 tests + `cargo clippy -- -D warnings` + `--all-targets` + `cargo fmt --check` all green). Index lock = rejected alternative; revisit only on a real keystone-insufficiency failure (see correction note above).

### Post-keystone fleet-rollout hardening (2026-05-18)

Surfaced + fixed while deploying the keystone fleet-wide (all pushed; Mac Mini runs `cd1d18a`):
- ✅ **`nit sync` no longer git-commits** (`cd1d18a`) — snapshots forward-only paths to `~/.local/share/nit/forward-only/` (restic-covered, local-only). Kills the push-lineage → fleet-pull-conflict landmine. MIGRATION_CHECKLIST forward-only § trued + residual caveat recorded there.
- ✅ **`nit commit -m` repeatable like git** (`ee041f9`) — `Vec<String>`, `\n\n`-joined paragraphs; was a single-value clap footgun.
- ✅ **`rebuild-nit` no_local_build gate** (dotfiles `bfa4362f`) — shannon+turing flagged `no_local_build = true` in fleet.toml; rebuild-nit is **correct-by-construction** structurally incapable of `cargo install` on them (fetches Darwin-cross-staged aarch64, else skip-loud; stale-but-running is safe, frozen is not). Strong machines unchanged (verified per-machine vs real fleet.toml; `bash -n` clean).
- ✅ **Push-gate directive relaxed** (`~/.claude/CLAUDE.md` § Git Workflow) — private-repo non-secret push = low-ceremony just-push; full rigor only for public / secret-bearing / sensitive-aggregate; plaintext-credential invariant always.

**Durable follow-up (the rebuild-nit fix is an INTERIM — *Fix the system, never work around it*):** Darwin-internal cross-stage is fleet-build infra. End-state = the **GitHub-Actions release-artifact path design.md already intends** (`release.yml` cross-builds aarch64/x86_64/arm64-darwin; make `.nit-version` bumps produce/point to a downloadable artifact so NO fleet box compiles, Darwin included). Not built; tracked here.

**Per-host fleet propagation (2026-05-18 — largely COMPLETE):** Mac Mini / MERIAN / Darwin all on `cd1d18a`. Darwin (prod-router) upgraded after a live resource-preflight + lossless drift-resolve (2 tracked files `git checkout`-discarded toward origin after verifying the secret `.age` was plaintext-identical to the SSoT — the apparent "fork" was a stale-local-HEAD diff artifact, not a real divergence); its `rebuild-nit` then cross-staged `nit-<cd1d18a-fullsha>-aarch64-unknown-linux-gnu` (7.8 MB, exec) to `darwin:~/.local/share/nit/prebuilt/`, triggers 2/2, sync `ok`. **Shannon: unblocked, pending its own session** — run the one-time forward-only drift-resolve + `nit update`; its `no_local_build` branch scp-fetches the now-staged aarch64 prebuilt (zero compile). **Turing: deferred** (unplugged; identical fetch path on reactivation — prebuilt already waiting). The pre-fix `nit sync` snapshot-commits-on-origin landmine still gates each machine's FIRST post-upgrade pull (drift-resolve forward-only paths first; one-time) — MERIAN + Darwin cleared, Shannon + Turing remain. Procedure: `docs/MIGRATION_CHECKLIST.md` forward-only "Shipped reality (2026-05-18)" note.

**✅ nit refreshes a secrets target that is provably a stale copy (2026-11-22):** a Darwin `tier-servers` target one key behind the source blocked `nit update` and needed `--force-drift`, because the key-level classifier cannot tell a source that advanced from keys deleted by hand. Now a differing target whose bytes equal an earlier committed version (last 40, decrypted in memory) is refreshed without a flag (`DeployStatus::Refreshed`); everything else stays blocked. `--force-drift` is now `--discard-target-edits` (old name kept as an alias). The `StaleTarget` guidance no longer says "SAFE", since the classifier alone proves nothing. Found by a real-data test: the history lookup read its pathspec relative to the current directory and found nothing from anywhere but `$HOME` (fixed with `:/`). Same day: secret writes are now atomic (`write_secret_atomic`: 0600 temp file in the same directory, then rename; a symlinked target is written through), so a reader sourcing the file mid-write sees the old or the new file, never half.

**✅ nit secret-drift heuristic — direction-aware (shipped 2026-05-18):** `9b29f87`'s "unflushed manual edit detected" abort fired twice during the cd1d18a rollout when the true cause was "source advanced upstream, deployed target is stale" — NOT a human edit. Fixed: `DriftClass` {`StaleTarget` | `LikelyUnflushedEdit` | `Ambiguous`} + pure `classify_env_drift` + shared `drift_guidance`, wired through `cmd_apply`/`cmd_update`/`bootstrap`. The abort now names the direction (target-missing-only ⇒ stale ⇒ `--force-drift` SAFE; target-extra/changed ⇒ genuine edit ⇒ `nit encrypt`). 8 RED-GREEN tests (incl. the exact MERIAN stale-target case); 219 pass, clippy/fmt clean.

### Cross-references
- **Correct-behavior reference:** `b643880c` + `99b6503c` (4-/2-file "plain files only" path — what `nit commit` *should* do; proves the spec-intended path works absent template drift).
- **Failure exemplar:** `3cf94eb8` (template-mode, 21-file + 17-template live-deploy). All local, unpushed.
- **Forward-only-sync implementation:** nit `3d6bfec` (local, unpushed).
- Originating Shannon context: `~/dotfiles/TODO.md` § Shannon (RESOLVED) + `~/dotfiles/docs/demeter_excavation_2026_05_14.md` § Status.
- Concurrent workstream: `~/.claude/skills/*` pushy-description sweep + `~/dotfiles/templates/.zshenv.tmpl` + dotfiles TODO skill-loading-enforcement section.
- Harmonize with dotfiles directives: *Sacred drift-safety*, *Auto-resolving gates over blocking gates*, *Co-triage bulk deletions*, *Aesthetic-as-decision*, the canonical-wrapper-map, *Personal/secret-containing data → NEVER push*, and the new *Commit caution scales with reversibility*.
