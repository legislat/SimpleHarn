---
title: Operator rulings of 2026-12-08 - landing record
owner: operator
status: historical
audience: [maintainer, reviewer]
source_of_truth_for: [2026-12-08 errata, gate-tier and preflight ruling landing runs]
last_reviewed: 2026-12-08
review_trigger: on-edit
---

# Rulings of 2026-12-08 - landing record

Three operator rulings landed on 2026-12-08, issued after the full changelog
audit of the commit history (2026-10-24 through 2026-12-08):

1. Errata policy. The changelog header states it: one marked post-release
   blockquote is the only allowed divergence between a GitHub release body and
   its entry, and an entry damaged by a later retro-edit receives an appended
   erratum line, forward-only. First application: the v1.2.0 environment-names
   line, restored to truth by erratum instead of rewrite.
2. Cardless gate tiers. `docs/process/VERIFICATION.md` now carries the tier
   rule: a fast tier per commit, the full gate at every batch tip and at the
   release commit; CI unchanged.
3. Cardless preflight before a card window. The release process in
   `docs/process/GIT_WORKFLOW.md` gained step 8: the preflight record must be
   green in the release evidence directory before the operator card window is
   requested.

Run of record (Linux, docs-only diff; a docs subset, not the full cardless
gate): `webui_dom_test.mjs`, `check-docs.mjs`, `check-instructions.mjs`,
`check-comments.mjs -Fail`, `check-test-paths.mjs`, `check-engine-knobs.mjs`,
`check-release-sums.test.mjs`, `check-doc-facts.mjs`, `check-onboarding.mjs`,
`cargo fmt --check` - all exit 0 on the batch tip. The tray-feature legs and
the PowerShell release legs run with the operating system they ship on: the
official full gate runs at the batch tip in the Windows session and again at
the v1.6.1 release commit.
