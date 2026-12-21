// HANDOFF snapshot checker. Node ESM, built-in modules only, read-only.
// Resolves the handoff root through scripts/lib/handoff-root.mjs; an absent
// root skips cleanly (exit 0). Parses the current prose snapshot fields or an
// optional fenced machine-readable facts block:
//
// ```json check-snapshot
// {
//   "public": { "branch": "main", "head": "<hash>", "originMain": "<hash>", "unpushed": 19 },
//   "handoff": { "branch": "main", "head": "<hash>", "ahead": 36 },
//   "tree": { "publicAllowlist": ["n", "nattempt=0nwhile"],
//             "allowlistZeroByte": true, "handoffClean": true },
//   "backup": { "mount": "/path/to/mount", "latest": "/path/to/backup" },
//   "activeTask": "TASK-ID"
// }
// ```
// Machine blocks fail closed: public/handoff/tree/backup objects, all fields
// shown above, boolean tree flags, and a TASK-ID activeTask are required.
// Only backup.mount and handoff.originMain may be null/omitted.
//
// Deterministic facts fail on mismatch (exit 1): public HEAD/ref, origin/main
// hash, unpushed count, tree cleanliness with the explicit untracked junk
// allowlist, backup path/mount readability, named active task file, handoff
// HEAD/ref and closure-parent convention (HEAD or HEAD^ when the HEAD commit
// changes HANDOFF.md), handoff origin/main ahead count and clean tree.
// A machine or prose snapshot that declares handoffClean:false must have a
// dirty handoff tree; a clean handoff tree fails that declaration.
// Operator-maintained fields (gate status, live services, basalt, live config,
// idle landings, and other non-deterministic snapshot fields) are advisory:
// warned on stderr/stdout and ignored by default; --strict fails them too.
// Limits: prose semantics are not proven; no live service is contacted, no
// model is loaded, and no port is bound. Usage: node scripts/check-snapshot.mjs
// [--root <repo-root>] [--strict] [--help].

import {
  accessSync,
  constants,
  existsSync,
  readFileSync,
  statSync,
} from "node:fs";
import { isAbsolute, join, relative, resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";
import { handoffRoot } from "./lib/handoff-root.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));

const HELP = `Usage: node scripts/check-snapshot.mjs [--root <repo-root>] [--strict] [--help]

Read-only HANDOFF snapshot checker using scripts/lib/handoff-root.mjs.
An absent handoff root prints SKIP and exits 0.
Deterministic mismatches exit 1. Operator/live fields are advisory and print
ADVISORY lines; --strict makes those advisory fields fail too.
Exit 2 is a usage error.

Optional machine-readable block in HANDOFF.md:
\`\`\`json check-snapshot
{
  "public": { "branch": "main", "head": "<hash>", "originMain": "<hash>", "unpushed": 19 },
  "handoff": { "branch": "main", "head": "<hash>", "ahead": 36 },
  "tree": { "publicAllowlist": ["n", "nattempt=0nwhile"],
            "allowlistZeroByte": true, "handoffClean": true },
  "backup": { "mount": "/path/to/mount", "latest": "/path/to/backup" },
  "activeTask": "TASK-ID"
}
\`\`\`
Machine blocks fail closed: required objects/fields, boolean tree flags, and a
TASK-ID activeTask must be present; only backup.mount and handoff.originMain
may be null or omitted.

Limits: checks deterministic git/filesystem facts only; prose semantics, gate
claims, live services, config and models are advisory/manual. Never restarts or
contacts a harness, loads a model, or binds a port.`;

function parseArgs(argv) {
  let root = resolve(HERE, "..");
  let strict = false;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--help" || arg === "-h") return { help: true };
    if (arg === "--strict" || arg === "-Strict") {
      strict = true;
    } else if (arg === "--root") {
      const value = argv[i + 1];
      if (!value || value.startsWith("--")) {
        console.error("check-snapshot: --root needs a directory argument");
        process.exit(2);
      }
      root = resolve(value);
      i += 1;
    } else {
      console.error(`check-snapshot: unknown argument: ${arg}`);
      process.exit(2);
    }
  }
  return { root, strict };
}

const ARGS = parseArgs(process.argv.slice(2));
if (ARGS.help) {
  console.log(HELP);
  process.exit(0);
}

const ROOT = ARGS.root;
const STRICT = ARGS.strict;
const HANDOFF = handoffRoot(ROOT);
if (!HANDOFF) {
  console.log(
    "check-snapshot: SKIP - handoff root not found (set SIMPLEHARN_HANDOFF or clone the private repo beside this one)",
  );
  process.exit(0);
}

