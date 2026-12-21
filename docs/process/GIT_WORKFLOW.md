---
title: Git workflow and release
owner: operator
status: active
audience: [agent, reviewer, release-operator]
source_of_truth_for: [git, release]
last_reviewed: 2026-12-21
review_trigger: behavior-change, release
---

# GIT_WORKFLOW.md

Up: `docs/DOCS_README.md`. This file is the single home of Git and release practice. The gate
lives in `docs/process/VERIFICATION.md`; this file points to it and never repeats it.
Decision D6 approves the narrative commit style recorded here.

## Repository model

- The model is trunk-based. `main` is the only long-lived branch. `main` must stay
  releasable.
- Internal work is trunk-based. The authorized main or orchestrator session
  commits directly to `main`.
- External contributions arrive as pull requests from forks. CI runs on both
  `push` to `main` and `pull_request`.
- Dependabot opens weekly update pull requests for dependencies (see Toolchain
  and dependency policy).
- Subagents never commit. The main session commits reviewed work.
- A non-trivial change needs a subagent review before it lands on `main`. The review
  artifact lives in evidence, not in Git. The method lives in `docs/process/REVIEW.md`.

## Branches and worktrees

- Work directly on `main` for serial work.
- A branch is allowed only for parallel work or a risky experiment.
- Name a branch `<type>/<task-id>-<slug>`, for example `feat/TASK-042-engine-basalt`.
- At most two subagents work at the same time. Each owns a disjoint set of files.
- A worktree is valid only when all of these hold:
  - it has a task file (schema: `docs/process/TASKS.md`);
  - the task file names an owner;
  - the durable docs exist inside the tree;
  - the base commit is current with `main`.
- Run that preflight before the first edit in a worktree.
- No worktree may go stale. No worktree may live untouched for more than 7 days.

## Staging

- Run `git status --short` and read the diff before you stage or commit.
- Stage explicit paths. Never use `git add -A` or `git add .`.
- Inspect `git diff --cached` before every commit.
- Never stage secrets, `.env` files, machine-local config, build output, or unrelated
  changes.

## Commit style (D6)

The house style is a narrative subject that states the outcome. It is not an imperative
command.

- The subject states the result of the change, in plain narrative form.
- Prefer 72 characters or fewer. The hard maximum is 100 characters.
- There is no subject-length exception: the 72-character preference and the
  100-character maximum apply to every commit. The essay lives in the body, not
  in the subject.
- The body is the essay: what changed and why, the finding IDs the commit
  closes, the falsifier test, and the gate result. Evidence is named by record,
  never spelled as a private-repository path (operator decision 2026-11-25).
- One commit is one logical change. One review-scoped batch may cover one review round.
- Never create empty commits or noisy splits.

Subject shape, with a body that lists finding IDs, falsifiers, and the gate line:

```text
Read the strata context figure the engine actually serves

<finding id>: <what changed>. <finding id>: <what changed>.
Falsifiers proven red on the pre-fix code; <gate result> (review <n>).
```

## Protected operations

Each of these requires explicit operator approval before you run it:

- `git reset --hard` and other commands that discard working-tree changes;
- `git commit --amend` and interactive rebase;
- deletion of branches or tags;
- pushes, tags, and release actions.

Force-push and history rewrite are forbidden, always (`AGENTS.md` Section 4). Do not run
them even with approval. There is no exception.

Before an approved destructive step, state the expected impact and verify the target.
Never run these operations to make a tree look clean.

## Review and merge

- Review method and closure live in `docs/process/REVIEW.md`.
- The author cannot review their own work.
- A change with open findings cannot land on `main`.

## Toolchain and dependency policy

- `rust-toolchain.toml` pins the build toolchain. The local build and the CI
  gate build use the pinned version, never a drifting stable.
- `Cargo.toml` declares `rust-version`: the minimum supported Rust version
  (MSRV). The CI `msrv` job checks the crate on exactly that toolchain.
- Dependabot opens weekly update pull requests for Cargo dependencies and for
  GitHub Actions.
- `deny.toml` holds the dependency policy: advisories, licenses, bans, and
  source rules. The CI `deny` job runs cargo-deny on it.
