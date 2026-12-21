// Findings register checker for the private handoff repository's
// FINDINGS-OPEN.md. Node, no external dependencies. Read-only: the checker
// never writes the register or any other file.
//
// Contract (approved architecture 2026-12-20):
//   - Status enum: open; fixed: <commit>; closed: <commit/ruling proof>;
//     ruled:, accepted:, deferred: <named ruling/file pointer>; recorded;
//     scheduled: <task>; duplicate-of: <ID>. Legacy forms without a colon
//     (fixed <hash>, fixed in <hash>, ACCEPTED ...) remain accepted for the
//     grandfather baseline.
//   - fixed/closed commits must resolve in the public or handoff repo and be
//     ancestors of HEAD. Proof paths, line bounds, tags, duplicate IDs,
//     duplicate normalized (Where, Claim) pairs, duplicate fix commits,
//     section/status alignment, and unresolved proof-pending phrases are
//     checked.
//   - Tags normally resolve to real commits in git; the documented non-tag
//     context tokens are v0.2.1 (Basalt engine version), v3.3 (Strata engine
//     version), and v1.6.1 (planned release tag). DOCRV-29 and DOCRV-30 keep
//     their deliberate absent-path allowlist.
//   - Stale proof-pending age uses git blame author time for committed lines,
//     then referenced evidence/archive file mtime, then a dated reference in
//     the row. Dirty tracked or untracked lines have no committed blame (zero
//     commit hash or author "Not Committed Yet") and fall back to evidence
//     mtime/row date; the dirty register file's own mtime is never used. Stale
//     means older than 30 days or older than the newest public release tag.
//     If no stable evidence/date exists, age is unavailable rather than guessed.
//     The fallback limitation is documented in the evidence record.
//   - Accepted/deferred/ruled proof pointers must name a ruling or a proof-bearing
//     record (DECISIONS/DECISIONS-PRIVATE/DECISIONS-PENDING, tasks/, archive/,
//     evidence/); arbitrary source or docs paths are not closure proof.
//   - Default baseline file: <handoff>/FINDINGS-OPEN.baseline. Explicit
//     --baseline <file> overrides it and fails closed when unreadable.
//   - Default mode is advisory (prints violations, exits 0); --strict exits
//     nonzero on violations. Baseline entries are exact IDs only; a new row
//     ID is never grandfathered.
//   - Enforcement limits: local check only. Public CI cannot read the private
//     handoff layer; no remote branch protection or installed hook is claimed.
//
// Usage: node scripts/check-findings.mjs [--root <dir>] [--baseline <file>]
//                                      [--strict] [--help]

import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { handoffRoot } from "./lib/handoff-root.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));
const DEFAULT_ROOT = resolve(HERE, "..");
const REGISTER_NAME = "FINDINGS-OPEN.md";
const DEFAULT_BASELINE_NAME = "FINDINGS-OPEN.baseline";
const STALE_DAYS = 30;
const DAY_MS = 24 * 60 * 60 * 1000;
const MAX_COMMIT_TOKEN = /^[0-9a-f]{7,40}$/;
const DATE_RE = /\b\d{4}-\d{2}-\d{2}\b/;
const TAG_RE = /\bv\d+(?:\.\d+){1,3}\b/g;
const NON_COMMIT_TOKENS = new Set(["0078125", "20261117", "41907866455", "7f3a9c1e"]);
const COMPACT_DATE_TOKEN_RE = /^(?:19|20)\d{2}(?:0[1-9]|1[0-2])(?:0[1-9]|[12]\d|3[01])$/;
const NUMERIC_RUN_TOKEN_RE = /^\d{9,}$/;
const NON_TAG_CONTEXTS = new Set(["v0.2.1", "v3.3", "v1.6.1"]);
const CLOSED_KINDS = new Set(["fixed", "closed", "ruled", "accepted", "deferred", "recorded", "scheduled", "duplicate-of"]);
const ABSENT_PATH_ALLOWLIST = new Map([
  ["DOCRV-29", new Set(["docs/reference/GLOSSARY.md", "docs/reference/FAQ.md"])],
  ["DOCRV-30", new Set(["docs/templates"])],
]);

