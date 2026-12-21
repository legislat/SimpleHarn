---
title: Verification and evidence
owner: operator
status: active
audience: [agent, reviewer, release-operator]
source_of_truth_for: [gate, evidence]
last_reviewed: 2026-12-21
review_trigger: behavior-change, release
---

# VERIFICATION.md

Up: `docs/DOCS_README.md`. This file is the single home of the verification gate and the
evidence rules. No other document lists gate commands. Every other document links here.

## The cardless gate

The cardless gate is exactly these commands, in this order:

```text
cargo check --all-targets --features tray
cargo test --features tray
cargo clippy --all-targets --features tray -- -D warnings
cargo fmt --check
node tests/webui/webui_dom_test.mjs
node scripts/check-docs.mjs
node scripts/check-instructions.mjs
node scripts/check-comments.mjs -Fail
node scripts/check-test-paths.mjs
node scripts/check-engine-knobs.mjs
node scripts/check-findings.mjs --strict
node scripts/check-tasks.mjs -Strict
node scripts/check-release-sums.test.mjs
```

- `cargo test` includes the doc-test.
- The cargo commands carry `--features tray`, the shipped Windows set, so the
  gate compiles the tray module and every tray pin. A build without the feature
  is headless; the Linux CI job builds and tests that form.
- A gate line that omits one of these commands is stale.
- The gate must not start an engine and must not load a model.
- The gate runs from any session, including a served session.
- `node scripts/check-tasks.mjs -Strict` validates the private task files, queue rows,
  and grandfather dispositions when the handoff root is present, and skips cleanly on
  a public clone. The default mode skips legacy grandfather entries; `-Strict` validates
  every task file and reports explicit debt dispositions as warnings.
- `node scripts/check-findings.mjs --strict` validates the private handoff
  `FINDINGS-OPEN.md` register against the default exact-ID baseline
  `<handoff>/FINDINGS-OPEN.baseline` and skips cleanly on a public clone. Existing
  violations on baseline IDs are grandfathered; a new ID fails. The check is local only:
  public CI cannot read the private handoff repository, and no remote hook or branch
  protection is claimed.
- `node scripts/check-docs.mjs` also fails a durable doc whose `review_trigger`
  names `release` when its `last_reviewed` date predates the latest release tag.
  A tree with no tags skips the rule.

`scripts/gate.sh` (Linux primary) and `scripts/gate.ps1` (Windows) are the executable
forms of this list and its tiers. Both scripts implement the documented commands in
order and the tiers below. The scripts are authoritative and this list describes them.
A gate change needs an operator-approved edit to this file first, then the same change
in both scripts.

Tiers (operator ruling 2026-12-08): a commit inside a task carries the fast tier —
`cargo check --all-targets --features tray`, `cargo fmt --check`, the webui DOM
command, and every node checker in the documented order, including
`check-findings.mjs --strict` and `check-tasks.mjs -Strict`. The full cardless gate runs
at every batch tip and at the release commit; the tested commit of a batch is its tip,
and one dated full-gate record at the tip covers the batch. The fast tier switch is
`--fast` (alias `-Fast`) on `scripts/gate.sh` and `-Fast` on `scripts/gate.ps1`. An
unknown argument refuses the run. A red fast tier stops the line; recovery after red
follows `docs/process/REVIEW.md` in full. CI runs the full gate in the Windows
gate job on pushes to `main` and on every pull request. The Linux CI job runs
its own check, test, lint, and format steps. CI is not a tier and does not
change.

## Closure snapshot check

At a clean closure checkpoint, after the HANDOFF snapshot and commits are current, run:

```text
node scripts/check-snapshot.mjs --strict
```

- This is the local closure gate step. A public clone prints SKIP and exits 0.
- The checker validates deterministic snapshot facts: public and handoff branch/HEAD
  facts, origin/main, unpushed/ahead counts, the public untracked allowlist, handoff tree
  cleanliness, the closure-parent convention (HEAD, or HEAD^ only when HEAD changes
  `HANDOFF.md`), backup mount/latest readability, and the named active task file. A dirty
  or concurrent snapshot fails with a deterministic tree mismatch until closure commits
  settle.
- `--strict` also escalates operator-maintained advisory fields (gate status, live
  services, basalt, live config, idle landings) to failures. Use default mode for
  deterministic facts only; a strict closure pass requires those fields to be omitted
  or verified.
- This command is not in the dirty-tree cardless gate command list. The cardless gate
  runs from a working tree that may hold uncommitted work, while the snapshot check
  expects clean tree and closure-parent facts after commits. Wiring it into the gate
  would fail every dirty in-progress run.
- Enforcement is local. No remote hook or branch protection is claimed.

## The card gate

- Card tests and model loads run only in an operator-freed card window.
- A served session must never run them. A harness may serve the session while it uses the
  card. The card is then not free.
- The operator runs the card package. Agents prepare the package and self-test its
  cardless parts only.