- A dependency bump must keep the MSRV a deliberate choice. When a bump needs
  a newer toolchain, the same change updates `rust-version` and names the new
  MSRV. Never raise the MSRV as a silent side effect of an update.

## Release

A release is a task with acceptance criteria. Run the steps in this order:

1. The gate passes on the release commit (`docs/process/VERIFICATION.md`). Run
   `scripts/check-onboarding.ps1` and require PASS; it is the release-scheduled onboarding
   check that `docs/process/VERIFICATION.md` names.
2. Bump the `Cargo.toml` version. The version's first three segments must match the tag
   (see "Tag and version naming" below); a hotfix release keeps the crate version. The same
   commit updates the webui fixture pins: `tests/webui/fixtures/status.json` quotes the same
   version in its top-level `release` and `version` fields (the parity test compares them;
   `release-check.ps1` check 8 enforces it). The version bump commit may carry the matching
   fixture pins. That change is the prep exemption's only fixture change: the fixture diff
   may add only the matching `release` and `version` pin lines and remove only the prior
   pin lines, with no other fixture line added, changed, or deleted.
3. Write the dated `CHANGELOG.md` entry. Use the Keep a Changelog structure and record
   user-visible changes only. Staging is the standing rule. Every user-visible change
   appends its bullet to `## Unreleased` in its own commit (`## [Unreleased]` is the
   same section). Release prep renames that heading into the dated release entry
   and completes the entry. At the tag `## Unreleased` must be empty, and
   `scripts/check-changelog-coverage.mjs` fails a tag while it still holds content.
   Public release notes carry no machine paths, no operator instructions, and
   no local staging or rollback references. Internal runbook steps stay
   in the private handoff repository. The entry names its upgrade urgency on an
   `Upgrade urgency:` line, and declares each section it does not use of `Added`,
   `Changed`, `Fixed`, and `Security` as `<Section>: none`. Build the coverage ledger
   `docs/evidence/coverage-<version>.tsv` in the same commit: one row per non-merge
    commit in the window that touches `src/`, `tests/`, or `Cargo.toml`, mapped to an
    entry bullet or to an `internal:` reason. The prep commit itself needs no row when
    it changes only the `Cargo.toml` version, or only that bump plus the matching
    `release` and `version` pins in `tests/webui/fixtures/status.json`. A fixture-only
    commit, a wrong or missing fixture `release` or `version` pin, or any fixture change
    beyond the pin lines (including an unrelated added, changed, or deleted fixture line)
    needs a ledger row like any other watched commit. Name it in a follow-up ledger-only
    commit after its hash exists. The ledger format and the structural rules live in
    `docs/process/VERIFICATION.md`.
4. Update the README release claim. It names the tag, never HEAD.
5. Run `scripts/release-check.ps1 -Prepare` and require PASS. It checks the version, tag,
   changelog, README claim, known stale phrases, `cargo doc` warnings, the webui fixture
   pin, the changelog coverage ledger, and that public docs carry no machine paths. In `-Prepare`
   mode the README claim must name the version being prepared. A hotfix prepare passes
   `-CoverageTag <tag>` to `scripts/release-check.ps1`, because the crate version cannot
   carry the fourth tag segment.
6. Create the annotated tag (`v<major>.<minor>.<patch>` or the hotfix form
   `v<major>.<minor>.<patch>.<hotfix>`).
7. Run `scripts/release-check.ps1` without `-Prepare` and require PASS. It confirms the
   tag names the crate version: the tag is `v<Cargo version>`, or its first three
   segments equal the crate version and the fourth segment is the hotfix counter.
8. Record the cardless preflight in the release evidence directory, all green: the full
   cardless gate at the release commit (`docs/process/VERIFICATION.md`),
   `scripts/release-check.ps1` without `-Prepare`, `node scripts/check-doc-facts.mjs`,
   `node scripts/check-changelog-coverage.mjs`, `scripts/check-onboarding.ps1`, and the
   `scripts/health-report.ps1` output.
   Request the operator card window only after this record exists
   (operator ruling 2026-12-08).
