// Falsifier tests for scripts/check-tasks.mjs (TASK-CHECK-TASKS-01).
// Plain Node ESM: exit 0 on PASS, 1 on any failure. Each case builds a throwaway
// handoff fixture under a temp directory and runs the checker through
// SIMPLEHARN_HANDOFF. No secrets, live services, models, ports, or card calls.

import { mkdtempSync, mkdirSync, writeFileSync, cpSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";
import assert from "node:assert/strict";

const here = dirname(fileURLToPath(import.meta.url));
const checker = join(here, "check-tasks.mjs");
const libDir = join(here, "lib");

function todayUtc() {
  return new Date().toISOString().slice(0, 10);
}

function dateOffset(days) {
  const d = new Date(`${todayUtc()}T00:00:00Z`);
  d.setUTCDate(d.getUTCDate() + days);
  return d.toISOString().slice(0, 10);
}

function taskText(options = {}) {
  const id = options.id ?? "TASK-FIX-1";
  const cls = options.cls ?? "S";
  const priority = options.priority ?? "P1";
  const readiness = options.readiness ?? "ready";
  const decisions = options.decisions ?? "none.";
  const progressFailed = options.progressFailed ?? true;
  const extraRows = options.extraRows ?? "";
  const failed = progressFailed ? "\n### Failed approaches\nnone.\n" : "";
  return `# ${id} - fixture task

| Field | Value |
|---|---|
| Class | ${cls} |
| Priority | ${priority} |
| Readiness | ${readiness} |
| Owner | agent-session-id |
| Created | ${todayUtc()} |
| Last updated | ${todayUtc()} |
| Branch / commit | none |
${extraRows}## Goal

Fixture goal.

## Scope

Fixture scope.

## Non-goals

none.

## Acceptance criteria

- [ ] Fixture criterion.

## Dependencies

none.

## Decisions

${decisions}

## Progress

### Done

none.

### Remaining

none.
${failed}
### Blockers

none.

## Files changed

none.

## Evidence

none.

## Next step

none.
`;
}

function doneRow(id, options = {}) {
  const date = options.date ?? todayUtc();
  const verdict = options.verdict ?? "PASS";
  const landing = options.landing ?? "landed public abcdef1";
  const file = options.file ?? `file: tasks/${id}.md`;
  return `- [x] ${id} - DONE ${date} - ${verdict} - ${landing} - ${file}`;
}

function openRow(id, options = {}) {
  const cls = options.cls ?? "S";
  const priority = options.priority ?? "P1";
  const readiness = options.readiness ?? "ready";
  const goal = options.goal ?? "fixture goal";
  const file = options.file ?? `file: tasks/${id}.md`;
  return `- [ ] ${id} - ${priority} - [${cls}] - ${readiness} - ${goal} - owner: agent-session-id - ${file}`;
}

function fixture(options = {}) {
  const dir = mkdtempSync(join(tmpdir(), "tasks-check-"));
  const handoff = join(dir, "handoff");
  const tasksDir = join(handoff, "tasks");
  mkdirSync(tasksDir, { recursive: true });
  const tasks = options.tasks ?? { "TASK-FIX-1.md": taskText({ id: "TASK-FIX-1" }) };
  for (const [name, text] of Object.entries(tasks)) {
    writeFileSync(join(tasksDir, name), text);
  }
  if (options.queue !== null) {
    const queue = options.queue ?? `${doneRow("TASK-FIX-1")}\n`;
    writeFileSync(join(handoff, "PENDING_CHECKLIST.md"), `# fixture queue\n\n${queue}`);
  }
  if (options.grandfather !== undefined) {
    writeFileSync(join(tasksDir, ".schema-grandfathered"), options.grandfather);
  }
  return { dir, handoff, tasksDir };
}

function run(args, handoff) {
  const env = { ...process.env };
  if (handoff === null) delete env.SIMPLEHARN_HANDOFF;
  else env.SIMPLEHARN_HANDOFF = handoff;
  return spawnSync(process.execPath, [checker, ...args], { encoding: "utf8", env });
}

function out(result) {
  return `${result.stdout || ""}${result.stderr || ""}`;
}

const tempDirs = new Set();
function withFixture(body, options = {}) {
  const fx = fixture(options);
  tempDirs.add(fx.dir);
  try {
    body(fx);
  } finally {
    rmSync(fx.dir, { recursive: true, force: true });
    tempDirs.delete(fx.dir);
  }
}

let failed = 0;
function test(name, body) {
  try {
    body();
    console.log(`PASS ${name}`);
  } catch (error) {
    failed += 1;
    console.log(`FAIL ${name}: ${error.message}`);
  }
}

try {
  test("clean fixture passes default and strict", () => {
    withFixture((fx) => {
      const def = run([], fx.handoff);
      assert.equal(def.status, 0, out(def));
      assert.match(out(def), /check-tasks: PASS/);
      const strict = run(["-Strict"], fx.handoff);
      assert.equal(strict.status, 0, out(strict));
      assert.match(out(strict), /check-tasks: PASS.*strict/);
    });
  });

  test("DONE hash count rejects plain and backticked multiple hashes; one backticked passes", () => {
    withFixture((fx) => {
      const queue = `${doneRow("TASK-FIX-1", { landing: "landed public abcdef1 - landed handoff abcdef2" })}\n`;
      writeFileSync(join(fx.handoff, "PENDING_CHECKLIST.md"), queue);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /more than one commit hash/);
    });
    withFixture((fx) => {
      const queue = `- [x] TASK-FIX-1 - DONE ${todayUtc()} - PASS - landed public \`abcdef1\` \`abcdef2\` - file: tasks/TASK-FIX-1.md\n`;
      writeFileSync(join(fx.handoff, "PENDING_CHECKLIST.md"), queue);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /more than one commit hash/);
    });
    withFixture((fx) => {
      const queue = `- [x] TASK-FIX-1 - DONE ${todayUtc()} - PASS - landed public \`abcdef1\` - file: tasks/TASK-FIX-1.md\n`;
      writeFileSync(join(fx.handoff, "PENDING_CHECKLIST.md"), queue);
      const res = run(["-Strict"], fx.handoff);
      assert.equal(res.status, 0, out(res));
    });
  });

  test("hex-like task ID and file pointer are not counted as commit hashes", () => {
    const id = "TASK-DEADBEEF";
    const queue = `- [x] ${id} - DONE ${todayUtc()} - PASS - file: tasks/${id}.md\n`;
    withFixture((fx) => {
      const res = run(["-Strict"], fx.handoff);
      assert.equal(res.status, 0, out(res));
      assert.match(out(res), /check-tasks: PASS/);
    }, { tasks: { [`${id}.md`]: taskText({ id }) }, queue });
  });

  test("DONE count heuristic and narrative rejection", () => {
    withFixture((fx) => {
      const queue = `${doneRow("TASK-FIX-1", { landing: "gate PASS 12/12 - landed public abcdef1" })}\n`;
      writeFileSync(join(fx.handoff, "PENDING_CHECKLIST.md"), queue);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /count heuristic/);
    });
    withFixture((fx) => {
      const queue = `${doneRow("TASK-FIX-1", { landing: "review REV-1 closed; landed public abcdef1" })}\n`;
      writeFileSync(join(fx.handoff, "PENDING_CHECKLIST.md"), queue);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /narrative/);
    });
  });

  test("duplicate queue rows and duplicate file pointers fail", () => {
    withFixture((fx) => {
      const queue = `${openRow("TASK-FIX-1")}\n${openRow("TASK-FIX-1", { goal: "second goal" })}\n`;
      writeFileSync(join(fx.handoff, "PENDING_CHECKLIST.md"), queue);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /duplicate queue row/);
    });
    const tasks = {
      "TASK-FIX-1.md": taskText({ id: "TASK-FIX-1" }),
      "TASK-FIX-2.md": taskText({ id: "TASK-FIX-2" }),
    };
    const queue = `${openRow("TASK-FIX-1")}\n${openRow("TASK-FIX-2", { file: "file: tasks/TASK-FIX-1.md" })}\n`;
    withFixture((fx) => {
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /duplicate queue file pointer tasks\/TASK-FIX-1\.md/);
    }, { tasks, queue });
  });

  test("open row prefix shape and readiness/class consistency", () => {
    withFixture((fx) => {
      const queue = `- [ ] TASK-FIX-1 - ready - no prefix - owner: agent-session-id - file: tasks/TASK-FIX-1.md\n`;
      writeFileSync(join(fx.handoff, "PENDING_CHECKLIST.md"), queue);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /open row lacks the required prefix/);
    });
    withFixture((fx) => {
      const queue = `${openRow("TASK-FIX-1", { readiness: "blocked" })}\n`;
      writeFileSync(join(fx.handoff, "PENDING_CHECKLIST.md"), queue);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /open queue row readiness "blocked" does not match task Readiness "ready"/);
    });
    withFixture((fx) => {
      const queue = `${openRow("TASK-FIX-1", { cls: "R" })}\n`;
      writeFileSync(join(fx.handoff, "PENDING_CHECKLIST.md"), queue);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /open queue row class \[R\] does not match task Class "S"/);
    });
  });

  test("500-character row cap fails", () => {
    withFixture((fx) => {
      const goal = "x".repeat(520);
      const queue = `${openRow("TASK-FIX-1", { goal })}\n`;
      writeFileSync(join(fx.handoff, "PENDING_CHECKLIST.md"), queue);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /row longer than 500 characters/);
    });
  });

  test("readiness, Status and lifecycle consistency fail", () => {
    withFixture((fx) => {
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), taskText({ id: "TASK-FIX-1", readiness: "paused" }));
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /Readiness has invalid value "paused"/);
    });
    withFixture((fx) => {
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), taskText({ id: "TASK-FIX-1", extraRows: "| Status | nonsense |\n" }));
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /Status has invalid value "nonsense"/);
    });
    withFixture((fx) => {
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), taskText({ id: "TASK-FIX-1", extraRows: "| Status | |\n" }));
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /empty optional Status row \(omit the row if unset\)/);
    });
    withFixture((fx) => {
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), taskText({ id: "TASK-FIX-1", extraRows: "| Status | none |\n" }));
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /Status has invalid value "none"/);
    });
    withFixture((fx) => {
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), taskText({ id: "TASK-FIX-1", extraRows: "| Status | accepted |\n" }));
      const queue = `${openRow("TASK-FIX-1")}\n`;
      writeFileSync(join(fx.handoff, "PENDING_CHECKLIST.md"), queue);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /Status "accepted" conflicts with open queue row/);
    });
    withFixture((fx) => {
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), taskText({ id: "TASK-FIX-1", extraRows: "| Status | ready |\n" }));
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /Status "ready" conflicts with DONE queue row/);
    });
    withFixture((fx) => {
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), taskText({ id: "TASK-FIX-1", readiness: "needs-operator" }));
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /Readiness "needs-operator" conflicts with DONE queue row/);
    });
  });

  test("150-line budget fails and a debt disposition reports a warning but passes strict", () => {
    withFixture((fx) => {
      const longText = `${taskText({ id: "TASK-FIX-1" })}${"\n".repeat(120)}`;
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), longText);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /exceeds its 150-line budget/);
    });
    withFixture((fx) => {
      const longText = `${taskText({ id: "TASK-FIX-1" })}${"\n".repeat(120)}`;
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), longText);
      writeFileSync(join(fx.tasksDir, ".schema-grandfathered"), "debt:budget TASK-FIX-1.md\n");
      const res = run(["-Strict"], fx.handoff);
      assert.equal(res.status, 0, out(res));
      assert.match(out(res), /dispositioned debt budget/);
      assert.match(out(res), /check-tasks: PASS/);
    });
  });

  test("grandfather legacy skip default-only, conforming warning, and stale entry failure", () => {
    withFixture((fx) => {
      const bad = taskText({ id: "TASK-FIX-1", readiness: "paused" });
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), bad);
      writeFileSync(join(fx.tasksDir, ".schema-grandfathered"), "TASK-FIX-1.md\n");
      const def = run([], fx.handoff);
      assert.equal(def.status, 0, out(def));
      assert.match(out(def), /check-tasks: PASS.*grandfathered/);
      const strict = run(["-Strict"], fx.handoff);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /Readiness has invalid value/);
    });
    withFixture((fx) => {
      writeFileSync(join(fx.tasksDir, ".schema-grandfathered"), "TASK-FIX-1.md\n");
      const def = run([], fx.handoff);
      assert.equal(def.status, 0, out(def));
      assert.match(out(def), /listed in \.schema-grandfathered but conforms/);
      const strict = run(["-Strict"], fx.handoff);
      assert.equal(strict.status, 0, out(strict));
    });
    withFixture((fx) => {
      writeFileSync(join(fx.tasksDir, ".schema-grandfathered"), "TASK-MISSING.md\n");
      const def = run([], fx.handoff);
      assert.notEqual(def.status, 0, out(def));
      assert.match(out(def), /stale legacy entry "TASK-MISSING\.md"/);
      const strict = run(["-Strict"], fx.handoff);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /stale legacy entry/);
    });
  });

  test("malformed, duplicate and unmatched debt dispositions are reported", () => {
    withFixture((fx) => {
      writeFileSync(join(fx.tasksDir, ".schema-grandfathered"), "debt:budget\n");
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /malformed debt disposition/);
    });
    withFixture((fx) => {
      writeFileSync(join(fx.tasksDir, ".schema-grandfathered"),
        "debt:budget TASK-FIX-1.md\ndebt:budget TASK-FIX-1.md\n");
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /duplicate debt disposition budget:TASK-FIX-1\.md/);
    });
    withFixture((fx) => {
      writeFileSync(join(fx.tasksDir, ".schema-grandfathered"), "debt:budget TASK-FIX-1.md\n");
      const res = run(["-Strict"], fx.handoff);
      assert.equal(res.status, 0, out(res));
      assert.match(out(res), /debt disposition budget:TASK-FIX-1\.md matched no violation/);
    });
  });

  test("template fields, Decisions/none and Progress checks fail", () => {
    withFixture((fx) => {
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), taskText({ id: "TASK-FIX-1", decisions: "" }));
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /empty field: Decisions/);
    });
    withFixture((fx) => {
      const text = taskText({ id: "TASK-FIX-1" }).replace(/## Decisions[\s\S]*?(?=## Progress)/, "");
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), text);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /missing field: Decisions/);
    });
    withFixture((fx) => {
      const text = taskText({ id: "TASK-FIX-1" }).replace("| Owner | agent-session-id |", "| Owner | |");
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), text);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /empty field: Owner/);
    });
    withFixture((fx) => {
      const text = taskText({ id: "TASK-FIX-1" }).replace("| Created |", "| Missing row |");
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), text);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /missing field: Created/);
    });
    withFixture((fx) => {
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), taskText({ id: "TASK-FIX-1", progressFailed: false }));
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /missing progress section: Failed approaches/);
    });
    withFixture((fx) => {
      const text = taskText({ id: "TASK-FIX-1" }).replace("| Created | " + todayUtc() + " |", "| Created | 2026-99-99 |");
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), text);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /Created must be a YYYY-MM-DD date/);
    });
  });

  test("task H1/file ID and queue/task file consistency fail", () => {
    withFixture((fx) => {
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), taskText({ id: "TASK-OTHER" }));
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /does not match file name/);
    });
    withFixture((fx) => {
      const queue = `${openRow("TASK-FIX-1", { file: "file: tasks/TASK-MISSING.md" })}\n`;
      writeFileSync(join(fx.handoff, "PENDING_CHECKLIST.md"), queue);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /queue row names missing task file/);
    });
    withFixture((fx) => {
      const tasks = {
        "TASK-FIX-1.md": taskText({ id: "TASK-FIX-1" }),
        "TASK-FIX-2.md": taskText({ id: "TASK-FIX-2" }),
      };
      writeFileSync(join(fx.tasksDir, "TASK-FIX-1.md"), tasks["TASK-FIX-1.md"]);
      writeFileSync(join(fx.tasksDir, "TASK-FIX-2.md"), tasks["TASK-FIX-2.md"]);
      const queue = `${openRow("TASK-FIX-1", { file: "file: tasks/TASK-FIX-2.md" })}\n`;
      writeFileSync(join(fx.handoff, "PENDING_CHECKLIST.md"), queue);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /does not match its task ID/);
    });
  });

  test("DONE retention age scan rejects old rows and accepts the two-day boundary", () => {
    withFixture((fx) => {
      writeFileSync(join(fx.handoff, "PENDING_CHECKLIST.md"),
        `${doneRow("TASK-FIX-1", { date: dateOffset(-3) })}\n`);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /older than 2 days/);
    });
    withFixture((fx) => {
      writeFileSync(join(fx.handoff, "PENDING_CHECKLIST.md"),
        `${doneRow("TASK-FIX-1", { date: dateOffset(-2) })}\n`);
      const res = run(["-Strict"], fx.handoff);
      assert.equal(res.status, 0, out(res));
    });
    withFixture((fx) => {
      writeFileSync(join(fx.handoff, "PENDING_CHECKLIST.md"),
        `${doneRow("TASK-FIX-1", { date: "2020-01-01" })}\n`);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /older than 2 days/);
    });
    withFixture((fx) => {
      writeFileSync(join(fx.handoff, "PENDING_CHECKLIST.md"),
        `${doneRow("TASK-FIX-1", { date: dateOffset(1) })}\n`);
      const res = run(["-Strict"], fx.handoff);
      assert.notEqual(res.status, 0, out(res));
      assert.match(out(res), /is in the future/);
    });
  });

  test("clean public clone skips cleanly even in strict mode", () => {
    const dir = mkdtempSync(join(tmpdir(), "tasks-public-"));
    tempDirs.add(dir);
    try {
      const repo = join(dir, "repo");
      mkdirSync(join(repo, "scripts"), { recursive: true });
      cpSync(checker, join(repo, "scripts", "check-tasks.mjs"));
      cpSync(libDir, join(repo, "scripts", "lib"), { recursive: true });
      const res = spawnSync(process.execPath, [join(repo, "scripts", "check-tasks.mjs"), "-Strict"], {
        encoding: "utf8",
        env: { ...process.env, SIMPLEHARN_HANDOFF: "" },
      });
      assert.equal(res.status, 0, out(res));
      assert.match(out(res), /check-tasks: SKIP/);
      assert.doesNotMatch(out(res), /FAIL/);
    } finally {
      rmSync(dir, { recursive: true, force: true });
      tempDirs.delete(dir);
    }
  });
} finally {
  for (const dir of tempDirs) rmSync(dir, { recursive: true, force: true });
}

if (failed > 0) {
  console.log(`CHECK TASKS TEST FAIL (${failed})`);
  process.exit(1);
}
console.log("CHECK TASKS TEST PASS");