- Agents must not execute `-Card` paths.
- Automatic card-window runs use one runner script in the private handoff repository;
  the operator trigger `card free: go` is explicit for each window. The runner stops
  the working `simpleharn.service` (SIGINT owns the stop), runs the required suite
  against `REPO/target/release/simpleharn`, and restores the working service in a
  trap; a failed restore prints `RESTORE FAILED` and never hides the failure.
- Weak-runner sessions follow a short driver prompt and one exact script command;
  they write one raw result file and never edit source, config, git, or models. The
  orchestrator reads raw logs and the script verdict directly; no PASS is taken from
  runner prose.
- A card verdict needs evidence from the freed window. A cardless session records a card
  leg as BLOCKED or NOT RUN, never as PASS.

Manual test builds go to the persistent `SimpleHarn_latest_test_build` directory named in
`docs/process/GIT_WORKFLOW.md` ("Build and release directories"); it is refreshed from
current HEAD and the working config before release manual windows or when the operator
asks, and is for operator manual tests only. Automatic card-window tests use
`REPO/target/release/simpleharn` and never this directory. The sweep of other build and
release directories runs after each build or release. That file owns the full rule.

## The tag facts run

A `v*` tag push and a published release trigger `.github/workflows/release-facts.yml`.
This run is neither the cardless gate nor the card gate. It is a release-automated
facts check, and it is cardless: no card tests, no model loads, no engine start, and
no port bind.

- Tag push: the job runs `node scripts/check-doc-facts.mjs`,
  `node scripts/check-changelog-coverage.mjs`, and
  `scripts/release-check.ps1` without `-Prepare`, so the pushed tag must already
  agree with the release facts and its entry must cover its commit window.
- Release published: a guard fails a release that carries zero assets. A published
  release must carry an artifact.
- The workflow log is the record. The run needs no private evidence record, and
  it never substitutes for a card gate verdict.

The changelog coverage leg enforces the changelog entry policy at every tag. It reads the
window from the previous tag to the tag, over the non-merge commits that touch `src/`,
`tests/`, or `Cargo.toml`. `Cargo.lock` stays outside the window. The leg fails when:

- a window commit has no coverage ledger row, or a ledger row names a commit outside
  the window;
- the ledger file is missing, malformed, or repeats a commit;
- the entry for the tag has no `Upgrade urgency:` line;
- the entry for the tag carries no bullet;
- the entry uses a section name outside the Keep a Changelog set, or a `### Internal`
  section;
- the entry omits one of `Added`, `Changed`, `Fixed`, and `Security` without declaring
  it as `<Section>: none`;
- a ledger row marked `breaking` yes has no bullet that contains the word `breaking`;
- a `## Unreleased` section, or the bracketed `## [Unreleased]` spelling, still holds
  content at tag time.

The ledger is a tab-separated file with three columns: the commit hash, the marker
(`bullet: <label>` or `internal: <reason>`), and `breaking` as `yes` or `no`. The release
prep commit is exempt: when its only change to `Cargo.toml` is the version line of the
release under check, it needs no row, because it cannot name its own hash. The ledger lives
in the public tree at `docs/evidence/coverage-<version>.tsv`, because the tag run must read
it. A maintainer keeps the private run record beside the release evidence. Two states print
a `SKIP` line with a named reason instead of PASS or FAIL: a tag whose tree predates this
script, and a tree that sits on no tag while its derived tag is already shipped. A `SKIP`
line is never a PASS. The script owns the exact rules; this section describes them.

| Run | Trigger | What it proves |
|---|---|---|
| Cardless gate | every push, pull request, and local run | code and docs pass the cardless commands above |
| Tag facts | `v*` tag push, release published | release facts agree, the entry covers its window, and a published release carries an artifact |
| Card gate | operator-freed window only | card behavior |

## The release card gate

A feature release (`x.y.0`) runs the agent-driven card suite from the private handoff
repository (`release-card/run.ps1 -Version <tag>`) in an operator-freed window. It proves
hardware behavior: artifact identity, a tiny-model end-to-end leg, swap, timeout, crash
classification, restart custody, the measured stamp, and an unreachable-floor refusal.
Every leg reports PASS, FAIL, or BLOCKED with its reason; a release is blocked unless a leg
is PASS or BLOCKED. Patch releases are exempt. It is neither the cardless gate nor a
substitute for a card verdict, and no leg may report PASS without running.

## Scheduled checks

These checks are not part of the cardless gate. Run them on the named schedule:

- Release and weekly: `scripts/check-onboarding.ps1` clones the repository to a temp
  directory and verifies the durable onboarding path and its links.
- Cycle start: `scripts/health-report.ps1` prints the read-only process health report.
  Every release preflight runs it too, and the release record keeps the output
  (`docs/process/GIT_WORKFLOW.md` step 8).

Record each run as `evidence/<YYYY-MM-DD>-<slug>/` under the private handoff root
that `AGENTS.md` section 2 resolves. A public clone has no such directory (see
`CONTRIBUTING.md`).

## Evidence requirements

Every gate claim needs dated evidence. Each evidence record names:

- the log path as `evidence/<YYYY-MM-DD>-<slug>/` under the private handoff root
  that `AGENTS.md` section 2 resolves,
