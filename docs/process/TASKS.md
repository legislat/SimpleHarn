---
title: Task lifecycle and schema
owner: operator
status: active
audience: [agent, operator]
source_of_truth_for: [task lifecycle, task schema]
last_reviewed: 2026-12-21
review_trigger: behavior-change, release
---

# TASKS.md

Up: `docs/DOCS_README.md`. This file is the single home of the task lifecycle and schema. The
gate lives in `docs/process/VERIFICATION.md`. The review method lives in
`docs/process/REVIEW.md`. This file points to both and never repeats them.

## Lifecycle

```text
proposed -> ready -> in-progress -> review -> verification -> accepted -> documented -> archived
                      |                |
                      +-> blocked      +-> changes-requested
```

- proposed: the idea exists; scope or a needed decision is missing.
- ready: scope, acceptance criteria, dependencies, and an owner exist.
- in-progress: work runs. One active task per session.
- review: code is complete and waits for review.
- verification: fixes are applied; gate and acceptance evidence are collected.
- accepted: acceptance criteria are met, the gate passed, and docs are updated.
- documented: changelog, decision, and README entries are done where needed.
- archived: the task file moved to `handoff/archive/<date>/`.
- blocked: a named outside cause stops progress. Name the cause and its owner.
- changes-requested: review asked for fixes. Work returns to in-progress.

## Classes, priorities, readiness

The class is an execution constraint:

| Class | Meaning |
|---|---|
| S | cardless, decidable in-tree |
| R | needs a build plus a cardless run |
| C | needs an operator-freed card window |
| O | needs an operator ruling |

The priority is value:

- P0: release blocker or security problem.
- P1: current cycle.
- P2: next cycle.
- P3: backlog.

Do not use the class as a priority.

Readiness states:

| Readiness | Meaning |
|---|---|
| ready | the task may start |
| blocked | a named external cause stops it |
| needs-design | a design decision is missing |
| needs-operator | an operator ruling is missing |

## Task file

Create `handoff/tasks/<TASK-ID>.md` for any task that spans more than one session or needs
card work. Budget: 150 lines. Use this template:

```markdown
# TASK-<ID> - <short title>

| Field | Value |
|---|---|
| Class | S / R / C / O |
| Priority | P0 / P1 / P2 / P3 |
| Readiness | ready / blocked / needs-design / needs-operator |
| Owner | operator / agent-session-id |
| Created | YYYY-MM-DD |
| Last updated | YYYY-MM-DD |
| Branch / commit | ... |

## Goal

One paragraph. What changes for the user or system.

## Scope

Files/modules in scope.

## Non-goals

What this task explicitly does not do.

## Acceptance criteria

- [ ] Falsifiable criterion 1
- [ ] Falsifiable criterion 2
- [ ] Documentation updated
- [ ] Gate passed (link to evidence)

## Dependencies

- Blocks / blocked by:
- Required environment (cardless, card, operator ruling):

## Decisions

Links to DOCTRINE / DECISIONS / pending ruling. Do not copy text.

## Progress

### Done
### Remaining
### Failed approaches
### Blockers

## Files changed

List or diff reference.

## Evidence

Links to the dated evidence record (`evidence/<YYYY-MM-DD>-<slug>/` under the
private handoff root) and gate output.

## Next step

The exact command or action the next session should take first.
```

Template rules:

- Acceptance criteria must be falsifiable. A reviewer can disprove each one.
- Every code fix needs a falsifier test that fails on the pre-fix code.
- The Decisions section holds links only. Never copy ruling text.
- Write "none" in an empty required field. Do not delete the field. The Status row is
  optional: omit it when unset; if present, it must be a lifecycle enum value.
- The Next step names one exact first action for the next session.

## Schema grandfather list

`node scripts/check-tasks.mjs` validates the task-file template and queue rows in
`handoff/tasks/` and `handoff/PENDING_CHECKLIST.md`. For a task file it checks the
Class, Priority, Readiness, Owner, Created, Last updated, and Branch / commit table
rows; the Goal, Scope, Non-goals, Acceptance criteria, Dependencies, Decisions,
Progress (Done, Remaining, Failed approaches, Blockers), Files changed, Evidence, and
Next step sections; enum values; empty fields ("none"); the optional Status lifecycle
value (omit the row when unset; if present it must be a lifecycle enum value);
H1/file-ID consistency; and the 150-line budget.

`handoff/tasks/.schema-grandfathered` names legacy files that predate this schema.
The legacy list was frozen on 2026-11-10 by operator ruling: the legacy files keep
their historical field values. The stale entries for the 26 archived files were pruned
on 2026-12-20: 25 files sit under `archive/2026-11-25/` and `TASK-EVIDENCE-MATRIX.md`
sits under `archive/2026-12-08/`. The file also holds explicit `debt:<rule> <file>`
dispositions for pre-existing schema debt; each prints WARN and is not a skip entry.

- A new task file is never added to the legacy list. A file that is not listed is
  always validated, so the list cannot silently grow.
- To remove an entry: bring the file into schema conformance, then delete its line.
- The default run skips legacy listed files and warns about a listed file that now
  conforms. A stale legacy entry fails.
- `node scripts/check-tasks.mjs -Strict` ignores the legacy skip list and validates
  every task file. Explicit debt dispositions warn in default and strict runs.
- Queue checks run in both modes. An absent list skips nothing.

## Queue row

The queue index lives in `handoff/PENDING_CHECKLIST.md`. One row per task, one line:

```markdown
- [ ] TASK-<ID> - P<N> - [<class>] - <readiness> - <one-line goal> - owner: <who> - file: tasks/<ID>.md
```

