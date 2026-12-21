// Task and queue checker for the private handoff repository. Node, no external
// dependencies. Schema: docs/process/TASKS.md. The handoff root is resolved by
// scripts/lib/handoff-root.mjs. An absent root skips cleanly (public clone).
//
// Task files: template table rows, section headings, enum values, optional
// Status lifecycle, Decisions/none fields, the 150-line budget, and H1/file-ID
// consistency. Queue rows: 500-character cap, open-row prefix and task-file
// consistency, duplicate rows/files, plain+backticked DONE hash count, compact
// DONE grammar (no narrative/counts), landing-hash count, and the 2-day DONE
// retention scan in UTC. Grandfather file: legacy skip entries are default-only; stale
// entries fail; explicit debt:<rule> <file> dispositions warn but do not fail strict.
// -Strict validates every task file, ignores legacy skips, and still reports dispositions.

import { readFileSync, readdirSync, existsSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { handoffRoot } from "./lib/handoff-root.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = resolve(HERE, "..");
const HANDOFF = handoffRoot(ROOT);
if (!HANDOFF) {
  console.log("check-tasks: SKIP - handoff root not found (set SIMPLEHARN_HANDOFF or clone the private repo beside this one)");
  process.exit(0);
}
const TASK_DIR = join(HANDOFF, "tasks");
const STRICT = process.argv.slice(2).includes("-Strict");

const TABLE_FIELDS = ["Class", "Priority", "Readiness", "Owner", "Created",
  "Last updated", "Branch / commit"];
const TEXT_FIELDS = ["Goal", "Scope", "Non-goals", "Acceptance criteria",
  "Dependencies", "Decisions", "Progress", "Files changed", "Evidence", "Next step"];
const PROGRESS_FIELDS = ["Done", "Remaining", "Failed approaches", "Blockers"];
const CLASS_VALUES = ["S", "R", "C", "O"];
const PRIORITY_VALUES = ["P0", "P1", "P2", "P3"];
const READINESS_VALUES = ["ready", "blocked", "needs-design", "needs-operator"];
const STATUS_VALUES = ["proposed", "ready", "in-progress", "review", "verification",
  "accepted", "documented", "archived", "blocked", "changes-requested"];
const TERMINAL_STATUSES = new Set(["accepted", "documented", "archived"]);
const VERDICT_TOKENS = new Set(["PASS", "FAIL", "BLOCKED", "ACCEPTED", "RULED",
  "DEFERRED", "RETIRED", "SUPERSEDED"]);
const MAX_ROW_LENGTH = 500;
const TASK_BUDGET = 150;
const DONE_RETENTION_DAYS = 2;
const DAY_MS = 24 * 60 * 60 * 1000;
const COUNT_PATTERNS = [
  /(?<![A-Za-z0-9_/-])(?:PASS|FAIL|BLOCKED|SKIP)\s+\d+(?:\s*\/\s*\d+)?\b/i,
  /(?<![A-Za-z0-9_/-])\d+\s*\/\s*\d+\b/,
  /(?<![A-Za-z0-9_/-])\d+\s*(?:->|→)\s*\d+\b/,
  /(?<![A-Za-z0-9_/-])\d+\s+(?:tests?|passed|failed|closed|migrated|rows?|docs?|files?|commits?|legs?|attempts?|items?|rules?|ids?|gates?|warnings?|errors?)\b/i,
];

if (!existsSync(TASK_DIR)) {
  console.log(`check-tasks: ${TASK_DIR} does not exist; no task files to check`);
  process.exit(0);
}
const names = readdirSync(TASK_DIR).filter((n) => n.endsWith(".md")).sort();
if (names.length === 0) {
  console.log(`check-tasks: ${TASK_DIR} is empty; no task files to check`);
  process.exit(0);
}

const failures = [];
const warnings = [];
const matchedDebts = new Set();

// Legacy task-file entries skip validation in the default run. debt:<rule>
// <file> lines are explicit dispositions reported as warnings in both modes.
const GRANDFATHER_FILE = join(TASK_DIR, ".schema-grandfathered");
const legacyEntries = [];
const debtDispositions = new Map();
let frozenDate = null;
if (existsSync(GRANDFATHER_FILE)) {
  readFileSync(GRANDFATHER_FILE, "utf8").split(/\r?\n/).forEach((raw, i) => {
    const line = raw.trim();
    if (line === "") return;
    if (line.startsWith("#")) {
      const m = line.match(/frozen\s+(\d{4}-\d{2}-\d{2})/i);
      if (m && !frozenDate) frozenDate = m[1];
      return;
    }
    if (line.startsWith("debt:")) {
      const m = line.match(/^debt:([A-Za-z0-9_-]+)\s+(\S+)$/);
      if (!m) {
        failures.push(`tasks/.schema-grandfathered:${i + 1}: malformed debt disposition "${line}"`);
        return;
      }
      const key = `${m[1]}:${m[2]}`;
      if (debtDispositions.has(key)) {
        failures.push(`tasks/.schema-grandfathered:${i + 1}: duplicate debt disposition ${key}`);
        return;
      }
      debtDispositions.set(key, { line: i + 1 });
      return;
    }
    legacyEntries.push({ name: line, line: i + 1 });
  });
}
const grandfathered = new Set(legacyEntries.map((e) => e.name));

function recordFailure(fileRel, line, message, rule) {
  const base = fileRel.startsWith("tasks/") ? fileRel.slice("tasks/".length) : null;
  const key = base && rule ? `${rule}:${base}` : null;
  if (key && debtDispositions.has(key)) {
    matchedDebts.add(key);
    warnings.push(`check-tasks: WARN ${fileRel}:${line}: ${message} (dispositioned debt ${rule})`);
    return;
  }
  failures.push(`${fileRel}:${line}: ${message}`);
}

function tableValue(lines, field) {
  for (let i = 0; i < lines.length; i++) {
    const m = lines[i].match(/^\|\s*([^|]+?)\s*\|\s*([^|]*?)\s*\|/);
    if (m && m[1].toLowerCase() === field.toLowerCase()) {
      return { value: m[2], n: i + 1 };
    }
  }
  return null;
}

function headingIndex(lines, field) {
  const re = new RegExp(`^#{2,6}\\s+${field.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}(\\s|$)`, "i");
  const i = lines.findIndex((l) => re.test(l));
  return i < 0 ? -1 : i;
}

function sectionBody(lines, headingIdx) {
  const body = [];
  for (let i = headingIdx + 1; i < lines.length; i++) {
    if (/^#{1,6}\s/.test(lines[i])) break;
    body.push(lines[i]);
  }
  return body.join("\n").trim();
}

function validDate(value) {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(value)) return false;
  const parsed = new Date(`${value}T00:00:00Z`);
  return !Number.isNaN(parsed.getTime()) && parsed.toISOString().slice(0, 10) === value;
}

function progressRule(sub) {
  return `template-progress-${sub.toLowerCase().replace(/\s+/g, "-")}`;
}

function checkEnum(fail, entry, field, value, allowed, rule) {
  if (value.includes("/")) {
    fail(entry.n, `${field} is an unfilled template placeholder: "${value}"`, rule);
    return;
  }
  if (!allowed.some((a) => a.toLowerCase() === value.toLowerCase())) {
    fail(entry.n, `${field} has invalid value "${value}" (allowed: ${allowed.join(", ")})`, rule);
  }
}

function checkFile(name, queueRow) {
  const violations = [];
  const fail = (line, message, rule) => violations.push({ line, message, rule });
  const lines = readFileSync(join(TASK_DIR, name), "utf8").split(/\r?\n/);
  let lineCount = lines.length;
  if (lineCount > 0 && lines[lineCount - 1] === "") lineCount -= 1;

  if (lineCount > TASK_BUDGET) {
    fail(1, `file exceeds its ${TASK_BUDGET}-line budget (${lineCount} lines)`, "budget");
  }

  const h1Index = lines.findIndex((l) => /^#\s+\S/.test(l));
  if (h1Index < 0) {
    fail(1, "no H1 found", "template-h1");
  } else if (!/^#\s+TASK-/.test(lines[h1Index])) {
    fail(h1Index + 1, `H1 must begin "# TASK-": ${lines[h1Index]}`, "template-h1");
  } else {
    const idMatch = lines[h1Index].match(/^#\s+(TASK-[A-Za-z0-9._-]+)\b/);
    const stem = name.replace(/\.md$/, "");
    if (idMatch && idMatch[1] !== stem) {
      fail(h1Index + 1, `H1 task ID ${idMatch[1]} does not match file name ${stem}`, "consistency");
    }
  }

  const values = {};
  for (const field of TABLE_FIELDS) {
    const entry = tableValue(lines, field);
    if (!entry) {
      fail(1, `missing field: ${field}`, "template-field");
      continue;
    }
    values[field] = entry.value;
    if (entry.value === "") {
      fail(entry.n, `empty field: ${field} (write "none" if empty)`, "template-none");
      continue;
    }
    if (field === "Class") checkEnum(fail, entry, field, entry.value, CLASS_VALUES, "template-enum");
    if (field === "Priority") checkEnum(fail, entry, field, entry.value, PRIORITY_VALUES, "template-enum");
    if (field === "Readiness") checkEnum(fail, entry, field, entry.value, READINESS_VALUES, "template-enum");
    if (field === "Owner" && entry.value.includes("/")) {
      fail(entry.n, `Owner is an unfilled template placeholder: "${entry.value}"`, "template-owner");
    }
    if (field === "Created" || field === "Last updated") {
      if (!validDate(entry.value)) {
        fail(entry.n, `${field} must be a YYYY-MM-DD date: "${entry.value}"`, "template-date");
      }
    }
    if (field === "Branch / commit" && entry.value.trim() === "...") {
      fail(entry.n, "Branch / commit is an unfilled template placeholder", "template-branch");
    }
  }

  const statusEntry = tableValue(lines, "Status");
  let status = null;
  if (statusEntry) {
    if (statusEntry.value === "") {
      fail(statusEntry.n, "empty optional Status row (omit the row if unset)", "template-none");
    } else {
      checkEnum(fail, statusEntry, "Status", statusEntry.value, STATUS_VALUES, "status-enum");
      status = statusEntry.value.toLowerCase();
    }
  }

  for (const field of TEXT_FIELDS) {
    const idx = headingIndex(lines, field);
    if (idx < 0) {
      fail(1, `missing field: ${field}`, "template-field");
      continue;
    }
    if (field !== "Progress" && sectionBody(lines, idx) === "") {
      fail(idx + 1, `empty field: ${field} (write "none" if empty)`,
        field === "Decisions" ? "decisions-none" : "template-none");
    }
  }

  for (const sub of PROGRESS_FIELDS) {
    const idx = headingIndex(lines, sub);
    const rule = progressRule(sub);
    if (idx < 0) {
      fail(1, `missing progress section: ${sub}`, rule);
      continue;
    }
    if (sectionBody(lines, idx) === "") {
      fail(idx + 1, `empty progress section: ${sub} (write "none" if empty)`, "template-none");
    }
  }

  if (queueRow) {
    const readiness = values.Readiness || "";
    const cls = values.Class || "";
    if (!queueRow.done && queueRow.readiness && readiness &&
        queueRow.readiness.toLowerCase() !== readiness.toLowerCase()) {
      fail(1, `open queue row readiness "${queueRow.readiness}" does not match task Readiness "${readiness}"`, "queue-readiness");
    }
    if (!queueRow.done && queueRow.cls && cls &&
        queueRow.cls.toUpperCase() !== cls.toUpperCase()) {
      fail(1, `open queue row class [${queueRow.cls}] does not match task Class "${cls}"`, "queue-class");
    }
    if (queueRow.done && readiness && readiness.toLowerCase() !== "ready") {
      fail(1, `Readiness "${readiness}" conflicts with DONE queue row (line ${queueRow.line})`, "done-readiness");
    }
    if (status && STATUS_VALUES.includes(status)) {
      if (TERMINAL_STATUSES.has(status) && !queueRow.done) {
        fail(statusEntry.n, `Status "${statusEntry.value}" conflicts with open queue row (line ${queueRow.line})`, "lifecycle");
      } else if (!TERMINAL_STATUSES.has(status) && queueRow.done) {
        fail(statusEntry.n, `Status "${statusEntry.value}" conflicts with DONE queue row (line ${queueRow.line})`, "lifecycle");
      }
    }
  }

  return violations;
}

function countCommitHashes(line) {
  const normalized = line.replace(/`/g, "");
  const hashes = [];
  for (const token of normalized.split(" - ")) {
    // Only landed tokens name commits; task IDs and file pointers are not hashes.
    const m = token.match(/^landed\s+(?:public|handoff)\s+(.*)$/i);
    if (!m) continue;
    const found = m[1].match(/(?<![0-9A-Za-z_-])[0-9a-f]{7,40}(?![0-9A-Za-z_-])/g) || [];
    for (const t of found) if (!/^\d+$/.test(t)) hashes.push(t);
  }
  return hashes;
}

function findCount(line) {
  for (const re of COUNT_PATTERNS) {
    const m = line.match(re);
    if (m) return m[0];
  }
  return null;
}

function parseDoneRow(line) {
  const body = line.replace(/^- \[[xX]\]\s*/, "");
  const m = body.match(/^(TASK-[A-Za-z0-9][A-Za-z0-9._-]*) - DONE (\d{4}-\d{2}-\d{2})(?: - (.+))?$/);
  if (!m) {
    return {
      ok: false,
      error: "expected TASK-<ID> - DONE <YYYY-MM-DD> [- <verdict>] [- landed <public|handoff> <hash>] [- file: tasks/<ID>.md]",
    };
  }
  let verdict = null;
  let landing = null;
  let file = null;
  let owner = null;
  const tokens = m[3] === undefined ? [] : m[3].split(" - ");
  for (const token of tokens) {
    if (VERDICT_TOKENS.has(token)) {
      if (verdict) return { ok: false, error: "more than one verdict token" };
      verdict = token;
      continue;
    }
    const lm = token.match(/^landed (public|handoff) `?([0-9a-f]{7,40})`?$/);
    if (lm) {
      if (landing) return { ok: false, error: "more than one landing hash" };
      landing = { repo: lm[1], hash: lm[2] };
      continue;
    }
    const fm = token.match(/^file: (tasks\/[A-Za-z0-9_.-]+\.md|none)$/);
    if (fm) {
      if (file) return { ok: false, error: "more than one file pointer" };
      file = fm[1];
      continue;
    }
    const om = token.match(/^owner: ([^\s]+)$/);
    if (om) {
      if (owner) return { ok: false, error: "more than one owner token" };
      owner = om[1];
      continue;
    }
    return { ok: false, error: `narrative or unrecognized token "${token}"` };
  }
  return { ok: true, taskId: m[1], date: m[2], verdict, landing, file, owner };
}

function extractFile(line) {
  const m = line.match(/\bfile: (tasks\/[A-Za-z0-9_.-]+\.md|none)(?=\s|$)/);
  return m ? m[1] : null;
}

const queueRows = new Map();
const seenQueueIds = new Map();
const seenQueueFiles = new Map();
const namesSet = new Set(names);

function validateQueueFile(rowTaskId, filePtr, lineNo) {
  if (!filePtr || filePtr === "none") return;
  const stem = filePtr.slice("tasks/".length, -".md".length);
  if (rowTaskId && stem !== rowTaskId) {
    recordFailure("PENDING_CHECKLIST.md", lineNo,
      `queue row for ${rowTaskId} names file ${filePtr} which does not match its task ID`, "queue-consistency");
  }
  if (!namesSet.has(`${stem}.md`)) {
    recordFailure("PENDING_CHECKLIST.md", lineNo,
      `queue row names missing task file ${filePtr}`, "queue-consistency");
  }
  if (seenQueueFiles.has(filePtr)) {
    recordFailure("PENDING_CHECKLIST.md", lineNo,
      `duplicate queue file pointer ${filePtr} (also line ${seenQueueFiles.get(filePtr)})`, "queue-duplicate");
  } else {
    seenQueueFiles.set(filePtr, lineNo);
  }
}

function checkChecklist() {
  const file = join(HANDOFF, "PENDING_CHECKLIST.md");
  if (!existsSync(file)) return;
  const today = new Date().toISOString().slice(0, 10);
  const todayMs = Date.parse(`${today}T00:00:00Z`);
  readFileSync(file, "utf8").split(/\r?\n/).forEach((line, index) => {
    const m = line.match(/^- \[([ xX])\]/);
    if (!m) return;
    const n = index + 1;
    if (line.length > MAX_ROW_LENGTH) {
      recordFailure("PENDING_CHECKLIST.md", n,
        `row longer than ${MAX_ROW_LENGTH} characters (${line.length})`, "queue-length");
    }
    const done = m[1].toLowerCase() === "x";
    const idMatch = line.match(/\b(TASK-[A-Za-z0-9][A-Za-z0-9._-]*)\b/);
    const taskId = idMatch ? idMatch[1] : null;
    if (taskId) {
      if (seenQueueIds.has(taskId)) {
        recordFailure("PENDING_CHECKLIST.md", n,
          `duplicate queue row for ${taskId} (also line ${seenQueueIds.get(taskId)})`, "queue-duplicate");
      } else {
        seenQueueIds.set(taskId, n);
      }
    }

    if (done) {
      const hashes = countCommitHashes(line);
      if (hashes.length > 1) {
        recordFailure("PENDING_CHECKLIST.md", n,
          `a DONE row names more than one commit hash (${hashes.length}: ${hashes.join(", ")})`, "queue-hash");
      }
      const countHit = findCount(line);
      if (countHit) {
        recordFailure("PENDING_CHECKLIST.md", n,
          `DONE row carries a count heuristic "${countHit}"; counts live in the task file or evidence`, "queue-count");
      }
      const parsed = parseDoneRow(line);
      if (!parsed.ok) {
        if (!countHit) {
          recordFailure("PENDING_CHECKLIST.md", n,
            `DONE row narrative or malformed: ${parsed.error}`, "queue-narrative");
        }
      } else if (!validDate(parsed.date)) {
        recordFailure("PENDING_CHECKLIST.md", n,
          `DONE row has invalid date "${parsed.date}"`, "queue-date");
      } else {
        const age = Math.floor((todayMs - Date.parse(`${parsed.date}T00:00:00Z`)) / DAY_MS);
        if (age > DONE_RETENTION_DAYS) {
          recordFailure("PENDING_CHECKLIST.md", n,
            `DONE row older than ${DONE_RETENTION_DAYS} days (DONE ${parsed.date}, age ${age} days UTC); move it to archive/CHECKLIST_ARCHIVE.md`,
            "queue-retention");
        } else if (age < 0) {
          recordFailure("PENDING_CHECKLIST.md", n,
            `DONE row date ${parsed.date} is in the future`, "queue-date");
        }
      }
      if (parsed.ok) validateQueueFile(parsed.taskId, parsed.file, n);
      if (taskId && !queueRows.has(taskId)) {
        queueRows.set(taskId, { line: n, done: true, readiness: null, cls: null });
      }
    } else {
      const prefix = line.match(/^- \[ \] (TASK-[A-Za-z0-9][A-Za-z0-9._-]*) - (P[0-3]) - \[([SRCO])\] - (ready|blocked|needs-design|needs-operator) - /);
      if (!prefix && (taskId || line.includes("file: tasks/"))) {
        recordFailure("PENDING_CHECKLIST.md", n,
          "open row lacks the required prefix: TASK-<ID> - P<N> - [<class>] - <readiness> - <goal>", "queue-prefix");
      }
      const filePtr = extractFile(line);
      validateQueueFile(taskId, filePtr, n);
      if (taskId && !queueRows.has(taskId)) {
        queueRows.set(taskId, {
          line: n,
          done: false,
          readiness: prefix ? prefix[4] : null,
          cls: prefix ? prefix[3] : null,
        });
      }
    }
  });
}

checkChecklist();

for (const entry of legacyEntries) {
  if (!namesSet.has(entry.name)) {
    failures.push(`tasks/.schema-grandfathered:${entry.line}: stale legacy entry "${entry.name}" is not present in tasks/; remove it`);
  }
}

const conforming = [];
for (const name of names) {
  const stem = name.replace(/\.md$/, "");
  const violations = checkFile(name, queueRows.get(stem) || null);
  if (STRICT || !grandfathered.has(name)) {
    for (const v of violations) {
      recordFailure(`tasks/${name}`, v.line, v.message, v.rule);
    }
  } else if (violations.length === 0) {
    conforming.push(name);
  }
}
for (const name of conforming) {
  warnings.push(`check-tasks: WARN tasks/${name}: listed in .schema-grandfathered but conforms; remove the entry`);
}
for (const [key, info] of debtDispositions) {
  if (!matchedDebts.has(key)) {
    warnings.push(`check-tasks: WARN tasks/.schema-grandfathered:${info.line}: debt disposition ${key} matched no violation; remove it`);
  }
}

for (const w of warnings) console.log(w);
for (const f of failures) console.log(f);
if (failures.length > 0) {
  console.log(`check-tasks: FAIL (${failures.length})`);
  process.exit(1);
}
const debtNote = matchedDebts.size > 0 ? `, ${matchedDebts.size} debt dispositions` : "";
if (!STRICT && grandfathered.size > 0) {
  console.log(`check-tasks: PASS (${names.length} task files checked, ${grandfathered.size} files grandfathered` +
    (frozenDate ? `, frozen ${frozenDate}` : "") + debtNote + ")");
} else {
  console.log(`check-tasks: PASS (${names.length} task files checked${STRICT ? ", strict" : ""}${debtNote})`);
}