- the exact command that ran,
- the exit code,
- the counts the command printed.

Rules:

- No claim without a run. Never claim tested, formatted, or lint-free unless the check
  actually ran.
- Report every check that did not run, and say why.
- Name the gate evidence file `gate*.txt` inside its dated evidence directory.
  `scripts/health-report.ps1` reads that name.
- Record a flakiness re-run in the same file or in a separate `gate-rerun*.txt`.
  The health report reads only the final verdict line, `GATE PASS (cardless)` or
  `GATE FAIL (cardless)`. An earlier FAIL line with a final PASS reports PASS.
- Never quote a count that the current run did not print. Counts live in evidence, not in
  durable documents. Durable documents must not embed test counts or DOM leg counts.

## Result vocabulary

| Word | Meaning |
|---|---|
| PASS | The command ran, exited 0, and printed its counts. |
| FAIL | The command ran and exited non-zero, or a check inside it failed. |
| BLOCKED | The environment cannot run the command. Name the blocker. |
| SKIP | The command does not apply to this change. Name the reason. |

- BLOCKED is not PASS. SKIP is not PASS.
- One result per command. Do not merge results into one line.

## Flakiness policy

1. A FAIL stops the line. Fix the cause or record a finding.
2. On suspected flakiness, re-run the failed command in isolation once.
3. Then classify the outcome: PASS with a named transient cause, FAIL with a real cause,
   or BLOCKED with a named environmental cause.
4. Record both runs in the evidence.
5. Do not re-run a suite repeatedly until it turns green.

## Test tiers

| Tier | Home | Runs where |
|---|---|---|
| Unit and integration | `cargo test` | cardless gate |
| Doc-test | inside `cargo test` | cardless gate |
| Web UI DOM stub | the node command above | cardless gate |
| Release-sums falsifier | `scripts/check-release-sums.test.mjs` | cardless gate |
| Changelog coverage | `scripts/check-changelog-coverage.mjs` | release check and tag facts |
| Checker falsifiers | `scripts/check-docs.test.mjs`, `scripts/check-findings.test.mjs`, `scripts/check-snapshot.test.mjs`, `scripts/check-tasks.test.mjs` | standalone, not cardless gate |
| Changelog coverage falsifier | `scripts/check-changelog-coverage.test.mjs` | standalone, not cardless gate |
| Card suite | operator-run package | operator-freed window only |

The commands print their own counts.

## Standalone checker falsifier suites

These suites are not gate commands. Run them standalone when a checker changes:

```text
node scripts/check-docs.test.mjs
node scripts/check-findings.test.mjs
node scripts/check-snapshot.test.mjs
node scripts/check-tasks.test.mjs
node scripts/check-changelog-coverage.test.mjs
```

Each suite prints counted PASS/FAIL lines and exits nonzero on failure. The cardless
gate wires the production checkers (`check-docs.mjs`, `check-findings.mjs --strict`,
`check-tasks.mjs -Strict`) and the release-sums falsifier, not these test scripts. A
public clone skips handoff-dependent checker work cleanly where the checker skips.

## Admission conformance (scripted witness)

The named target `tests/admission_conformance.rs` states the admission invariant
contract in one place. Run it with this command:

```text
cargo test --test admission_conformance
```

- The `cargo test` line of the cardless gate already runs this target. The named
  CI step runs it by name.
- The target runs cardless. It needs no GPU, no model files, and no private
  handoff repository. It binds no port and starts no engine. A scripted witness
  drives the real scheduler actor and the in-process mock engine.
- The scenarios state five invariants: a witness outage refuses, an in-flight
  booking is debited, a same-slot victim is credited at the larger of its
  booking and its measured footprint, eviction releases the cheapest sufficient
  victim set, and an unreachable launch floor refuses before any kill. One API
  leg answers 503 `witness_unavailable` for an unreadable card.
- The scripted witness is a projection, not hardware truth. The target cannot
  replace the card legs: the real NVML reading, the physical release timing of a
  real engine process, and a swap on a real card. Those legs stay in the
  operator-run card suite ("The release card gate"). A cardless conformance pass
  is never a card verdict.
- The credit-rule falsifier runs in a disposable worktree:
  `scripts/seed-admission-regression.ps1`. It flips one expression in
  `src/scheduler/admission.rs`, runs the target there, and proves a non-zero
  exit. The main working tree is never mutated. The script exits 0 only when the
  target goes red. Record its log as `evidence/<YYYY-MM-DD>-<slug>/` under the
  private handoff root that `AGENTS.md` section 2 resolves.

## Definition of verified

A change is verified when all of these hold:

- every cardless gate command has PASS with dated evidence at the tested commit;
- the card legs the change needs have PASS in an operator-freed window, or are named as
  BLOCKED with the window they wait for.

Without that record you may not claim:

- "verified", "green", "tested", "fixed", or "safe";
- a product behavior that no check exercised;
- a card verdict drawn from cardless evidence;
- a pass based on a static code review. A static review is a review, not a run.
