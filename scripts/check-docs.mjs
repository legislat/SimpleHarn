// Documentation checker for durable docs. Node, no external dependencies.
// Rules (docs/DOCS_README.md sections 5 and 6):
//   1. Front matter with the seven required keys. README.md is exempt: it is the
//      storefront page and GitHub renders front matter there as a table (2026-11-05 ruling).
//   2. Relative Markdown links resolve to existing files, and same-page anchors
//      (#name) resolve to a heading whose GitHub slug matches (duplicate headings
//      take -1, -2 suffixes). Cross-file anchors are not checked.
//   3. No author-specific absolute Windows drive paths in durable docs. Documented
//      product defaults in README/reference and exact quoted decisions are allowed.
//      (fail inside code fences too, except for those documented defaults). The
//      shared machine-path ban set in scripts/machine-path-bans.json is enforced
//      here and by scripts/release-check.ps1 alike.
//   4. No duplicate H1.
//   5. Every durable doc is listed in docs/DOCS_README.md by exact path or by a
//      link that resolves to it. An archived page under docs/archive/ is listed
//      in docs/archive/README.md instead, as the archive rule requires.
//   6. No literal DRAFT in a doc whose front matter status is active.
//   7. Repo-relative paths written as inline code or plain prose resolve to
//      existing files. Local-only paths (handoff/, ModelConf/, archive/,
//      base-archive/, .kilo/) are exempt; a path that names a line range keeps
//      its base file. The prose pass is shape-conservative: a letter-leading
//      first segment, no spaces, and an extension or a tracked top-level
//      directory; dated evidence-run names and domains are not repo paths.
//      The historical DESIGN.md is exempt from this rule only: its dated
//      research references are frozen history.
//   8. Semantic cross-check: every measured_attribution wire variant parsed by
//      src/model/mod.rs (the BadAttribution error string) is listed on the
//      measured_attribution line of docs/reference/API.md.
//   9. Review freshness (2026-12-08 ruling): a doc whose review_trigger names
//      release must carry a last_reviewed date at or after the latest v* tag's
//      date. A tree without git or tags skips the rule. Frozen snapshots under
//      docs/evidence/ carry review_trigger: on-edit and are not checked.
//  10. Handoff snapshot budget: the handoff repo's root HANDOFF.md stays within
//      120 lines. Resolution uses scripts/lib/handoff-root.mjs (PowerShell twin
//      beside it): SIMPLEHARN_HANDOFF, then the sibling ../SimpleHarn_handoff,
//      then the legacy <repo>/handoff. An absent root (clean public clone)
//      skips the rule silently; a resolved root must carry HANDOFF.md.
//  11. GOTCHAS tag and bullet format: docs/process/GOTCHAS.md and the handoff
//      root GOTCHAS.md declare a tag prefix list on a `tag prefix from:` line.
//      Every trap bullet starts `- [tag] ... **title**`, and every tag must be
//      declared. Trap truth and semantic quality stay a manual review judgment.
// Usage: node scripts/check-docs.mjs [--root <dir>]
// Not scanned: handoff/* (local), archive/ and base-archive/ (frozen). Every
// durable page inside docs/archive/ is scanned; docs/archive/README.md is its
// index.
//
// Import its resolver from the shared module so check-docs, check-tasks and the
// PowerShell twin never disagree on the handoff root.

import { readFileSync, readdirSync, existsSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { handoffRoot } from "./lib/handoff-root.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));

function parseRoot(argv) {
  let root = null;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--root") {
      const value = argv[i + 1];
      if (!value || value.startsWith("--")) {
        console.error("check-docs: --root needs a directory argument");
        process.exit(2);
      }
      if (root !== null) {
        console.error("check-docs: --root given more than once");
        process.exit(2);
      }
      root = resolve(value);
      i += 1;
    } else if (arg === "--help") {
      console.log("Usage: node scripts/check-docs.mjs [--root <dir>]");
      process.exit(0);
    } else {
      console.error(`check-docs: unknown argument: ${arg}`);
      process.exit(2);
    }
  }
  return root ?? resolve(HERE, "..");
}