A DONE row uses the compact shape:

```markdown
- [x] TASK-<ID> - DONE YYYY-MM-DD - <verdict token> - landed public|handoff <hash> - file: tasks/<ID>.md
```

The queue carries no test counts and no narratives; those live in the task file or in
evidence. A DONE row may name one landing commit hash and one verdict token
(PASS, FAIL, BLOCKED, ACCEPTED, RULED, DEFERRED, RETIRED, or SUPERSEDED), so the row
still points at its landing. Use `PASS` only when gate evidence records a command that
ran, exited 0, and printed counts (`docs/process/VERIFICATION.md`, "Result vocabulary").
Use `ACCEPTED` or `RULED` for a task closed by acceptance or an operator ruling without
a gate run. The class and readiness fields are required on a row while the task is open.
A row is at most 500 characters.

`check-tasks` checks the measurable part:

- row length, duplicate task IDs and duplicate file pointers;
- the open-row prefix and readiness/class consistency with the task file;
- plain and backticked landing commit-hash counting on a DONE row (only `landed
  public|handoff` tokens count; at most one hash; task IDs and file pointers are not
  hashes);
- the compact DONE grammar, which rejects count and narrative tokens;
- DONE-row retention age on the UTC date and queue/task-file consistency;
- a DONE queue row conflicts with task Readiness other than `ready` (`done-readiness`);
- optional Status lifecycle consistency with the DONE/open queue state (`none` is not a
  Status enum value; omit an unset Status row).

A DONE row stays in the queue index for at most 2 days (operator rule,
2026-11-26). Older DONE rows move to `handoff/archive/CHECKLIST_ARCHIVE.md`
when spotted or during maintenance, with the row text unchanged.

## Definition of Ready

A task may start only when all of these hold:

- the goal fits one paragraph;
- scope and non-goals are named;
- every acceptance criterion is falsifiable;
- dependencies are resolved or named;
- the execution class is known;
- a decision exists for every open design fork.

Otherwise set readiness to needs-design or needs-operator.

## Definition of Done

A task is done only when all of these hold:

- every acceptance criterion is checked;
- the cardless gate passed with dated evidence (`docs/process/VERIFICATION.md`);
- the card legs the task needs passed in a freed window, or are named as blocked;
- affected docs were updated in the same change, or a note says why none is affected;
- review findings are closed by named commits or accepted by named rulings
  (`docs/process/REVIEW.md`);
- the task file and the queue row are current;
- evidence is linked;
- no unrelated change remains uncommitted.

## External contributor path

External work starts from a GitHub issue or pull request, not from this page's
queue. `handoff/PENDING_CHECKLIST.md` and `handoff/tasks/` live in the private
handoff repository and are absent from a public clone, so external tasks do not
use that queue. The maintainer creates the task file and queue row when the work
needs one.
The walkthrough below is for operator and agent sessions on the operator's
machine.

## First task walkthrough

Use this walkthrough for your first task. It teaches the lifecycle by using it.

1. Pick a small P3 documentation fix from `handoff/PENDING_CHECKLIST.md`.
2. Copy the task template into `handoff/tasks/<TASK-ID>.md`. Fill every field. Set
   readiness to `ready`.
3. Add the one-line queue row to `handoff/PENDING_CHECKLIST.md`.
4. Read the required documents from the reading matrix in `AGENTS.md` Section 5.
5. Make the smallest change that meets the acceptance criteria. Do not touch unrelated
   files.
6. Run the cardless gate from `docs/process/VERIFICATION.md`. Record the dated evidence.
7. Ask for a subagent review. Use the template below. The author does not review their
   own work.
8. Fix every review finding by a named commit or an accepted ruling. Update the task file.
9. Check every acceptance criterion and the Definition of Done above.
10. Move the task file to `handoff/archive/<YYYY-MM-DD>/` after the release that contains
    it ships. Update the queue row.

## Subagent brief template

A brief fits on one screen plus links. It does not paste the full decision ledger or the
doctrine card. Use this shape:

````markdown
# Subagent brief: <TASK-ID> - <title>

## Scope
<Files and modules in scope. State what not to touch.>

## Reading matrix
- `AGENTS.md` Section 5 row for this task type.
- `docs/architecture/DOCTRINE.md` (the card, not the full ledger).
- Relevant decision rows: <IDs and links>.
- Task file: `handoff/tasks/<TASK-ID>.md`.

## Evidence format
<The command to run and the evidence path. Name the falsifier.>

## Conflict rule
Follow the conflict rules in `AGENTS.md` Section 3. On a conflict, stop, record it, and
ask the operator. Never guess.
````

The brief links to `docs/process/HANDOFF.md`; it does not copy the protocol.

## Findings and tasks

- A review finding lives in `handoff/FINDINGS-OPEN.md`, one row per finding.
- A finding that needs multi-session work gets a task. The task and the finding cite each
  other by ID.
- A finding closes by a named commit or a named operator ruling. Nothing else closes it.
- An accepted risk needs a named ruling and a permanent row. Acceptance does not delete
  the item.
- A finding that one session fixes and reviews does not need its own task.

## Archive

- A closed task stays in place until the release that contains it ships.
- After that release, move the task file to `handoff/archive/<YYYY-MM-DD>/`.
- Evidence is retained beside its task. Compression needs operator approval.

## Working rules

Ownership and subagent limits follow `AGENTS.md` Section 4. One active task per session.
The owning session writes the queue row and the handoff snapshot. Other sessions write
only their own task file.