const SNAPSHOT_PATH = join(HANDOFF, "HANDOFF.md");
const failures = [];
let checkCount = 0;

function fail(message, line) {
  failures.push(`FAIL HANDOFF.md:${line}: ${message}`);
}

function check(condition, message, line) {
  checkCount += 1;
  if (!condition) fail(message, line);
  return condition;
}

if (!existsSync(SNAPSHOT_PATH)) {
  fail("snapshot file is missing", 0);
  console.log(failures.join("\n"));
  console.log("check-snapshot: FAIL (1 failure)");
  process.exit(1);
}

const raw = readFileSync(SNAPSHOT_PATH, "utf8");
const lines = raw.split(/\r?\n/);

function normalizeKey(key) {
  return key.trim().replace(/:$/, "").trim().toLowerCase().replace(/\s+/g, " ");
}

const BULLET_RE = /^\s*-\s+\*\*([^*]+?)\*\*\s*:?\s*(.*)$/;
const HEADING_RE = /^\s*#{1,6}\s/;
const FENCE_RE = /^\s*```/;

function parseFields(allLines) {
  const fields = [];
  let current = null;
  let inFence = false;
  for (let i = 0; i < allLines.length; i += 1) {
    const line = allLines[i];
    if (FENCE_RE.test(line)) {
      inFence = !inFence;
      current = null;
      continue;
    }
    if (inFence) continue;
    if (HEADING_RE.test(line)) {
      current = null;
      continue;
    }
    const m = line.match(BULLET_RE);
    if (m) {
      const label = m[1].trim().replace(/:$/, "").trim();
      current = {
        key: normalizeKey(label),
        label,
        startLine: i + 1,
        text: m[2],
      };
      fields.push(current);
    } else if (current && line.trim() !== "") {
      if (/^\s+/.test(line)) {
        current.text += `\n${line}`;
      } else {
        current = null;
      }
    } else if (current && line.trim() === "") {
      current = null;
    }
  }
  return fields;
}

function lineOf(field, index) {
  const before = field.text.slice(0, Math.max(0, index));
  let count = 0;
  for (let i = 0; i < before.length; i += 1) {
    if (before[i] === "\n") count += 1;
  }
  return field.startLine + count;
}

function findMachineBlock(allLines) {
  const openRe = /^\s*```\s*(?:json\s+check-snapshot|check-snapshot(?:\s+json)?)\s*$/i;
  for (let i = 0; i < allLines.length; i += 1) {
    if (openRe.test(allLines[i])) {
      const contentLines = [];
      let closed = false;
      for (let j = i + 1; j < allLines.length; j += 1) {
        if (/^\s*```\s*$/.test(allLines[j])) {
          closed = true;
          break;
        }
        contentLines.push(allLines[j]);
      }
      return {
        startLine: i + 1,
        closed,
        text: contentLines.join("\n"),
      };
    }
  }
  return null;
}

function segmentMatch(text, start, end, re) {
  const segment = text.slice(start, end);
  const match = segment.match(re);
  if (!match) return null;
  return { match, index: start + match.index };
}

function parseProseFacts(fields) {
  const byKey = new Map();
  for (const field of fields) {
    if (!byKey.has(field.key)) byKey.set(field.key, field);
  }
  const branchField = byKey.get("branch/head");
  const treeField = byKey.get("tree state");
  const backupField = byKey.get("backup");
  const activeField = byKey.get("active task");

  check(branchField !== undefined, "missing deterministic field Branch/HEAD", 1);
  check(treeField !== undefined, "missing deterministic field Tree state", 1);
  check(backupField !== undefined, "missing deterministic field Backup", 1);
  if (!branchField || !treeField || !backupField) {
    return {
      source: "prose",
      public: null,
      handoff: null,
      tree: null,
      backup: null,
      activeTask: null,
    };
  }

  const facts = {
    source: "prose",
    public: {
      branch: null,
      head: null,
      originMain: null,
      unpushed: null,
      through: null,
      branchLine: branchField.startLine,
      headLine: branchField.startLine,
      originLine: branchField.startLine,
      unpushedLine: branchField.startLine,
      throughLine: branchField.startLine,
    },
    handoff: {
      branch: null,
      head: null,
      originMain: null,
      ahead: null,
      through: null,
      branchLine: branchField.startLine,
      headLine: branchField.startLine,
      originLine: branchField.startLine,
      aheadLine: branchField.startLine,
      throughLine: branchField.startLine,
    },
    tree: {
      publicAllowlist: [],
      allowlistZeroByte: false,
      handoffClean: true,
      allowlistLine: treeField.startLine,
      handoffLine: treeField.startLine,
    },
    backup: {
      mount: null,
      latest: null,
      mountLine: backupField.startLine,
      latestLine: backupField.startLine,
    },
    activeTask: null,
  };

  const text = branchField.text;
  const handoffDivider = text.search(/\bHandoff\b/i);
  const publicText = handoffDivider >= 0 ? text.slice(0, handoffDivider) : text;
  const handoffText = handoffDivider >= 0 ? text.slice(handoffDivider) : "";

  const pubHead = segmentMatch(
    publicText,
    0,
    publicText.length,
    /public\s+`([^`\s]+)\s*@\s*([0-9a-f]{4,40})`/i,
  );
  check(pubHead !== null, "Branch/HEAD field has no public `<branch> @ <hash>` fact", branchField.startLine);
  if (pubHead) {
    facts.public.branch = pubHead.match[1];
    facts.public.head = pubHead.match[2];
    facts.public.branchLine = lineOf(branchField, pubHead.index);
    facts.public.headLine = lineOf(branchField, pubHead.index);
  }

  const pubOrigin = segmentMatch(
    publicText,
    0,
    publicText.length,
    /origin\/main\s+`([0-9a-f]{4,40})`/i,
  );
  check(pubOrigin !== null, "Branch/HEAD field has no public origin/main `<hash>` fact", branchField.startLine);
  if (pubOrigin) {
    facts.public.originMain = pubOrigin.match[1];
    facts.public.originLine = lineOf(branchField, pubOrigin.index);
  }

  const pubUnpushed = segmentMatch(
    publicText,
    0,
    publicText.length,
    /unpushed\s+(\d+)\s+through\s+`([0-9a-f]{4,40})`/i,
  );
  check(pubUnpushed !== null, "Branch/HEAD field has no public `unpushed <n> through <hash>` fact", branchField.startLine);
  if (pubUnpushed) {
    facts.public.unpushed = Number(pubUnpushed.match[1]);
    facts.public.through = pubUnpushed.match[2];
    facts.public.unpushedLine = lineOf(branchField, pubUnpushed.index);
    facts.public.throughLine = lineOf(branchField, pubUnpushed.index);
  }

  const handoffHeadAt = segmentMatch(
    handoffText,
    0,
    handoffText.length,
    /Handoff\s+`([^`\s]+)\s*@\s*([0-9a-f]{4,40})`/i,
  );
  const handoffHeadParent = segmentMatch(
    handoffText,
    0,
    handoffText.length,
    /Handoff\s+(?:`([^`\s]+)`|([A-Za-z0-9][A-Za-z0-9._/-]*))\s+parent\s+(?:`([0-9a-f]{4,40})`|([0-9a-f]{4,40}))(?![0-9a-f])/i,
  );
  const handoffHead = handoffHeadAt ?? handoffHeadParent;
  check(
    handoffHead !== null,
    "Branch/HEAD field has no handoff `<branch> @ <hash>` or `<branch>` parent `<hash>` fact",
    branchField.startLine,
  );
  if (handoffHead) {
    if (handoffHeadAt) {
      facts.handoff.branch = handoffHead.match[1];
      facts.handoff.head = handoffHead.match[2];
    } else {
      facts.handoff.branch = handoffHead.match[1] ?? handoffHead.match[2];
      facts.handoff.head = handoffHead.match[3] ?? handoffHead.match[4];
    }
    facts.handoff.branchLine = lineOf(branchField, handoffDivider + handoffHead.index);
    facts.handoff.headLine = facts.handoff.branchLine;
  }

  const handoffOrigin = segmentMatch(
    handoffText,
    0,
    handoffText.length,
    /origin\/main\s+`([0-9a-f]{4,40})`/i,
  );
  if (handoffOrigin) {
    facts.handoff.originMain = handoffOrigin.match[1];
    facts.handoff.originLine = lineOf(branchField, handoffDivider + handoffOrigin.index);
  }

  const handoffAheadOld = segmentMatch(
    handoffText,
    0,
    handoffText.length,
    /origin\/main\s+ahead\s+(\d+)\s+through\s+`([0-9a-f]{4,40})`/i,
  );
  const handoffAheadParent = segmentMatch(
    handoffText,
    0,
    handoffText.length,
    /(\d+)\s+unpushed\s+through\s+parent\b/i,
  );
  const handoffAhead = handoffAheadOld ?? handoffAheadParent;
  check(
    handoffAhead !== null,
    "Branch/HEAD field has no handoff `origin/main ahead <n> through <hash>` or `<n> unpushed through parent` fact",
    branchField.startLine,
  );
  if (handoffAheadOld) {
    facts.handoff.ahead = Number(handoffAheadOld.match[1]);
    facts.handoff.through = handoffAheadOld.match[2];
    facts.handoff.aheadLine = lineOf(branchField, handoffDivider + handoffAheadOld.index);
    facts.handoff.throughLine = facts.handoff.aheadLine;
  } else if (handoffAheadParent) {
    facts.handoff.ahead = Number(handoffAheadParent.match[1]);
    facts.handoff.through = facts.handoff.head;
    facts.handoff.aheadLine = lineOf(branchField, handoffDivider + handoffAheadParent.index);
    facts.handoff.throughLine = facts.handoff.aheadLine;
  }

  const treeText = treeField.text;
  const treeHandoffDivider = treeText.search(/\bHandoff\b/i);
  const publicTreeText = treeHandoffDivider >= 0 ? treeText.slice(0, treeHandoffDivider) : treeText;
  const handoffTreeText = treeHandoffDivider >= 0 ? treeText.slice(treeHandoffDivider) : "";

  const cleanPublic = publicTreeText.match(/public\s+tree\s+clean/i);
  check(cleanPublic !== null, "Tree state field has no `public tree clean` fact", treeField.startLine);
  if (cleanPublic) facts.tree.allowlistLine = lineOf(treeField, cleanPublic.index);

  const exceptMatch = publicTreeText.match(/except\s+untracked(?:\s+zero-byte)?\s+(.+)/is);
  if (exceptMatch) {
    facts.tree.allowlistZeroByte = /zero-byte/i.test(exceptMatch[0]);
    const clause = exceptMatch[0].replace(/\([^)]*\)/g, "");
    for (const token of clause.matchAll(/`([^`]+)`/g)) {
      const name = token[1].trim();
      if (name) facts.tree.publicAllowlist.push(name);
    }
    facts.tree.allowlistLine = lineOf(treeField, exceptMatch.index ?? 0);
    check(
      facts.tree.publicAllowlist.length > 0,
      "Tree state field says `except untracked` but lists no backticked allowlist",
      facts.tree.allowlistLine,
    );
  }

  const cleanHandoff = handoffTreeText.match(/\bHandoff(?:\s+tree)?\s+clean\b/i);
  const dirtyHandoff = handoffTreeText.match(
    /\bHandoff(?:\s+tree)?\b[\s\S]*?\b(?:uncommitted|closure\s+commit\s+pending|dirty)\b/i,
  );
  check(
    cleanHandoff !== null || dirtyHandoff !== null,
    "Tree state field has no `Handoff clean` or dirty/closure-pending fact",
    treeField.startLine,
  );
  if (cleanHandoff) {
    facts.tree.handoffClean = true;
    facts.tree.handoffLine = lineOf(treeField, treeHandoffDivider + cleanHandoff.index);
  } else if (dirtyHandoff) {
    facts.tree.handoffClean = false;
    facts.tree.handoffLine = lineOf(treeField, treeHandoffDivider + dirtyHandoff.index);
  }

  const backupText = backupField.text;
  const latestMatch = backupText.match(/latest\s+`([^`]+)`/i);
  check(latestMatch !== null, "Backup field has no `latest <path>` fact", backupField.startLine);
  if (latestMatch) {
    facts.backup.latest = latestMatch[1];
    facts.backup.latestLine = lineOf(backupField, latestMatch.index ?? 0);
  }
  const beforeLatest = latestMatch ? backupText.slice(0, latestMatch.index) : backupText;
  const mountMatch = beforeLatest.match(/`([^`]*\/[^`]*)`/);
  if (mountMatch) {
    facts.backup.mount = mountMatch[1];
    facts.backup.mountLine = lineOf(backupField, mountMatch.index ?? 0);
  }

  if (activeField) {
    const markerRe =
      /\b(?:active\s+task|blocked(?:\s+by)?|next(?:\s+approved)?(?:\s+queue)?(?:\s+order)?)\s*[:\-]?\s*`?(TASK-[A-Z0-9][A-Z0-9-]*)`?/i;
    const idMatch = activeField.text.match(markerRe);
    if (idMatch) {
      facts.activeTask = {
        id: idMatch[1],
        line: lineOf(activeField, idMatch.index ?? 0),
      };
    }
  }

  return facts;
}

function parseMachineFacts(block) {
  let parsed;
  try {
    parsed = JSON.parse(block.text);
  } catch (error) {
    fail(`machine-readable facts block is invalid JSON: ${error.message}`, block.startLine);
    return null;
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    fail("machine-readable facts block must be a JSON object", block.startLine);
    return null;
  }

  const line = block.startLine;
  const pub = parsed.public;
  const handoff = parsed.handoff;
  const tree = parsed.tree;
  const backup = parsed.backup;
  if (!pub || typeof pub !== "object" || Array.isArray(pub)) {
    fail("machine-readable facts block has no public object", line);
    return null;
  }
  if (!handoff || typeof handoff !== "object" || Array.isArray(handoff)) {
    fail("machine-readable facts block has no handoff object", line);
    return null;
  }
  if (!backup || typeof backup !== "object" || Array.isArray(backup)) {
    fail("machine-readable facts block has no backup object", line);
    return null;
  }
  if (!tree || typeof tree !== "object" || Array.isArray(tree)) {
    fail("machine-readable facts block has no tree object", line);
    return null;
  }

  const isHash = (v) => typeof v === "string" && /^[0-9a-f]{4,40}$/i.test(v);
  const isCount = (v) => Number.isInteger(v) && v >= 0;
  if (typeof pub.branch !== "string" || !pub.branch) {
    fail("machine-readable facts public.branch must be a non-empty string", line);
    return null;
  }
  if (!isHash(pub.head)) {
    fail("machine-readable facts public.head must be a commit hash", line);
    return null;
  }
  if (!isHash(pub.originMain)) {
    fail("machine-readable facts public.originMain must be a commit hash", line);
    return null;
  }
  if (!isCount(pub.unpushed)) {
    fail("machine-readable facts public.unpushed must be a non-negative integer", line);
    return null;
  }
  if (typeof handoff.branch !== "string" || !handoff.branch) {
    fail("machine-readable facts handoff.branch must be a non-empty string", line);
    return null;
  }
  if (!isHash(handoff.head)) {
    fail("machine-readable facts handoff.head must be a commit hash", line);
    return null;
  }
  if (!isCount(handoff.ahead)) {
    fail("machine-readable facts handoff.ahead must be a non-negative integer", line);
    return null;
  }
  if (handoff.originMain !== undefined && handoff.originMain !== null && !isHash(handoff.originMain)) {
    fail("machine-readable facts handoff.originMain must be a commit hash or null", line);
    return null;
  }
  if (typeof backup.latest !== "string" || !backup.latest) {
    fail("machine-readable facts backup.latest must be a non-empty string", line);
    return null;
  }
  if (backup.mount !== undefined && backup.mount !== null && typeof backup.mount !== "string") {
    fail("machine-readable facts backup.mount must be a string or null", line);
    return null;
  }
  if (!Array.isArray(tree.publicAllowlist)) {
    fail("machine-readable facts tree.publicAllowlist is required and must be an array", line);
    return null;
  }
  const allowlist = tree.publicAllowlist;
  if (allowlist.some((v) => typeof v !== "string" || !v.trim())) {
    fail("machine-readable facts tree.publicAllowlist must be an array of non-empty strings", line);
    return null;
  }
  if (typeof tree.allowlistZeroByte !== "boolean") {
    fail("machine-readable facts tree.allowlistZeroByte is required and must be boolean", line);
    return null;
  }
  if (typeof tree.handoffClean !== "boolean") {
    fail("machine-readable facts tree.handoffClean is required and must be boolean", line);
    return null;
  }
  if (typeof parsed.activeTask !== "string" || !/^TASK-[A-Z0-9][A-Z0-9-]*$/.test(parsed.activeTask)) {
    fail("machine-readable facts activeTask is required and must be a TASK-ID string", line);
    return null;
  }

  return {
    source: "machine",
    public: {
      branch: pub.branch,
      head: pub.head,
      originMain: pub.originMain,
      unpushed: pub.unpushed,
      through: pub.head,
      branchLine: line,
      headLine: line,
      originLine: line,
      unpushedLine: line,
      throughLine: line,
    },
    handoff: {
      branch: handoff.branch,
      head: handoff.head,
      originMain: handoff.originMain ?? null,
      ahead: handoff.ahead,
      through: handoff.head,
      branchLine: line,
      headLine: line,
      originLine: line,
      aheadLine: line,
      throughLine: line,
    },
    tree: {
      publicAllowlist: allowlist.map((v) => v.trim()),
      allowlistZeroByte: tree.allowlistZeroByte,
      handoffClean: tree.handoffClean,
      allowlistLine: line,
      handoffLine: line,
    },
    backup: {
      mount: backup.mount ?? null,
      latest: backup.latest,
      mountLine: line,
      latestLine: line,
    },
    activeTask: { id: parsed.activeTask, line },
  };
}

const fields = parseFields(lines);
const machineBlock = findMachineBlock(lines);
let facts = null;
if (machineBlock) {
  if (!machineBlock.closed) {
    fail("machine-readable facts block is not closed", machineBlock.startLine);
  } else {
    facts = parseMachineFacts(machineBlock);
  }
} else {
  facts = parseProseFacts(fields);
}

const deterministicKeys = new Set(["branch/head", "tree state", "backup", "active task"]);
const advisories = [];
for (const field of fields) {
  if (!deterministicKeys.has(field.key)) {
    advisories.push({ label: field.label, line: field.startLine });
  }
}
const activeProseField = fields.find((f) => f.key === "active task");
if (!machineBlock && activeProseField && facts && !facts.activeTask) {
  advisories.push({
    label: "Active task (ID not parseable from explicit marker)",
    line: activeProseField.startLine,
  });
}
if (facts && !facts.activeTask && !activeProseField) {
  advisories.push({ label: "Active task (not present)", line: 1 });
}

function git(dir, args) {
  const result = spawnSync(
    "git",
    ["--no-optional-locks", "-C", dir, ...args],
    { encoding: "utf8" },
  );
  return {
    ok: result.status === 0,
    stdout: result.stdout ?? "",
    stderr: result.stderr ?? "",
  };
}

function resolveCommit(dir, rev) {
  const result = git(dir, ["rev-parse", "--verify", `${rev}^{commit}`]);
  return result.ok ? result.stdout.trim() : null;
}

function gitStatusEntries(dir) {
  const result = git(dir, [
    "status",
    "--porcelain=v1",
    "-z",
    "--untracked-files=all",
  ]);
  if (!result.ok) return null;
  const parts = result.stdout.split("\0");
  const entries = [];
  for (let i = 0; i < parts.length; i += 1) {
    const part = parts[i];
    if (!part) continue;
    const xy = part.slice(0, 2);
    const path = part.slice(3);
    entries.push({ xy, path });
    if (xy.includes("R") || xy.includes("C")) i += 1;
  }
  return entries;
}

function checkTreeCleanliness(dir, label, allowlist, allowlistZeroByte, line, rootForPaths) {
  const entries = gitStatusEntries(dir);
  if (!check(entries !== null, `${label} git status failed`, line)) return;
  const allowSet = new Set(allowlist);
  const extra = [];
  const present = new Set();
  for (const entry of entries) {
    if (entry.xy === "??" && allowSet.has(entry.path)) {
      present.add(entry.path);
      if (allowlistZeroByte) {
        const abs = join(rootForPaths, entry.path);
        let size = null;
        try {
          const stat = statSync(abs);
          size = stat.isFile() ? stat.size : null;
        } catch {
          size = null;
        }
        check(
          size === 0,
          `allowlisted untracked file ${entry.path} is not zero-byte`,
          line,
        );
      }
    } else {
      extra.push(`${entry.xy} ${entry.path}`);
    }
  }
  for (const allowed of allowSet) {
    check(
      present.has(allowed),
      `allowlisted untracked file ${allowed} is not present in the ${label} tree`,
      line,
    );
  }
  if (allowSet.size === 0) {
    check(entries.length === 0, `${label} tree is dirty: ${extra.slice(0, 6).join(", ")}`, line);
  } else {
    check(extra.length === 0, `${label} tree is dirty outside allowlist: ${extra.slice(0, 6).join(", ")}`, line);
  }
}

function checkBackup(backup) {
  if (!backup || !backup.latest) return;
  const latestAbs = isAbsolute(backup.latest)
    ? backup.latest
    : resolve(ROOT, backup.latest);
  let exists = false;
  let readable = false;
  let isDirOrFile = false;
  try {
    exists = existsSync(latestAbs);
    if (exists) {
      const stat = statSync(latestAbs);
      isDirOrFile = stat.isDirectory() || stat.isFile();
      accessSync(latestAbs, constants.R_OK);
      readable = true;
    }
  } catch {
    readable = false;
  }
  check(exists, `backup latest path is missing: ${backup.latest}`, backup.latestLine);
  if (exists) {
    check(isDirOrFile, `backup latest path is not a file or directory: ${backup.latest}`, backup.latestLine);
    check(readable, `backup latest path is not readable: ${backup.latest}`, backup.latestLine);
  }

  if (backup.mount) {
    const mountAbs = isAbsolute(backup.mount)
      ? backup.mount
      : resolve(ROOT, backup.mount);
    let mountExists = false;
    let mountReadable = false;
    let mountIsDir = false;
    try {
      mountExists = existsSync(mountAbs);
      if (mountExists) {
        mountIsDir = statSync(mountAbs).isDirectory();
        accessSync(mountAbs, constants.R_OK);
        mountReadable = true;
      }
    } catch {
      mountReadable = false;
    }
    check(mountExists, `backup mount is missing: ${backup.mount}`, backup.mountLine);
    if (mountExists) {
      check(mountIsDir, `backup mount is not a directory: ${backup.mount}`, backup.mountLine);
      check(mountReadable, `backup mount is not readable: ${backup.mount}`, backup.mountLine);
      const rel = relative(mountAbs, latestAbs);
      check(
        rel !== "" && !rel.startsWith("..") && !isAbsolute(rel),
        `backup latest path is not under the mount: ${backup.latest}`,
        backup.latestLine,
      );
    }
  }
}

if (facts) {
  if (facts.public) {
    const pubHeadFull = resolveCommit(ROOT, "HEAD");
    const pubBranchResult = git(ROOT, ["symbolic-ref", "--short", "-q", "HEAD"]);
    const pubBranch = pubBranchResult.ok ? pubBranchResult.stdout.trim() : null;
    const pubOriginFull = resolveCommit(ROOT, "origin/main");

    if (!check(pubHeadFull !== null, "public HEAD could not be resolved", facts.public.headLine)) {
      // Keep going only with checks that do not need HEAD.
    }
    check(
      pubBranch !== null && pubBranch === facts.public.branch,
      `public branch mismatch: snapshot ${facts.public.branch}, actual ${pubBranch ?? "detached"}`,
      facts.public.branchLine,
    );
    if (pubHeadFull !== null) {
      const statedHeadFull = resolveCommit(ROOT, facts.public.head);
      check(
        statedHeadFull !== null && statedHeadFull === pubHeadFull,
        `public HEAD mismatch: snapshot ${facts.public.head}, actual ${pubHeadFull.slice(0, 7)}`,
        facts.public.headLine,
      );
      const statedThroughFull = facts.public.through
        ? resolveCommit(ROOT, facts.public.through)
        : null;
      check(
        statedThroughFull !== null && statedThroughFull === pubHeadFull,
        `public unpushed through hash mismatch: snapshot ${facts.public.through ?? "missing"}, actual ${pubHeadFull.slice(0, 7)}`,
        facts.public.throughLine,
      );
    }
    check(
      pubOriginFull !== null,
      "public origin/main ref is missing",
      facts.public.originLine,
    );
    if (pubOriginFull !== null) {
      const statedOriginFull = facts.public.originMain
        ? resolveCommit(ROOT, facts.public.originMain)
        : null;
      check(
        statedOriginFull !== null && statedOriginFull === pubOriginFull,
        `public origin/main mismatch: snapshot ${facts.public.originMain ?? "missing"}, actual ${pubOriginFull.slice(0, 7)}`,
        facts.public.originLine,
      );
    }
    if (pubHeadFull !== null && pubOriginFull !== null) {
      const countResult = git(ROOT, ["rev-list", "--count", "origin/main..HEAD"]);
      const actualCount = countResult.ok ? Number(countResult.stdout.trim()) : null;
      check(
        actualCount !== null,
        "public unpushed count could not be resolved",
        facts.public.unpushedLine,
      );
      if (actualCount !== null) {
        check(
          actualCount === facts.public.unpushed,
          `public unpushed count mismatch: snapshot ${facts.public.unpushed}, actual ${actualCount}`,
          facts.public.unpushedLine,
        );
      }
    }
    if (facts.tree) {
      checkTreeCleanliness(
        ROOT,
        "public",
        facts.tree.publicAllowlist,
        facts.tree.allowlistZeroByte,
        facts.tree.allowlistLine,
        ROOT,
      );
    }
    checkBackup(facts.backup);
  }

  if (facts.handoff) {
    const handoffHeadFull = resolveCommit(HANDOFF, "HEAD");
    const handoffBranchResult = git(HANDOFF, ["symbolic-ref", "--short", "-q", "HEAD"]);
    const handoffBranch = handoffBranchResult.ok ? handoffBranchResult.stdout.trim() : null;
    const handoffOriginFull = resolveCommit(HANDOFF, "origin/main");
    const parentFull = resolveCommit(HANDOFF, "HEAD^");
    const changedResult = git(HANDOFF, [
      "diff-tree",
      "--no-commit-id",
      "--name-only",
      "-r",
      "HEAD",
    ]);
    const snapshotChanged =
      changedResult.ok &&
      changedResult.stdout
        .split(/\r?\n/)
        .map((line) => line.trim())
        .includes("HANDOFF.md");

    check(
      handoffHeadFull !== null,
      "handoff HEAD could not be resolved",
      facts.handoff.headLine,
    );
    check(
      handoffBranch !== null && handoffBranch === facts.handoff.branch,
      `handoff branch mismatch: snapshot ${facts.handoff.branch}, actual ${handoffBranch ?? "detached"}`,
      facts.handoff.branchLine,
    );

    const statedHandoffFull = facts.handoff.head
      ? resolveCommit(HANDOFF, facts.handoff.head)
      : null;
    let acceptedBase = null;
    if (statedHandoffFull !== null && handoffHeadFull !== null && statedHandoffFull === handoffHeadFull) {
      acceptedBase = handoffHeadFull;
    } else if (
      statedHandoffFull !== null &&
      snapshotChanged &&
      parentFull !== null &&
      statedHandoffFull === parentFull
    ) {
      acceptedBase = parentFull;
    }
    check(
      acceptedBase !== null,
      `handoff HEAD/closure-parent mismatch: snapshot ${facts.handoff.head} matches neither HEAD nor the closure parent HEAD^ (snapshot changed: ${snapshotChanged})`,
      facts.handoff.headLine,
    );

    check(
      handoffOriginFull !== null,
      "handoff origin/main ref is missing",
      facts.handoff.originLine,
    );
    if (handoffOriginFull !== null && facts.handoff.originMain) {
      const statedOriginFull = resolveCommit(HANDOFF, facts.handoff.originMain);
      check(
        statedOriginFull !== null && statedOriginFull === handoffOriginFull,
        `handoff origin/main mismatch: snapshot ${facts.handoff.originMain}, actual ${handoffOriginFull.slice(0, 7)}`,
        facts.handoff.originLine,
      );
    }
    if (acceptedBase !== null && handoffOriginFull !== null) {
      const aheadResult = git(HANDOFF, [
        "rev-list",
        "--count",
        `origin/main..${acceptedBase}`,
      ]);
      const actualAhead = aheadResult.ok ? Number(aheadResult.stdout.trim()) : null;
      check(
        actualAhead !== null,
        "handoff origin/main ahead count could not be resolved",
        facts.handoff.aheadLine,
      );
      if (actualAhead !== null) {
        check(
          actualAhead === facts.handoff.ahead,
          `handoff origin/main ahead count mismatch: snapshot ${facts.handoff.ahead}, actual ${actualAhead}`,
          facts.handoff.aheadLine,
        );
      }
      const statedThroughFull = facts.handoff.through
        ? resolveCommit(HANDOFF, facts.handoff.through)
        : null;
      check(
        statedThroughFull !== null && statedThroughFull === acceptedBase,
        `handoff ahead through hash mismatch: snapshot ${facts.handoff.through ?? "missing"}, actual base ${acceptedBase.slice(0, 7)}`,
        facts.handoff.throughLine,
      );
    }

    if (facts.tree) {
      const handoffEntries = gitStatusEntries(HANDOFF);
      if (check(handoffEntries !== null, "handoff git status failed", facts.tree.handoffLine)) {
        if (facts.tree.handoffClean) {
          check(
            handoffEntries.length === 0,
            `handoff tree is dirty: ${handoffEntries.slice(0, 6).map((e) => `${e.xy} ${e.path}`).join(", ")}`,
            facts.tree.handoffLine,
          );
        } else {
          check(
            handoffEntries.length > 0,
            "handoff tree is declared dirty but is clean (handoffClean:false)",
            facts.tree.handoffLine,
          );
        }
      }
    }

    if (facts.activeTask) {
      const taskPath = join(HANDOFF, "tasks", `${facts.activeTask.id}.md`);
      let exists = false;
      let isFile = false;
      try {
        exists = existsSync(taskPath);
        isFile = exists && statSync(taskPath).isFile();
      } catch {
        isFile = false;
      }
      check(
        exists && isFile,
        `active task file missing: tasks/${facts.activeTask.id}.md`,
        facts.activeTask.line,
      );
    }
  }
}

if (STRICT) {
  for (const advisory of advisories) {
    failures.push(
      `FAIL HANDOFF.md:${advisory.line}: advisory field ${advisory.label} is operator-maintained; not verified (--strict)`,
    );
  }
} else {
  for (const advisory of advisories) {
    console.log(
      `ADVISORY HANDOFF.md:${advisory.line}: ${advisory.label} is operator-maintained; not verified`,
    );
  }
}

if (failures.length > 0) {
  console.log(failures.join("\n"));
  console.log(
    `check-snapshot: FAIL (${failures.length} failures, ${checkCount} deterministic checks, ${advisories.length} advisory fields)`,
  );
  process.exit(1);
}

console.log(
  `check-snapshot: PASS (${checkCount} deterministic checks, ${advisories.length} advisory fields)`,
);
process.exit(0);