const DOC_SHORT = new Map(Object.entries({
  "API.md": "docs/reference/API.md",
  "CONFIG.md": "docs/reference/CONFIG.md",
  "MODELS.md": "docs/reference/MODELS.md",
  "OPERATIONS.md": "docs/reference/OPERATIONS.md",
  "RUNBOOK.md": "docs/reference/RUNBOOK.md",
  "ENGINE_KNOBS.md": "docs/reference/ENGINE_KNOBS.md",
  "COMPATIBILITY.md": "docs/reference/COMPATIBILITY.md",
  "DECISIONS.md": "docs/architecture/DECISIONS.md",
  "DOCTRINE.md": "docs/architecture/DOCTRINE.md",
  "OVERVIEW.md": "docs/architecture/OVERVIEW.md",
  "DEFERRED-IDEAS.md": "docs/architecture/DEFERRED-IDEAS.md",
  "GIT_WORKFLOW.md": "docs/process/GIT_WORKFLOW.md",
  "TASKS.md": "docs/process/TASKS.md",
  "VERIFICATION.md": "docs/process/VERIFICATION.md",
  "REVIEW.md": "docs/process/REVIEW.md",
  "PUBLICATION.md": "docs/process/PUBLICATION.md",
  "DOCS_README.md": "docs/DOCS_README.md",
  "GOTCHAS.md": "docs/process/GOTCHAS.md",
  "ENGINEERING.md": "docs/process/ENGINEERING.md",
  "HANDOFF.md": "HANDOFF.md",
}));
const BASENAME_SHORT = new Map(Object.entries({
  "api/mod.rs": "src/api/mod.rs",
  "mod.rs": "src/scheduler/mod.rs",
  "process.rs": "src/process.rs",
  "basalt.rs": "src/engine/basalt.rs",
  "commands.rs": "src/scheduler/commands.rs",
  "occupant.rs": "src/scheduler/occupant.rs",
  "measured.rs": "src/scheduler/measured.rs",
  "fit.rs": "src/scheduler/fit.rs",
  "handle.rs": "src/scheduler/handle.rs",
  "publish-release.ps1": "scripts/publish-release.ps1",
  "check-doc-facts.mjs": "scripts/check-doc-facts.mjs",
  "REVIEW-s3.md": "archive/2026-12-08-evidence/2026-11-05-module-split/REVIEW-s3.md",
  "docwarn-after-1.txt": "archive/2026-12-08-evidence/2026-11-04-debt-leftovers/docwarn-after-1.txt",
  "docwarn-after-2.txt": "archive/2026-12-08-evidence/2026-11-04-debt-leftovers/docwarn-after-2.txt",
  "docwarn-after-1/2.txt": "archive/2026-12-08-evidence/2026-11-04-debt-leftovers/docwarn-after-1.txt",
  "doc-after-c9.txt": "evidence/2026-11-03-n3-split/doc-after-c9.txt",
  "gate-s3-01*.txt": "archive/2026-12-08-evidence/2026-11-05-module-split/gate-s3-01.txt",
  "gate-s3-01-orch*.txt": "archive/2026-12-08-evidence/2026-11-05-module-split/gate-s3-01-orch.txt",
  "rebind-probe.txt": "evidence/2026-11-26-xrev-batch/rebind-probe.txt",
  "TASK-DOCS-MAINTENANCE.md": "archive/2026-11-03/TASK-DOCS-MAINTENANCE.md",
}));
const KNOWN_ROOT_FILES = new Set([
  "AGENTS.md", "README.md", "CHANGELOG.md", "Cargo.toml", "Cargo.lock",
  "deny.toml", "rust-toolchain.toml", "DESIGN.md", "SECURITY.md",
  "CONTRIBUTING.md", "CODE_OF_CONDUCT.md", "LICENSE", "build.rs",
  "SimpleHarn.vbs", "ninfer-autostart-template.sh", ".gitattributes",
  "HANDOFF.md", "PENDING_CHECKLIST.md", "FINDINGS-OPEN.md",
  "DECISIONS-PENDING.md", "DECISIONS-PRIVATE.md", "GOTCHAS.md",
]);
const PATH_START_RE = /^(?:src\/|tests\/|docs\/|scripts\/|\.github\/|ModelConf\/|archive\/|evidence\/|release-card\/|handoff\/|bench\/|examples\/|Screenshots\/|research\/|tasks\/)/;
const PATH_EXT_RE = /\.(?:rs|md|mjs|js|ps1|sh|py|json|ya?ml|toml|lock|txt|png|css|html|vbs|bat|rgba|exe)$/;
const PATH_TOKEN_RE = /((?:src|tests|docs|scripts|\.github|ModelConf|archive|evidence|release-card|handoff|bench|examples|research|tasks)\/[A-Za-z0-9_./*+-]+|[A-Za-z0-9_-]+\.(?:md|rs|mjs|js|ps1|sh|py|json|ya?ml|toml|lock|txt))/g;
const PROOF_PATH_PREFIXES = ["evidence/", "archive/", "tasks/", "handoff/evidence/", "handoff/archive/", "handoff/tasks/"];
const PROOF_LEDGER_TOKENS = new Set([
  "DECISIONS.md", "DECISIONS-PRIVATE.md", "DECISIONS-PENDING.md",
  "docs/architecture/DECISIONS.md", "docs/architecture/DECISIONS-PENDING.md",
  "docs/architecture/DECISIONS-PRIVATE.md",
  "handoff/DECISIONS-PRIVATE.md", "handoff/DECISIONS-PENDING.md",
]);

function parseArgs(argv) {
  const opts = { root: DEFAULT_ROOT, strict: false, baseline: null, help: false };
  const seen = new Set();
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--help" || arg === "-h") {
      if (seen.has("help")) return { error: "duplicate flag: --help" };
      seen.add("help");
      opts.help = true;
      continue;
    }
    if (arg === "--strict") {
      if (seen.has("strict")) return { error: "duplicate flag: --strict" };
      seen.add("strict");
      opts.strict = true;
      continue;
    }
    const eq = arg.match(/^(--strict)=(.*)$/);
    if (eq) return { error: `malformed flag: ${arg}` };
    let flag = arg;
    let value = null;
    if (arg.startsWith("--baseline=") || arg.startsWith("--root=")) {
      const pos = arg.indexOf("=");
      flag = arg.slice(0, pos);
      value = arg.slice(pos + 1);
      if (value === "") return { error: `missing value for ${flag}` };
    }
    if (flag === "--baseline" || flag === "--root") {
      if (seen.has(flag)) return { error: `duplicate flag: ${flag}` };
      seen.add(flag);
      if (value === null) {
        if (i + 1 >= argv.length || argv[i + 1].startsWith("--")) {
          return { error: `missing value for ${flag}` };
        }
        i += 1;
        value = argv[i];
      }
      if (flag === "--baseline") opts.baseline = resolve(process.cwd(), value);
      else opts.root = resolve(process.cwd(), value);
      continue;
    }
    if (arg.startsWith("-")) return { error: `unknown flag: ${arg}` };
    return { error: `unexpected argument: ${arg}` };
  }
  if (opts.help && (seen.has("strict") || seen.has("baseline") || seen.has("root"))) {
    return { error: "--help cannot be combined with other flags" };
  }
  return opts;
}

function printHelp() {
  console.log(`check-findings.mjs - validate the private handoff FINDINGS-OPEN.md register

Usage:
  node scripts/check-findings.mjs [options]

Options:
  --root <dir>       public repository root (default: project root)
  --baseline <file>  exact-ID grandfather list (default: <handoff>/FINDINGS-OPEN.baseline)
  --strict           exit nonzero when unbounded violations remain
  --help, -h         show this help and exit

Default mode is advisory: violations print, the exit status is 0. With --strict,
unbaselined violations exit 1; malformed or duplicate argv exits 2. An absent
handoff root prints SKIP and exits 0. The checker never writes the register.
Limits: local gate only; public CI cannot read the private handoff repository, and
no remote branch protection or installed hook is assumed.`);
}

function git(root, args) {
  if (!root || !existsSync(root)) return null;
  const result = spawnSync("git", ["-C", root, ...args], {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
  });
  if (result.error || result.status !== 0) return null;
  return (result.stdout || "").trim();
}

function isGitRepo(root) {
  return git(root, ["rev-parse", "--is-inside-work-tree"]) === "true";
}

function splitLines(text) {
  return text.split(/\r?\n/);
}

function lineCount(text) {
  const lines = splitLines(text);
  if (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
  return lines.length;
}

function normalizeText(value) {
  return value.toLowerCase().replace(/`/g, "").replace(/[^a-z0-9]+/g, " ").trim();
}

function classifyStatus(statusText) {
  const s = statusText.trim();
  const lower = s.toLowerCase();
  if (/^open(?:\b|$)/.test(lower)) return { kind: "open" };
  if (/^fixed(?:\s*:|(?:\s+in)?\s+)/.test(lower)) return { kind: "fixed" };
  if (/^closed(?:\b|:|$)/.test(lower)) return { kind: "closed" };
  if (/^ruled(?:\b|:|$)/.test(lower)) return { kind: "ruled" };
  if (/^accepted(?:\b|:|$)/.test(lower)) return { kind: "accepted" };
  if (/^deferred(?:\b|:|$)/.test(lower)) return { kind: "deferred" };
  if (/^recorded(?:\b|$)/.test(lower)) return { kind: "recorded" };
  if (/^scheduled(?:\b|:|$)/.test(lower)) return { kind: "scheduled" };
  if (/^duplicate-of(?:\b|:|$)/.test(lower)) return { kind: "duplicate-of" };
  if (/^info,\s*recorded(?:\b|$)/.test(lower)) return { kind: "recorded", legacy: "INFO, recorded" };
  const first = s.split(/\s+/)[0] || s;
  return { kind: "unknown", prefix: first.slice(0, 24) };
}

function parseRows(text) {
  const lines = splitLines(text);
  const rows = [];
  let section = "";
  for (let i = 0; i < lines.length; i += 1) {
    const raw = lines[i].replace(/\r$/, "");
    if (raw.startsWith("## ")) {
      section = raw.slice(3).trim();
      continue;
    }
    if (!raw.startsWith("|") || !raw.endsWith("|")) continue;
    const cells = raw.slice(1, -1).split("|").map((c) => c.trim());
    const id = cells[0];
    if (!id || id === "ID" || id.startsWith("---") || /^[-: ]+$/.test(id)) continue;
    if (cells.length !== 2 && cells.length !== 8) {
      rows.push({
        line: i + 1,
        section,
        id,
        cells,
        raw,
        parse_error: `row has ${cells.length} cells (expected 2 or 8)`,
      });
      continue;
    }
    const isFull = cells.length === 8;
    const sev = isFull ? cells[1] : "n/a";
    const where = isFull ? cells[2] : "";
    const claim = isFull ? cells[3] : cells[1];
    const cls = isFull ? cells[4] : "";
    const owner = isFull ? cells[5] : "";
    const target = isFull ? cells[6] : "";
    const status = isFull ? cells[7] : cells[1];
    rows.push({ line: i + 1, section, id, cells, isFull, sev, where, claim, cls, owner, target, status, raw });
  }
  return rows;
}

function extractCommitRefs(statusText) {
  const refs = [];
  const seen = new Set();
  for (const match of statusText.matchAll(/(?<![0-9a-z_])([0-9a-f]{7,40})(?![0-9a-z_])/gi)) {
    const token = match[1].toLowerCase();
    if (seen.has(token)) continue;
    if (NON_COMMIT_TOKENS.has(token)) continue;
    if (COMPACT_DATE_TOKEN_RE.test(token)) continue;
    if (NUMERIC_RUN_TOKEN_RE.test(token)) continue;
    if (/^\d+$/.test(token)) {
      const before = statusText.slice(0, match.index).toLowerCase();
      if (/\b(?:run|job|ci)[ _-]*$/i.test(before)) continue;
    }
    if (!MAX_COMMIT_TOKEN.test(token)) continue;
    seen.add(token);
    const before = statusText.slice(Math.max(0, match.index - 48), match.index).toLowerCase();
    const handoffPos = before.lastIndexOf("handoff");
    const publicPos = before.lastIndexOf("public");
    let hint = null;
    if (handoffPos >= 0 && handoffPos > publicPos) hint = "handoff";
    else if (publicPos >= 0 && publicPos > handoffPos) hint = "public";
    refs.push({ token, hint });
  }
  return refs;
}

function makeResolver(publicRoot, handoff) {
  const repoCache = { public: isGitRepo(publicRoot), handoff: isGitRepo(handoff) };
  const commitCache = new Map();
  const tagCache = new Map();
  let builtTagCache = false;
  const blameCache = new Map();

  function resolveCommit(token, hint) {
    const key = `${hint || "auto"}:${token}`;
    if (commitCache.has(key)) return commitCache.get(key);
    const candidates = hint === "handoff"
      ? [["handoff", handoff], ["public", publicRoot]]
      : hint === "public"
        ? [["public", publicRoot], ["handoff", handoff]]
        : [["public", publicRoot], ["handoff", handoff]];
    let result = null;
    for (const [name, root] of candidates) {
      if (!repoCache[name]) continue;
      const full = git(root, ["rev-parse", "--verify", `${token}^{commit}`]);
      if (!full || !/^[0-9a-f]{40}$/.test(full)) continue;
      const type = git(root, ["cat-file", "-t", full]);
      if (type !== "commit") continue;
      const ancestor = git(root, ["merge-base", "--is-ancestor", token, "HEAD"]) !== null;
      result = { repo: name, full, ancestor };
      break;
    }
    commitCache.set(key, result);
    return result;
  }

  function tagMap() {
    const tags = new Map();
    for (const [name, root] of [["public", publicRoot], ["handoff", handoff]]) {
      if (!repoCache[name]) continue;
      const listed = git(root, ["tag", "--list"]);
      if (!listed) continue;
      for (const tag of listed.split(/\s+/).filter(Boolean)) {
        const commit = git(root, ["rev-parse", "--verify", `${tag}^{commit}`]);
        if (commit && /^[0-9a-f]{40}$/.test(commit)) {
          const type = git(root, ["cat-file", "-t", commit]);
          if (type === "commit") tags.set(tag, { repo: name, full: commit });
        } else if (!tags.has(tag)) {
          tags.set(tag, null);
        }
      }
    }
    return tags;
  }

  function resolveTag(tag) {
    if (!builtTagCache) {
      for (const [k, v] of tagMap()) tagCache.set(k, v);
      builtTagCache = true;
    }
    if (tagCache.has(tag)) return tagCache.get(tag);
    return null;
  }

  function latestReleaseTagTime() {
    if (!builtTagCache) {
      for (const [k, v] of tagMap()) tagCache.set(k, v);
      builtTagCache = true;
    }
    let newest = null;
    for (const entry of tagCache.values()) {
      if (!entry) continue;
      const epoch = git(entry.repo === "public" ? publicRoot : handoff,
        ["show", "-s", "--format=%ct", entry.full]);
      const n = epoch ? Number(epoch) : NaN;
      if (Number.isFinite(n) && (newest === null || n > newest)) newest = n;
    }
    return newest;
  }

  function blameTime(line) {
    if (!repoCache.handoff) return null;
    if (blameCache.has(line)) return blameCache.get(line);
    const out = git(handoff, ["blame", "--line-porcelain", "-L", `${line},${line}`, "--", REGISTER_NAME]);
    let time = null;
    if (out) {
      const parts = out.split("\n");
      const commit = (parts[0] || "").split(" ")[0].toLowerCase();
      const authorLine = parts.find((part) => part.startsWith("author "));
      const author = authorLine ? authorLine.slice("author ".length).trim() : "";
      const dirty = !commit || /^0+$/.test(commit) || /^not committed yet$/i.test(author);
      if (!dirty) {
        for (const part of parts) {
          if (part.startsWith("author-time ")) {
            time = Number(part.slice("author-time ".length)) * 1000;
            break;
          }
        }
      }
    }
    blameCache.set(line, time);
    return time;
  }

  return { repoCache, resolveCommit, resolveTag, latestReleaseTagTime, blameTime };
}

function normalizePathToken(tok) {
  let value = tok.trim().replace(/^`+|`+$/g, "").replace(/[.,;:) ]+$/g, "");
  const hadSlash = value.endsWith("/");
  if (/^(?:[CDF]:[\\/]|C:|D:|F:)/.test(value)) return null;
  if (value.startsWith("http://") || value.startsWith("https://") || /^\/har|^\/v1|^\/api|^\/favicon|^\/|^:/.test(value)) return null;
  if (value.startsWith(".simpleharn") || value.startsWith("launch-strata") || value.startsWith("strata-fp4local")) return null;
  if (!value) return null;
  if (value.includes(":")) {
    if (/^[^:]+:\d+(?:[-–]\d+)?(?:,\d+(?:[-–]\d+)?)*$/.test(value)) {
      value = value.replace(/:\d+(?:[-–]\d+)?(?:,\d+(?:[-–]\d+)?)*$/, "");
    } else if (!/^(?:C:|D:|F:)/.test(value)) {
      value = value.split(":", 1)[0];
    }
  }
  value = value.replace(/\/+$/, "");
  const symbol = value.match(/^((?:src|tests|docs|scripts|\.github|ModelConf|archive|evidence|release-card|handoff|bench|examples|research|tasks)\/[A-Za-z0-9_./*+-]+|[A-Za-z0-9_-]+\.(?:md|rs|mjs|js|ps1|sh|py|json|ya?ml|toml|lock|txt))/);
  if (symbol && symbol[1] !== value) value = symbol[1];
  if (DOC_SHORT.has(value) || BASENAME_SHORT.has(value) || KNOWN_ROOT_FILES.has(value)) return value;
  if (value.startsWith("handoff/")) return value;
  if (!PATH_START_RE.test(value)) return null;
  const hasExt = PATH_EXT_RE.test(value);
  if (!value.includes("*") && !hasExt && !hadSlash) return null;
  return value;
}

function pathCandidates(tok, publicRoot, handoff) {
  if (DOC_SHORT.has(tok)) {
    const target = DOC_SHORT.get(tok);
    return [join(publicRoot, target), join(handoff, target), join(handoff, "archive", target)];
  }
  if (BASENAME_SHORT.has(tok)) {
    const target = BASENAME_SHORT.get(tok);
    return [join(publicRoot, target), join(handoff, target)];
  }
  if (tok.startsWith("handoff/")) {
    const rel = tok.slice("handoff/".length);
    return [join(handoff, rel), join(handoff, "archive", rel), join(publicRoot, tok)];
  }
  if (KNOWN_ROOT_FILES.has(tok)) {
    return [join(publicRoot, tok), join(handoff, tok), join(handoff, "archive", tok)];
  }
  return [join(publicRoot, tok), join(handoff, tok), join(handoff, "archive", tok)];
}

function globExists(pattern) {
  const parts = pattern.split("*");
  if (parts.length > 2) return false;
  const prefix = parts[0];
  const suffix = parts[1] || "";
  const slash = prefix.lastIndexOf("/");
  const dir = slash >= 0 ? prefix.slice(0, slash) : ".";
  const stem = slash >= 0 ? prefix.slice(slash + 1) : prefix;
  if (!existsSync(dir)) return false;
  try {
    const entries = readdirSync(dir);
    return entries.some((entry) => entry.startsWith(stem) && entry.endsWith(suffix));
  } catch {
    return false;
  }
}

function pathHit(candidates) {
  for (const candidate of candidates) {
    if (candidate.includes("*")) {
      if (globExists(candidate)) return candidate;
    } else if (existsSync(candidate)) {
      return candidate;
    }
  }
  return null;
}

function extractLineSpecs(rawToken, normalizedPath) {
  const token = rawToken.replace(/^`+|`+$/g, "").trim();
  const suffix = token.match(/:\d+(?:[-–]\d+)?(?:,\d+(?:[-–]\d+)?)*$/);
  if (!suffix) return [];
  return (suffix[0].match(/\d+/g) || []).map(Number);
}

function extractPathTokens(row) {
  const rawTokens = [];
  const addRaw = (tok) => {
    if (!rawTokens.includes(tok)) rawTokens.push(tok);
  };
  for (const match of row.raw.matchAll(/`([^`]+)`/g)) {
    if (normalizePathToken(match[1])) addRaw(match[1]);
  }
  const sources = row.isFull ? [row.where, row.claim] : [row.claim];
  for (const source of sources) {
    if (!source) continue;
    for (const match of source.matchAll(PATH_TOKEN_RE)) {
      if (normalizePathToken(match[0])) addRaw(match[0]);
    }
  }
  const out = [];
  for (const raw of rawTokens) {
    const norm = normalizePathToken(raw);
    if (!norm) continue;
    if (out.some((entry) => entry.raw === raw && entry.norm === norm)) continue;
    out.push({ raw, norm });
  }
  return out;
}

function rowPathCheck(row, publicRoot, handoff) {
  const hits = [];
  for (const { raw, norm } of extractPathTokens(row)) {
    const candidates = pathCandidates(norm, publicRoot, handoff);
    const hit = pathHit(candidates);
    if (!hit) {
      const allowed = ABSENT_PATH_ALLOWLIST.get(row.id);
      if (allowed && allowed.has(norm)) continue;
      hits.push({ raw, norm, status: "missing", path: candidates[0] });
      continue;
    }
    if (hit.includes("*")) continue;
    const lines = extractLineSpecs(raw, norm);
    if (lines.length > 0) {
      try {
        if (!statSync(hit).isFile()) continue;
        const count = lineCount(readFileSync(hit, "utf8"));
        const bad = lines.filter((n) => n < 1 || n > count);
        if (bad.length > 0) {
          hits.push({ raw, norm, status: "line-out-of-bounds", path: hit, lines: bad, count });
        }
      } catch {
        // A path that vanished between resolution and bounds read is skipped here;
        // the missing-path check or the next run reports it.
      }
    }
  }
  return hits;
}

function duplicateAnnotation(row) {
  const text = `${row.status} ${row.claim}`;
  const match = text.match(/\bduplicate[- ]of\b\s*:?\s*[`]?([A-Za-z0-9][A-Za-z0-9\[\].\/_-]*)/i);
  return match ? match[1] : null;
}

function extractTaskRef(statusText) {
  const pathMatch = statusText.match(/\b(tasks\/[A-Za-z0-9_.-]+\.md)\b/);
  if (pathMatch) return pathMatch[1].slice("tasks/".length, -3);
  const taskMatch = statusText.match(/\b(TASK-[A-Za-z0-9_-]+)/);
  return taskMatch ? taskMatch[1] : null;
}

function hasDatedPointer(row) {
  const text = `${row.where} ${row.claim} ${row.status}`;
  if (!DATE_RE.test(text)) return false;
  if (/\b(proof|ruling|operator|evidence|commit|ledger)\b/i.test(text)) return true;
  if (extractCommitRefs(row.status).length > 0) return true;
  return false;
}

function isProofPointerPath(norm) {
  if (!norm) return false;
  if (PROOF_LEDGER_TOKENS.has(norm)) return true;
  if (PROOF_PATH_PREFIXES.some((prefix) => norm.startsWith(prefix))) return true;
  const mapped = BASENAME_SHORT.get(norm);
  return Boolean(mapped && (mapped.startsWith("archive/") || mapped.startsWith("evidence/")));
}

function proofPointerExists(row, publicRoot, handoff) {
  const text = `${row.claim} ${row.status}`;
  if (/\b(operator|owner|orchestrator)?\s*ruling\b/i.test(text) && (DATE_RE.test(text) || /\bruling\s+[A-Za-z0-9]/i.test(text) || /\bDECISIONS\b/i.test(text))) {
    return true;
  }
  if (/\bDECISIONS(?:-PRIVATE|-PENDING)?\b/i.test(text) && DATE_RE.test(text)) return true;
  const rawTokens = [];
  for (const match of text.matchAll(/`([^`]+)`/g)) rawTokens.push(match[1]);
  for (const match of text.matchAll(PATH_TOKEN_RE)) rawTokens.push(match[0]);
  for (const raw of rawTokens) {
    const norm = normalizePathToken(raw);
    if (isProofPointerPath(norm) && pathHit(pathCandidates(norm, publicRoot, handoff))) return true;
  }
  return false;
}

function stalePhraseInfo(row) {
  const status = row.status.toLowerCase();
  const text = `${row.where} ${row.claim} ${row.status}`.toLowerCase();
  const phrases = [];
  for (const phrase of ["proof pending", "left for ruling", "left for a ruling", "partly verified"]) {
    if (text.includes(phrase)) phrases.push(phrase);
  }
  if (/\bpending\b/.test(status)) phrases.push("pending");
  return phrases;
}

function ageBasis(row, resolver, publicRoot, handoff) {
  const blame = resolver.blameTime(row.line);
  if (blame !== null) return { time: blame, source: "git blame" };
  const evidenceTokens = extractPathTokens(row)
    .map((entry) => entry.norm)
    .filter((norm) => norm.startsWith("evidence/") || norm.startsWith("archive/"));
  for (const norm of evidenceTokens) {
    const hit = pathHit(pathCandidates(norm, publicRoot, handoff));
    if (hit && !hit.includes("*")) {
      try {
        return { time: statSync(hit).mtimeMs, source: `evidence mtime ${norm}` };
      } catch {
        // continue
      }
    }
  }
  const date = `${row.where} ${row.claim} ${row.status}`.match(DATE_RE);
  if (date) {
    const parsed = Date.parse(`${date[0]}T00:00:00Z`);
    if (Number.isFinite(parsed)) return { time: parsed, source: "row date" };
  }
  return { time: null, source: "unavailable" };
}

function parseBaseline(file, explicit) {
  if (!file) return { ids: new Set(), path: null };
  if (!existsSync(file)) {
    if (explicit) throw new Error(`baseline file does not exist: ${file}`);
    return { ids: new Set(), path: null };
  }
  const ids = new Set();
  for (const raw of splitLines(readFileSync(file, "utf8"))) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    ids.add(line);
  }
  return { ids, path: file };
}

function expandKnownIds(rows) {
  const ids = new Set();
  for (const row of rows) {
    ids.add(row.id);
    if (row.id.includes("/")) {
      const parts = row.id.split("/");
      const match = parts[0].match(/^(.*?)(\d+)$/);
      if (match) {
        ids.add(parts[0]);
        for (const part of parts.slice(1)) {
          if (/^\d+$/.test(part)) ids.add(match[1] + part);
          else ids.add(part);
        }
      }
    }
    const range = row.id.match(/^(.*?)(\d+)(?:\.\.)(\d+)$/);
    if (range) {
      const width = range[2].length;
      for (let n = Number(range[2]); n <= Number(range[3]); n += 1) {
        ids.add(range[1] + String(n).padStart(width, "0"));
      }
    }
  }
  return ids;
}

function taskConsistencyWarnings(rows, handoff) {
  const taskDir = join(handoff, "tasks");
  if (!existsSync(taskDir)) return [];
  const openIds = new Set(rows.filter((row) => !row.parse_error && classifyStatus(row.status).kind === "open").map((row) => row.id));
  if (openIds.size === 0) return [];
  const warnings = [];
  for (const name of readdirSync(taskDir).filter((n) => n.endsWith(".md")).sort()) {
    const text = readFileSync(join(taskDir, name), "utf8");
    if (!/\bRemaining\s*:\s*none\b/i.test(text) && !/### Remaining\s*\n(?:[\s\S]*?)\bnone\b/i.test(text)) continue;
    for (const id of openIds) {
      if (text.includes(id)) warnings.push(`tasks/${name}: advisory: accepted task cites open finding ${id}`);
    }
  }
  return warnings;
}

function runCheck(opts) {
  let publicRoot = opts.root;
  if (!existsSync(publicRoot)) throw new Error(`root directory does not exist: ${publicRoot}`);
  const handoff = handoffRoot(publicRoot);
  if (!handoff) {
    console.log("check-findings: SKIP - handoff root not found (set SIMPLEHARN_HANDOFF or clone the private repo beside this one)");
    return 0;
  }
  const registerPath = join(handoff, REGISTER_NAME);
  if (!existsSync(registerPath)) {
    console.log(`check-findings: SKIP - ${REGISTER_NAME} not found under ${handoff}`);
    return 0;
  }
  const baselinePath = opts.baseline || join(handoff, DEFAULT_BASELINE_NAME);
  const baseline = parseBaseline(baselinePath, Boolean(opts.baseline));
  const text = readFileSync(registerPath, "utf8");
  const rows = parseRows(text);
  const resolver = makeResolver(publicRoot, handoff);
  const violations = [];
  const add = (row, message, category) => violations.push({
    line: row ? row.line : 0,
    id: row ? row.id : REGISTER_NAME,
    message,
    category,
  });

  const ids = expandKnownIds(rows);
  const statusByRow = new Map();
  for (const row of rows) {
    if (row.parse_error) {
      add(row, row.parse_error, "parse");
      continue;
    }
    const status = classifyStatus(row.status);
    statusByRow.set(row, status);
    if (status.kind === "unknown") {
      add(row, `unknown status "${status.prefix}"`, "status");
    }
    if (/accepted\s*\/\s*closed/i.test(row.section) && !CLOSED_KINDS.has(status.kind)) {
      add(row, `row in Accepted / closed section has non-closed status (${status.kind})`, "section");
    }

    const commitRefs = extractCommitRefs(row.status);
    if (status.kind === "fixed" || status.kind === "closed") {
      if (commitRefs.length === 0) {
        if (!(status.kind === "closed" && proofPointerExists(row, publicRoot, handoff))) {
          add(row, `${status.kind} status lacks a commit hash`, "proof");
        }
      }
      for (const ref of commitRefs) {
        const resolved = resolver.resolveCommit(ref.token, ref.hint);
        if (!resolved) {
          add(row, `commit ${ref.token} does not resolve in public/handoff`, "commit");
        } else if (!resolved.ancestor) {
          add(row, `commit ${ref.token} is not an ancestor of HEAD in ${resolved.repo}`, "commit");
        }
      }
    }

    if (["ruled", "accepted", "deferred"].includes(status.kind)) {
      if (!proofPointerExists(row, publicRoot, handoff)) {
        add(row, `${status.kind} status lacks a named ruling/ledger/file pointer`, "proof");
      }
    }

    if (status.kind === "scheduled") {
      const task = extractTaskRef(row.status);
      if (!task) {
        add(row, "scheduled status lacks a task reference", "proof");
      } else if (!existsSync(join(handoff, "tasks", `${task}.md`))) {
        add(row, `scheduled task file tasks/${task}.md does not exist`, "proof");
      }
    }

    const dupTarget = duplicateAnnotation(row);
    if (status.kind === "duplicate-of") {
      if (!dupTarget) add(row, "duplicate-of status lacks a target ID", "proof");
      else if (!ids.has(dupTarget)) add(row, `duplicate-of target ${dupTarget} does not exist`, "duplicate");
    } else if (dupTarget && !ids.has(dupTarget)) {
      add(row, `duplicate-of target ${dupTarget} does not exist`, "duplicate");
    }

    for (const tag of distinctTags(row.raw)) {
      if (NON_TAG_CONTEXTS.has(tag)) continue;
      const resolved = resolver.resolveTag(tag);
      if (!resolved) add(row, `tag "${tag}" does not exist or does not dereference to a commit`, "tag");
    }

    for (const hit of rowPathCheck(row, publicRoot, handoff)) {
      if (hit.status === "missing") {
        add(row, `path "${hit.raw}" does not exist in public/handoff`, "path");
      } else {
        add(row, `line citation "${hit.raw}" has out-of-bounds line(s) ${hit.lines.join(",")} (file has ${hit.count} lines)`, "bounds");
      }
    }

    const phrases = stalePhraseInfo(row);
    if (phrases.length > 0 && status.kind !== "open") {
      const dated = hasDatedPointer(row);
      if (!dated) {
        add(row, `closed row contains unresolved proof-pending phrase: ${phrases.join(", ")}`, "pending");
      } else {
        const basis = ageBasis(row, resolver, publicRoot, handoff);
        if (basis.time !== null) {
          const ageMs = Date.now() - basis.time;
          const latestTag = resolver.latestReleaseTagTime();
          const olderThanTag = latestTag !== null && basis.time < latestTag;
          if (ageMs > STALE_DAYS * DAY_MS || olderThanTag) {
            add(row, `stale proof-pending phrase (${phrases.join(", ")}) older than 30 days or latest release tag (basis: ${basis.source})`, "pending");
          }
        }
      }
    }
  }

  const seenIds = new Map();
  for (const row of rows) {
    if (!seenIds.has(row.id)) seenIds.set(row.id, []);
    seenIds.get(row.id).push(row);
  }
  for (const [id, occurrences] of seenIds) {
    if (occurrences.length > 1) {
      for (const row of occurrences.slice(1)) {
        add(row, `duplicate ID "${id}" (also line ${occurrences[0].line})`, "duplicate");
      }
    }
  }

  const pairMap = new Map();
  for (const row of rows) {
    if (!row.isFull) continue;
    const key = `${normalizeText(row.where)}\n${normalizeText(row.claim)}`;
    if (!key) continue;
    if (!pairMap.has(key)) pairMap.set(key, []);
    pairMap.get(key).push(row);
  }
  for (const [key, occurrences] of pairMap) {
    if (occurrences.length > 1) {
      const annotated = occurrences.some((row) => {
        const target = duplicateAnnotation(row);
        return target && ids.has(target);
      });
      if (annotated) continue;
      for (const row of occurrences.slice(1)) {
        add(row, `duplicate normalized (Where, Claim) pair (also line ${occurrences[0].line})`, "duplicate");
      }
    }
  }

  const commitRows = new Map();
  for (const row of rows) {
    const status = statusByRow.get(row);
    if (!status || (status.kind !== "fixed" && status.kind !== "closed")) continue;
    const seenRow = new Set();
    for (const ref of extractCommitRefs(row.status)) {
      const resolved = resolver.resolveCommit(ref.token, ref.hint);
      const key = resolved ? resolved.full : ref.token;
      if (seenRow.has(key)) continue;
      seenRow.add(key);
      if (!commitRows.has(key)) commitRows.set(key, []);
      commitRows.get(key).push({ row, token: ref.token });
    }
  }
  for (const [commit, occurrences] of commitRows) {
    if (occurrences.length < 2) continue;
    const annotated = occurrences.some(({ row }) => {
      const target = duplicateAnnotation(row);
      return target && ids.has(target);
    });
    if (annotated) continue;
    for (const { row, token } of occurrences.slice(1)) {
      add(row, `duplicate fix commit ${token} (also line ${occurrences[0].row.line})`, "duplicate");
    }
  }

  const kept = violations.filter((v) => !baseline.ids.has(v.id));
  const grandfathered = violations.length - kept.length;
  for (const violation of kept) {
    console.log(`${REGISTER_NAME}:${violation.line}: ${violation.id}: ${violation.message}`);
  }
  for (const warning of taskConsistencyWarnings(rows, handoff)) console.log(warning);

  const checked = `${rows.length} rows checked`;
  const baselineNote = baseline.ids.size > 0 ? `, ${grandfathered} grandfathered` : "";
  if (opts.strict) {
    if (kept.length > 0) {
      console.log(`check-findings: FAIL (${kept.length} violation(s) across ${checked}${baselineNote})`);
      return 1;
    }
    console.log(`check-findings: PASS (${checked}${baselineNote})`);
    return 0;
  }
  if (kept.length > 0) {
    console.log(`check-findings: ADVISORY (${kept.length} violation(s) across ${checked}${baselineNote}; strict mode would FAIL)`);
  } else {
    console.log(`check-findings: PASS (${checked}${baselineNote})`);
  }
  return 0;
}

function distinctTags(raw) {
  const tags = new Set();
  for (const match of raw.matchAll(TAG_RE)) tags.add(match[0]);
  return tags;
}

const parsed = parseArgs(process.argv.slice(2));
if (parsed.error) {
  console.error(`check-findings: ${parsed.error}`);
  process.exit(2);
}
if (parsed.help) {
  printHelp();
  process.exit(0);
}
try {
  process.exit(runCheck(parsed));
} catch (error) {
  console.error(`check-findings: error: ${error.message}`);
  process.exit(2);
}