const ROOT = parseRoot(process.argv.slice(2));
const INDEX = "docs/DOCS_README.md";
const ARCHIVE_INDEX = "docs/archive/README.md";
const REQUIRED_KEYS = [
  "title", "owner", "status", "audience",
  "source_of_truth_for", "last_reviewed", "review_trigger",
];
const FRONT_MATTER_EXEMPT = new Set(["README.md"]);

const failures = [];
const fail = (path, line, message) => failures.push(`${path}:${line}: ${message}`);

// Exact quoted rulings may contain the operator's paths: the two ledgers are
// exempt from the generic drive rule. The shared machine-path bans below apply
// to every durable doc, exactly as scripts/release-check.ps1 applies them, so
// one machine path can never pass this gate and fail the release check.
const PATH_EXEMPT = new Set([
  "docs/architecture/DECISIONS.md",
  "docs/architecture/DOCTRINE.md",
]);
// The canonical machine-path ban set, read from the one shared file so this
// checker and scripts/release-check.ps1 can never disagree. The author-machine
// root is banned whole: the harness ships no default under it (FR-15).
const MACHINE_PATH_BANS = JSON.parse(
  readFileSync(join(HERE, "machine-path-bans.json"), "utf8")
).bans.map((pattern) => new RegExp(pattern, "i"));
// Documented product defaults: the strata install home and the model-root
// example, both named in README/reference. The match is boundary-anchored: the
// default name must end at a path boundary, so a name continuation (for
// example C:\Strata-nvfp4) is not a documented default and still fails.
// Author-specific paths (for example C:\Users\... or an F:\ model path) are
// not product defaults and still fail.
const PRODUCT_DEFAULT_PATH =
  /(?:C:\\Strata|D:\\Models)(?![A-Za-z0-9_.\-])/i;

function listFiles(relDir) {
  const abs = join(ROOT, relDir);
  if (!existsSync(abs)) return [];
  return readdirSync(abs)
    .filter((n) => n.endsWith(".md"))
    .sort()
    .map((n) => `${relDir}/${n}`.split(sep).join("/"));
}

const candidates = [
  "README.md", "AGENTS.md", "CONTRIBUTING.md", "CHANGELOG.md", "SECURITY.md",
  "CODE_OF_CONDUCT.md", "DESIGN.md", INDEX,
  ...listFiles("docs/archive"), "examples/README.md",
  ...listFiles("docs/process"),
  ...listFiles("docs/architecture"),
  ...listFiles("docs/evidence"),
  ...listFiles("docs/reference"),
];
const docs = candidates.filter((p) => existsSync(join(ROOT, p)));