9. Feature release (`x.y.0`) only: run the release card suite in a freed window
    (`release-card/run.ps1 -Version <tag>` from the private handoff repository) and
    require every leg to PASS or be named BLOCKED with its reason. The private
    card-window runner drives the Linux twin via one script command and restores the
    working harness; the operator trigger is explicit (`card free: go`). Patch releases are
    exempt. The suite never substitutes for the cardless gate; it proves hardware
    behavior that CI cannot. On Linux or WSL the same legs run with the bash
    twin of the release-card suite in the private handoff repository (bash,
    curl, python3, same report shape). It also refuses to start while a
    protected port or a harness is present.
10. Push the commits and the tag. Each push needs operator approval.
11. Download the Windows (`simpleharn-win-x64`) and Linux (`simpleharn-linux-x64`)
    workflow artifacts from the tag run. Render the release notes with
    `scripts/render-release-notes.ps1`, then publish with
    `scripts/publish-release.ps1` (the only supported publish path; on a Unix host it
    runs the packaged Windows exe through Wine for the `--version` check). The manual
   `make-public-asset.ps1` packaging remains a fallback for a runner outage; its zip
   must still pass the wrapper. Windows builds are not byte-reproducible: the
   MSVC PE COFF timestamp and debug directory differ between two clean builds.
   Record both hashes, verify the published artifact against `SHA256SUMS.txt`,
   and never claim a rebuild hash. Deploy the verified Windows artifact, verify the boot,
   and keep the Linux verdict honest: the CI build proves compilation and packaging,
   not a Linux GPU load.
12. Keep and name the rollback artifact: the previous release stays in the fallback
    directory named below.

### Tag and version naming

The naming rule (operator ruling 2026-11-10):

- A release tag is `v<major>.<minor>.<patch>` or `v<major>.<minor>.<patch>.<hotfix>`.
  The optional fourth segment is the hotfix counter: a fix on a shipped patch line gets
  its own number instead of racing the semver patch number (`v1.5.1.1` follows `v1.5.1`).
- `Cargo.toml` stays valid three-part semver; Cargo cannot hold a four-segment version.
  A hotfix release keeps the crate version, so the tag's first three segments must equal
  `Cargo.toml`: `v1.5.1.1` accompanies crate `1.5.1`. The hotfix counter lives only in
  the tag, the changelog heading, the README release claim, and the asset names.
- Release assets are named from the tag without its leading `v`, so a hotfix release
  ships `SimpleHarn-1.5.1.1-win-x64.zip` and `SimpleHarn-1.5.1.1-linux-x64.tar.gz`.
- `scripts/release-check.ps1` accepts both tag shapes and refuses a tag whose first
  three segments differ from `Cargo.toml`; the failure message names the accepted forms.
  Use `scripts/release-check.ps1 -CompareTag <tag>` to run that one comparison alone.
  In `-Prepare` mode the tag does not have to move: a newer crate version prepares a
  normal release, and a crate version equal to the tag core prepares a hotfix on the
  current crate version. The equal-core case prints an explicit interpretation line —
  `preparing a hotfix: crate version <v> equals the tag core of <tag>; this is read as
  hotfix intent, not as a forgotten Cargo.toml bump - if a new release was intended,
  bump the crate version first; the new tag is v<v>.<hotfix>` — so a forgotten version
  bump reads as hotfix intent instead of hiding in a bare PASS.
- The webui fixture and every `Cargo.toml` comparison stay three-part;
  `node scripts/check-doc-facts.mjs` takes the release tag (three or four segments)
  from the latest dated changelog heading and requires its first three segments to
  equal the crate version.

The same tag is the release identity a binary carries. The build script resolves the
tag that names the built commit exactly, and only from a tracked tree with no local
changes: a tagged clean build embeds its exact tag, and an untagged or dirty build
reports no release identity. `/har/status` then carries both facts — `version` stays
the three-part crate semver and `release` names the embedded tag or null — so a
running binary always states which tag it came from, or states plainly that no tag
proves it.

Rules:

- No tag without a changelog entry and a matching version.
- No tag while the changelog coverage check fails: every non-merge window commit needs a
  coverage ledger row, and the entry must hold the structure the check enforces. The leg
  runs inside `scripts/release-check.ps1` and in the tag facts run
  (`docs/process/VERIFICATION.md`).
- Commits after a release are unreleased. The README release claim moves only with the
  next tag. A user-visible change appends its `## Unreleased` bullet in the same
  commit.