// Split a document into lines with a flag for "inside a code fence".
function parseLines(text) {
  let inFence = false;
  return text.split(/\r?\n/).map((line, i) => {
    if (/^(```|~~~)/.test(line)) inFence = !inFence;
    return { line, n: i + 1, inFence };
  });
}

function parseFrontMatter(rel, entries) {
  if (!entries.length || entries[0].line.trim() !== "---") {
    fail(rel, 1, "missing front matter block");
    return null;
  }
  const keys = new Map();
  let status = "";
  for (const e of entries.slice(1, entries.length - 1)) {
    if (e.line.trim() === "---") break;
    const m = e.line.match(/^([A-Za-z_][A-Za-z0-9_-]*)\s*:\s*(.*)$/);
    if (m) {
      keys.set(m[1], m[2].trim());
      if (m[1] === "status") status = m[2].trim().toLowerCase();
    }
  }
  return { keys, status };
}

// GitHub heading slugs: lowercase, drop punctuation and symbols (keep word
// characters, spaces, and hyphens), then spaces to hyphens. Duplicate headings
// gain -1, -2 suffixes, as on GitHub.
function headingSlug(text) {
  return text
    .toLowerCase()
    .replace(/[\u2000-\u206F\u2E00-\u2E7F\\'!"#$%&()*+,./:;<=>?@[\]^`{|}~]/g, "")
    .replace(/\s/g, "-");
}

function headingSlugs(entries) {
  const slugs = new Set();
  const counts = new Map();
  for (const e of entries) {
    if (e.inFence) continue;
    const m = e.line.match(/^(#{1,6})\s+(.+?)\s*#*\s*$/);
    if (!m) continue;
    const text = m[2].replace(/\[([^\]]*)\]\([^)]*\)/g, "$1");
    let slug = headingSlug(text);
    const seen = counts.get(slug) || 0;
    if (seen > 0) slug = `${slug}-${seen}`;
    counts.set(headingSlug(text), seen + 1);
    slugs.add(slug);
  }
  return slugs;
}

function checkLinks(rel, entries, slugs) {
  const baseDir = dirname(join(ROOT, rel));
  for (const e of entries) {
    if (e.inFence) continue;
    const re = /\]\(([^)\s]+)(?:\s+"[^"]*")?\)/g;
    let m;
    while ((m = re.exec(e.line)) !== null) {
      let target = m[1];
      if (/^[a-z][a-z0-9+.-]*:/i.test(target)) continue; // http:, mailto:, ...
      if (target.startsWith("#")) {
        const anchor = decodeURIComponent(target.slice(1)).toLowerCase();
        if (!slugs.has(anchor)) {
          fail(rel, e.n, `unresolved same-page anchor: ${target}`);
        }
        continue;
      }
      target = decodeURIComponent(target.split("#")[0]);
      if (target === "") continue;
      if (!existsSync(resolve(baseDir, target))) {
        fail(rel, e.n, `broken relative link: ${m[1]}`);
      }
    }
  }
}

// Rule 7: repo-relative paths in inline code. The set below is the documented
// local-only layer: its paths exist only on the operator machine.
const LOCAL_ONLY_PREFIXES = [
  "handoff/", "ModelConf/", "archive/", "base-archive/", ".kilo/",
  "target/", "node_modules/",
];
const LOCAL_ONLY_FILES = new Set(["HANDOFF.md"]);
const TRACKED_PREFIXES = [
  "docs/", "src/", "tests/", "scripts/", "assets/", "examples/", ".github/",
];
const HAS_EXTENSION = /\.[A-Za-z0-9]{1,6}$/;

function isLocalOnly(target) {
  return LOCAL_ONLY_FILES.has(target) ||
    LOCAL_ONLY_PREFIXES.some((p) => target.startsWith(p));
}

// Rule 7 exemption: the historical design record cites dated local research
// paths that no longer resolve, and its frozen text is never edited to satisfy
// a checker (the review's "stale local-only references are historical by
// design"). Every other rule still applies to it.
const PATH_RULE_EXEMPT = new Set(["DESIGN.md"]);

// Shared shape gate for rule 7. A candidate must be a simple repo-relative
// path: no spaces, no scheme, no drive or backslash, not absolute, not a flag,
// no glob or placeholder, at least one separator, an extension or a tracked
// top-level directory, and not under the exempt local-only layer.
function isPathShape(target) {
  if (target === "" || /\s/.test(target)) return false;
  if (/^[a-z][a-z0-9+.-]*:/i.test(target)) return false; // URL, scheme, or drive
  if (target.includes("\\")) return false; // absolute Windows path
  if (target.startsWith("/") || target.startsWith("-")) return false; // absolute or flag
  if (/[*?<>{}|$]/.test(target)) return false; // glob, placeholder, pipe
  if (!target.includes("/")) return false; // bare names and identifiers
  if (isLocalOnly(target)) return false;
  if (target.endsWith("/")) return false; // a directory reference (policy target)
  const stripped = target.replace(/:\d+(?:-\d+)?$/, ""); // file.rs:120-130
  if (!HAS_EXTENSION.test(stripped) &&
      !TRACKED_PREFIXES.some((p) => stripped.startsWith(p))) return false;
  return true;
}

function checkPathResolves(rel, n, display, target) {
  const stripped = target.replace(/:\d+(?:-\d+)?$/, "");
  const roots = [ROOT, join(ROOT, "src"), join(ROOT, "tests"), join(ROOT, "scripts")];
  if (!roots.some((root) => existsSync(resolve(root, stripped)))) {
    fail(rel, n, `unresolved path reference: ${display}`);
  }
}

// Prose-pass guard: the first segment must start with a letter. That keeps
// dated evidence-run names (for example 2026-11-09-linux-basalt/PROOF.md,
// which point at the private handoff evidence directory) and bare domains
// (quay.io/...) out of the rule. A real top-level repo directory always starts
// with a letter.
const LETTER_FIRST_SEGMENT = /^[A-Za-z][A-Za-z0-9_-]*\//;

function checkInlinePaths(rel, entries) {
  if (PATH_RULE_EXEMPT.has(rel)) return;
  for (const e of entries) {
    if (e.inFence) continue;
    // Inline code spans.
    const re = /`([^`\n]+)`/g;
    let m;
    while ((m = re.exec(e.line)) !== null) {
      const target = m[1].trim();
      if (!isPathShape(target)) continue;
      checkPathResolves(rel, e.n, m[1], target);
    }
    // Plain prose, outside code spans and link targets (rule 2 owns links).
    const prose = e.line
      .replace(/`[^`\n]*`/g, " ")
      .replace(/\]\([^)\s]*(?:\s+"[^"]*")?\)/g, " ");
    for (const raw of prose.split(/\s+/)) {
      const target = raw
        .replace(/^[(\[{<>"'`]+/, "")
        .replace(/[.,;:!?)\]}>;"'`]+$/, "");
      if (!isPathShape(target) || !LETTER_FIRST_SEGMENT.test(target)) continue;
      checkPathResolves(rel, e.n, target, target);
    }
  }
}

// Rule 8: the wire enum for measured_attribution. Three lists must agree:
// the parse arms the parser actually accepts, the BadAttribution error
// string that names them, and the API.md field line. The check compares
// arms to error string first (a new arm without a string update, or a
// string entry no arm accepts, fails here), then demands every arm in the
// API.md line.
function checkAttributionWire() {
  const apiRel = "docs/reference/API.md";
  const srcRel = "src/model/mod.rs";
  const variants = wireAttributionVariants();
  if (!variants) {
    fail(apiRel, 1,
      "wire cross-check: cannot parse the measured_attribution variant list from the BadAttribution error string in src/model/mod.rs");
    return;
  }
  const arms = attributionParseArms();
  if (!arms) {
    fail(srcRel, 1,
      "wire cross-check: cannot parse the measured_attribution parse arms from src/model/mod.rs");
    return;
  }
  const src = readFileSync(join(ROOT, srcRel), "utf8").split(/\r?\n/);
  const armLine = (v) => {
    const n = src.findIndex((l) => l.includes(`"${v}" => Ok(MeasuredAttribution::`));
    return n < 0 ? 1 : n + 1;
  };
  for (const v of variants) {
    if (!arms.includes(v)) {
      fail(srcRel, armLine(v),
        `wire cross-check: the BadAttribution error string lists \`${v}\` but no parse arm accepts it (arms: ${arms.join("|")})`);
    }
  }
  for (const v of arms) {
    if (!variants.includes(v)) {
      fail(srcRel, armLine(v),
        `wire cross-check: parse arm \`${v}\` is missing from the BadAttribution error string (string lists: ${variants.join("|")})`);
    }
  }
  if (!existsSync(join(ROOT, apiRel))) {
    fail(apiRel, 1, "wire cross-check: docs/reference/API.md is missing");
    return;
  }
  const api = readFileSync(join(ROOT, apiRel), "utf8").split(/\r?\n/);
  const start = api.findIndex((l) => /^\s*-\s+`measured_attribution`:/.test(l));
  if (start < 0) {
    fail(apiRel, 1, "wire cross-check: no measured_attribution field line in docs/reference/API.md");
    return;
  }
  let block = api[start];
  for (let i = start + 1; i < api.length && /^\s{2,}\S/.test(api[i]); i += 1) {
    block += " " + api[i];
  }
  for (const v of arms) {
    if (!new RegExp(`\\b${v}\\b`).test(block)) {
      fail(apiRel, start + 1,
        `wire cross-check: API.md measured_attribution list is missing the wire variant \`${v}\` (src/model/mod.rs parses ${arms.join("|")})`);
    }
  }
}

// The parse arms: string literals the attribution parser answers with Ok.
// This is the wire truth; the error string and the API.md line are checked
// against it.
function attributionParseArms() {
  const srcRel = "src/model/mod.rs";
  if (!existsSync(join(ROOT, srcRel))) return null;
  const src = readFileSync(join(ROOT, srcRel), "utf8");
  const arms = [...src.matchAll(/"([a-z_]+)"\s*=>\s*Ok\(MeasuredAttribution::/g)].map((m) => m[1]);
  return arms.length > 0 ? [...new Set(arms)] : null;
}

function wireAttributionVariants() {
  const srcRel = "src/model/mod.rs";
  if (!existsSync(join(ROOT, srcRel))) return null;
  const src = readFileSync(join(ROOT, srcRel), "utf8");
  const at = src.indexOf("BadAttribution");
  if (at < 0) return null;
  const errors = [...src.slice(0, at).matchAll(/#\[error\("([^"]+)"\)\]/g)];
  const last = errors[errors.length - 1];
  const list = last && last[1].match(/is not one of ([A-Za-z0-9_]+(?:\|[A-Za-z0-9_]+)+)/);
  return list ? list[1].split("|") : null;
}

// Rule 11: GOTCHAS tag list and bullet format. The declaration line names the
// allowed tags. Each trap bullet carries a prefix tag or tags and a bold title.
// Trap truth and writing quality stay manual review judgments.
const TAG_RE = /\[([a-z][a-z0-9_-]*)\]/g;
const TAG_PREFIX_RE = /^- ((?:\[[a-z][a-z0-9_-]*\])+) /;
const TITLE_RE = /^\*\*/;

function checkGotchas(rel, entries) {
  let declared = null;
  let declLine = 0;
  for (const e of entries) {
    if (e.inFence) continue;
    const m = e.line.match(/tag prefix from:\s*(.*)$/i);
    if (m) {
      const tags = [...m[1].matchAll(TAG_RE)].map((x) => x[1]);
      if (tags.length === 0) {
        fail(rel, e.n, "GOTCHAS tag declaration lists no tags");
        return;
      }
      declared = new Set(tags);
      declLine = e.n;
      break;
    }
  }
  if (!declared) {
    fail(rel, 1, "GOTCHAS missing `tag prefix from:` declaration line");
    return;
  }
  let traps = 0;
  for (const e of entries) {
    if (e.inFence || !e.line.startsWith("- ")) continue;
    traps += 1;
    const m = e.line.match(TAG_PREFIX_RE);
    if (!m) {
      if (/\[[a-z][a-z0-9_-]*\]/.test(e.line)) {
        fail(rel, e.n, "GOTCHAS trap tag prefix is displaced or malformed (must start with - [tag])");
      } else {
        fail(rel, e.n, `GOTCHAS trap bullet has no tag prefix (declared at line ${declLine})`);
      }
      continue;
    }
    for (const tag of [...m[1].matchAll(TAG_RE)].map((x) => x[1])) {
      if (!declared.has(tag)) {
        fail(rel, e.n,
          `GOTCHAS trap uses undeclared tag [${tag}] (declared: ${[...declared].map((t) => `[${t}]`).join(" ")})`);
      }
    }
    const rest = e.line.slice(m[0].length);
    if (!TITLE_RE.test(rest)) {
      fail(rel, e.n, "GOTCHAS trap bullet must start with a bold **title** after the tag prefix");
    }
  }
  if (traps === 0) fail(rel, 1, "GOTCHAS has no trap bullets");
}

const indexText = existsSync(join(ROOT, INDEX))
  ? readFileSync(join(ROOT, INDEX), "utf8")
  : "";
if (indexText === "") fail(INDEX, 1, "documentation index is missing; coverage cannot be checked");

const archiveIndexText = existsSync(join(ROOT, ARCHIVE_INDEX))
  ? readFileSync(join(ROOT, ARCHIVE_INDEX), "utf8")
  : "";

// Exact index coverage: every link target in an index, resolved against that
// index file's directory. A plain full-path string in the index text also
// counts; a bare filename no longer does (substring matching hid orphans).
// Plain-path matches are token-bounded, so `old.md` cannot match inside
// `gold.md` or a longer path.
function indexResolvedLinks(text, indexRel) {
  const resolved = new Set();
  if (text === "") return resolved;
  const indexDir = dirname(join(ROOT, indexRel));
  for (const e of parseLines(text)) {
    if (e.inFence) continue;
    const re = /\]\(([^)\s]+)(?:\s+"[^"]*")?\)/g;
    let m;
    while ((m = re.exec(e.line)) !== null) {
      let target = m[1];
      if (/^[a-z][a-z0-9+.-]*:/i.test(target)) continue;
      target = decodeURIComponent(target.split("#")[0]);
      if (target === "") continue;
      const abs = resolve(indexDir, target);
      const relTarget = relative(ROOT, abs).split(sep).join("/");
      if (!relTarget.startsWith("..")) resolved.add(relTarget);
    }
  }
  return resolved;
}

const indexResolved = indexResolvedLinks(indexText, INDEX);
const archiveResolved = indexResolvedLinks(archiveIndexText, ARCHIVE_INDEX);

// Path-token match: the token must stand alone, not sit inside a longer
// path/filename (letter, digit, underscore, dot, hyphen, or slash neighbor).
function pathTokenPresent(text, token) {
  const escaped = token.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(
    `(?:^|[^A-Za-z0-9_.\\-/])${escaped}(?:$|[^A-Za-z0-9_.\\-/])`
  ).test(text);
}

// 9. Review freshness. The latest release tag sets the since date. A tree
// without git or a v* tag skips the rule, so a public clone and a fixture run
// never fail on it.
const gitQuiet = (args) => {
  const result = spawnSync("git", args, { cwd: ROOT, encoding: "utf8" });
  return result.error || result.status !== 0 ? "" : (result.stdout || "").trim();
};
const latestTag = gitQuiet(["describe", "--tags", "--abbrev=0", "--match", "v[0-9]*"]);
const latestTagDate = latestTag ? gitQuiet(["log", "-1", "--format=%cs", latestTag]) : "";

for (const rel of docs) {
  const text = readFileSync(join(ROOT, rel), "utf8");
  const entries = parseLines(text);

  // 1. Front matter. README.md is exempt (storefront page); its status is active.
  const exempt = FRONT_MATTER_EXEMPT.has(rel);
  const fm = exempt ? { keys: new Map(), status: "active" } : parseFrontMatter(rel, entries);
  if (exempt || fm) {
    if (!exempt) {
      for (const key of REQUIRED_KEYS) {
        if (!fm.keys.has(key)) fail(rel, 1, `front matter missing key: ${key}`);
      }
    }

    // 6. DRAFT ban on active docs (literal, case-sensitive, outside code fences).
    if (fm.status === "active") {
      for (const e of entries) {
        if (!e.inFence && e.line.includes("DRAFT")) {
          fail(rel, e.n, "literal DRAFT in a doc whose status is active");
        }
      }
    }

    // 9. Review freshness: a release-triggered doc reviewed before the latest
    // tag fails, and a release-triggered doc with no checkable date fails too.
    // The date is a string compare; both sides are YYYY-MM-DD.
    if (latestTagDate) {
      const trigger = fm.keys.get("review_trigger") || "";
      const reviewed = fm.keys.get("last_reviewed") || "";
      if (/release/i.test(trigger)) {
        if (!/^\d{4}-\d{2}-\d{2}$/.test(reviewed)) {
          fail(
            rel,
            1,
            `last_reviewed "${reviewed}" is not a YYYY-MM-DD date; a release-triggered doc needs a checkable date`
          );
        } else if (reviewed < latestTagDate) {
          fail(
            rel,
            1,
            `last_reviewed ${reviewed} predates the latest release tag ${latestTag} (${latestTagDate}); review the doc and bump the date`
          );
        }
      }
    }
  }

  // 2. Relative links and same-page anchors.
  checkLinks(rel, entries, headingSlugs(entries));

  // 7. Repo-relative paths in inline code.
  checkInlinePaths(rel, entries);

  // 3. Machine paths, code fences included. The shared ban set first: every
  //    durable doc, ruling copies included, exactly like release-check.ps1.
  //    Then the generic drive rule: it rejects author-specific paths on any
  //    drive, exempts the exact ruling copies, and allows the documented
  //    product defaults.
  entries.forEach((e) => {
    for (const ban of MACHINE_PATH_BANS) {
      if (ban.test(e.line)) {
        fail(rel, e.n, `machine path in durable doc (shared ban ${ban.source})`);
        break;
      }
    }
  });
  if (!PATH_EXEMPT.has(rel)) {
    entries.forEach((e) => {
      const m = e.line.match(/(^|[^A-Za-z0-9])([A-Za-z]):[\\/]/);
      if (m && !PRODUCT_DEFAULT_PATH.test(e.line)) {
        fail(rel, e.n, `absolute Windows path in durable doc: ${m[2]}:\\...`);
      }
      const home = e.line.match(/\/(?:home|Users)\/[A-Za-z0-9._-]+\//);
      if (home && !/\/(?:home|Users)\/(?:you|user|username)\//.test(home[0])) {
        fail(rel, e.n, `author home path in durable doc: ${home[0]}`);
      }
    });
  }

  // 4. Single H1 outside code fences.
  const h1s = entries.filter((e) => !e.inFence && /^#\s+\S/.test(e.line));
  for (const e of h1s.slice(1)) {
    fail(rel, e.n, `duplicate H1 (first H1 is line ${h1s[0].n})`);
  }

  // 5. Index coverage: the index lists every durable doc by exact path, by a
  //    link that resolves to it, or by a bounded docs-relative path token. The
  //    index itself cannot list itself. Archived pages use the archive index;
  //    every path match is token-bounded, never a bare substring.
  if (rel !== INDEX && indexText !== "") {
    if (rel.startsWith("docs/archive/") && rel !== ARCHIVE_INDEX) {
      const archiveRel = rel.slice("docs/archive/".length);
      const listed = archiveResolved.has(rel) ||
        pathTokenPresent(archiveIndexText, rel) ||
        pathTokenPresent(archiveIndexText, archiveRel);
      if (!listed) {
        fail(rel, 1,
          `orphan archive doc: not listed in ${ARCHIVE_INDEX} by exact path or resolving link`);
      }
    } else {
      const docsRel = rel.startsWith("docs/") ? rel.slice("docs/".length) : null;
      const listed = indexResolved.has(rel) ||
        pathTokenPresent(indexText, rel) ||
        (docsRel !== null && pathTokenPresent(indexText, docsRel));
      if (!listed) {
        fail(rel, 1, `orphan doc: not listed in ${INDEX} by exact path or resolving link`);
      }
    }
  }

  // 11. GOTCHAS tag and format rules.
  if (rel === "docs/process/GOTCHAS.md") checkGotchas(rel, entries);
}

// 10. Handoff snapshot budget and GOTCHAS format. Resolution is shared with
// scripts/lib/handoff-root.mjs and its PowerShell twin: SIMPLEHARN_HANDOFF,
// sibling ../SimpleHarn_handoff, then legacy <repo>/handoff. An absent root
// (clean public clone) skips silently; a resolved root must carry HANDOFF.md.
const HANDOFF_BUDGET = 120;
const handoffRootDir = handoffRoot(ROOT);
if (handoffRootDir) {
  const handoffSnapshot = join(handoffRootDir, "HANDOFF.md");
  if (!existsSync(handoffSnapshot)) {
    fail(handoffSnapshot, 1, "handoff root resolved but HANDOFF.md is missing");
  } else {
    const lines = readFileSync(handoffSnapshot, "utf8").split(/\r?\n/);
    if (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
    if (lines.length > HANDOFF_BUDGET) {
      fail(handoffSnapshot, 1,
        `handoff snapshot exceeds its ${HANDOFF_BUDGET}-line budget: ${lines.length} lines`);
    }
  }
  const handoffGotchas = join(handoffRootDir, "GOTCHAS.md");
  if (existsSync(handoffGotchas)) {
    checkGotchas(handoffGotchas, parseLines(readFileSync(handoffGotchas, "utf8")));
  }
}

checkAttributionWire();

for (const f of failures) console.log(f);
if (failures.length > 0) {
  console.log(`check-docs: FAIL (${failures.length})`);
  process.exit(1);
}
console.log(`check-docs: PASS (${docs.length} durable docs checked)`);