- `scripts/release-check.ps1 -SkipDoc` skips only the `cargo doc` leg. The release check
  requires zero doc warnings, so both release steps run without `-SkipDoc`. Do not use
  `-SkipDoc` to pass a release with known doc warnings.
- `scripts/release-check.ps1` check 9 enforces the machine-path ban across the public
  docs (`README.md`, `CHANGELOG.md`, `CONTRIBUTING.md`, `AGENTS.md`, and
  `docs/**`, including the decision ledger). Documented engine defaults stay allowed.
- The README release and asset facts are checked by `node scripts/check-doc-facts.mjs`.
  CI runs it as a step, and `scripts/release-check.ps1` runs it in the release check.
- A `v*` tag push triggers `.github/workflows/release-facts.yml`. That job runs
  `node scripts/check-doc-facts.mjs` and `scripts/release-check.ps1` without `-Prepare`
  on the pushed tag, so a tag that disagrees with the release facts cannot pass unseen.
  The run is cardless.
- The Linux artifact is built headless from the tag in CI. Never build it from a dirty
  worktree, and never attach an artifact whose `.sha256` file does not match it.
- A published GitHub release triggers the artifact guard in the same workflow. It fails
  when a release has zero assets, when any archive asset has no matching checksum, or
  when the release body carries a placeholder, an escaped table cell, or a control
  character. The guard is cardless.
- `scripts/publish-release.ps1` is the only supported publish path. It verifies the
  assets, the five-entry zip manifest, the embedded release identity, and the cadence
  rule before `gh release create`. The manual GitHub UI path is not supported for a
  release.

### Release cadence

The operator ruling (2026-11-13):

- Normal releases are at least **seven days** apart, measured from the previous
  published normal release in UTC. Non-urgent fixes accumulate for the next normal
  release.
- An urgent hotfix may publish at most **once per 24 hours**. Allowed reasons are a
  P0 defect, a security defect, or a named core-function regression (admission, spawn,
  ownership) with no workaround. The operator approves it and passes
  `-UrgentReason <text>` to `scripts/publish-release.ps1`; the reason is recorded in
  the release notes.
- Four-segment tags are reserved for urgent hotfixes. Normal releases stay
  three-part semver.
- A security emergency inside the 24-hour window requires the explicit
  `-ForceCadence` switch plus the reason; without it, the wrapper refuses.
- The rule starts at the next release after 2026-11-13. It does not reclassify the
  2026-11-10 history or the `v1.5.1.6` hotfix (released 2026-11-16).

### Build and release directories

The operator rule (2026-11-06; amended 2026-12-19):

- Manual test builds live in one persistent `SimpleHarn_latest_test_build` directory
  under the operator's inference root. It mirrors the working build's
  `simpleharn.json` and `ModelConf` and holds a headless binary built from current
  HEAD; it is for operator manual tests only. Automatic card-window tests use
  `REPO/target/release/simpleharn` and never this directory.
- Build or refresh that directory when the only remaining task is the release task
  (so the operator gets a test window to catch bugs before release) and whenever the
  operator asks. The separate `simpleharn-test.service` and Desktop start/stop
  scripts run it; the exact-mirror ports are shared, so the live `simpleharn.service`
  must be stopped first.
- The latest release for the operator lives in `<inference-root>/SimpleHarn_latest`.
  The previous release stays in `<inference-root>/SimpleHarn_fallback`.
- After every build or release, sweep every other version and build-artifact directory
  under the inference root (old test builds and older release copies) once the new
  latest is verified; the designated persistent test directory is refreshed in place,
  not removed by the sweep.

The exact machine paths live in the handoff repo's `HANDOFF.md`.

## Conflict resolution

- Rebase a local branch onto `main`. Do not merge `main` into a local branch to hide a
  conflict.
- Never force-push shared work.
- If a conflict touches doctrine (`docs/architecture/DOCTRINE.md`), a decision ledger, or
  another ledger, stop and ask the operator.

## Stale worktree cleanup

- Check worktree age at each cycle start and at each release.
- Before you remove a worktree: run `git status` inside it, save any needed diff, and
  record its branch and commit.
- Remove it with `git worktree remove`, then run `git worktree prune`.
- Delete the branch only after you confirm the work is merged or explicitly dropped.
- Never delete a worktree without operator confirmation.
