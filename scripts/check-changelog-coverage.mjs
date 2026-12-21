// Changelog coverage and structure gate (TASK-CHLOG-COVERAGE). Node ESM, built-in
// modules only. Rules and their rationale live in docs/process/VERIFICATION.md and
// docs/process/GIT_WORKFLOW.md; this file owns the exact implementation.
//
// Checks:
//   1. the release window: non-merge commits from the previous tag to the release
//      that touch src/, tests/, or Cargo.toml (Cargo.lock stays outside);
//   2. the coverage ledger docs/evidence/coverage-<version>.tsv: one row per window
//      commit, tab-separated hash, marker ("bullet: <label>" or "internal: <reason>"),
//      and breaking as yes or no;
//   3. the entry structure for the release: an Upgrade urgency line, at least one
//      bullet, canonical Keep a Changelog section names only, no Internal section, a
//      "<Section>: none" declaration for each unused section of Added, Changed, Fixed,
//      and Security, and the word breaking in a bullet for every breaking yes row;
//   4. an empty "## Unreleased" section at tag time.
//
// Mode: the tag run is the run whose HEAD is exactly the release tag, the shape of
// release step 7 and of the tag facts job. Without that tag the run prepares a release
// and derives the tag from the Cargo.toml version, so -Prepare in
// scripts/release-check.ps1 needs no flag. A hotfix prepare passes --tag, because
// Cargo.toml cannot carry the fourth tag segment.
//
// Two states SKIP with a named reason instead of passing or failing: a tag whose tree
// predates this script predates the gate, and a tree that sits on no tag while its
// derived tag is already shipped holds no release in flight. Every tag that carries this
// script is enforced, so the next tag is the first one that must hold a ledger.
//
// Usage: node scripts/check-changelog-coverage.mjs
//          [--root <dir>] [--tag <vX.Y.Z>] [--base <ref>] [--ledger <path>]

import { existsSync, readFileSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";
import { isDeepStrictEqual } from "node:util";

const HERE = dirname(fileURLToPath(import.meta.url));

function parseArgs(argv) {
  const opts = { root: resolve(HERE, "..") };
  for (let i = 0; i < argv.length; i += 1) {
    const key = argv[i];
    if (!key.startsWith("--")) throw new Error(`unexpected argument: ${key}`);
    const value = argv[i + 1];
    if (key !== "--root" && key !== "--tag" && key !== "--base" && key !== "--ledger") {
      throw new Error(`unknown flag: ${key}`);
    }
    if (!value) throw new Error(`${key} needs a value`);
    opts[key.slice(2)] = value;
    i += 1;
  }
  opts.root = resolve(opts.root);
  if (opts.ledger) opts.ledger = resolve(opts.ledger);
  return opts;
}

let opts;
try {
  opts = parseArgs(process.argv.slice(2));
} catch (error) {
  console.log(`FAIL changelog coverage check cannot run: ${error.message}`);
  console.log("CHANGELOG COVERAGE FAIL (1)");
  process.exit(1);
}

const ROOT = opts.root;
const WATCHED = ["src", "tests", "Cargo.toml"];
const PREP_FIXTURE = "tests/webui/fixtures/status.json";
const CANONICAL = new Set(["Added", "Changed", "Deprecated", "Removed", "Fixed", "Security"]);
const REQUIRED = ["Added", "Changed", "Fixed", "Security"];
const SELF = "scripts/check-changelog-coverage.mjs";

const notes = [];
let failCount = 0;
let legSkipped = false;

function pass(message) {
  console.log(`PASS ${message}`);
}

function fail(message) {
  failCount += 1;
  console.log(`FAIL ${message}`);
}

function skip(message) {
  notes.push(message);
  console.log(`SKIP ${message}`);
}

function git(args, allowFail = false) {
  const result = spawnSync(
    "git",
    ["-c", "log.showSignature=false", "-c", "core.quotepath=false", ...args],
    {
      cwd: ROOT,
      encoding: "utf8",
      env: { ...process.env, GIT_OPTIONAL_LOCKS: "0" },
    }
  );
  if (result.status !== 0) {
    if (allowFail) return null;
    throw new Error(`git ${args.join(" ")} failed: ${(result.stderr || result.stdout || "").trim()}`);
  }
  return (result.stdout || "").replace(/\r\n/g, "\n");
}

const posix = (p) => p.split(sep).join("/");

function readRepo(rel) {
  const abs = join(ROOT, rel);
  return existsSync(abs) ? readFileSync(abs, "utf8").replace(/\r\n/g, "\n") : null;
}

function crateVersion() {
  const cargo = readRepo("Cargo.toml");
  const m = cargo && cargo.match(/^\s*version\s*=\s*"([^"]+)"/m);
  return m ? m[1] : null;
}

function tagExists(tag) {
  return git(["rev-parse", "-q", "--verify", `refs/tags/${tag}`], true) !== null;
}

function latestTag(ref) {
  return (git(["describe", "--tags", "--abbrev=0", "--match", "v[0-9]*", ...(ref ? [ref] : [])], true) || "").trim() || null;
}

function tagOnHead() {
  return (git(["describe", "--tags", "--exact-match", "--match", "v*", "HEAD"], true) || "").trim() || null;
}

function commitOf(ref) {
  return (git(["rev-parse", "--verify", `${ref}^{commit}`], true) || "").trim() || null;
}

function predatesGate(ref) {
  return git(["cat-file", "-e", `${ref}^{commit}:${SELF}`], true) === null;
}

// The window list: every non-merge commit in base..head whose diff touches a watched
// path, with the watched paths and the subject. --full-history keeps a path-scoped
// history walk from pruning a commit that changed a watched file.
function windowCommits(range) {
  const raw = git(["log", "--full-history", "--no-merges", "--reverse", "--format=%x01%H%x02%s", "--name-only", range, "--", ...WATCHED]);
  const commits = [];
  let current = null;
  for (const line of raw.split("\n")) {
    if (line.startsWith("\x01")) {
      const body = line.slice(1);
      const at = body.indexOf("\x02");
      current = { hash: body.slice(0, at), subject: body.slice(at + 1), paths: [] };
      commits.push(current);
    } else if (line.trim() !== "" && current) {
      current.paths.push(line.trim());
    }
  }
  return commits.filter((c) => c.paths.length > 0);
}

function addedDiffLines(commitHash, path) {
  const diff = git(["show", "--format=", "--unified=0", commitHash, "--", path]);
  return diff.split(/\r?\n/).filter((line) => line.startsWith("+") && !line.startsWith("+++"));
}

function removedDiffLines(commitHash, path) {
  const diff = git(["show", "--format=", "--unified=0", commitHash, "--", path]);
  return diff.split(/\r?\n/).filter((line) => line.startsWith("-") && !line.startsWith("---"));
}

function fixtureJsonAt(commitHash, parent = false) {
  const ref = parent ? `${commitHash}^` : commitHash;
  const raw = git(["show", `${ref}:${PREP_FIXTURE}`], true);
  if (raw === null) return null;
  try {
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? parsed : null;
  } catch {
    return null;
  }
}

function fixtureOnlyMovesPins(commit, version) {
  const added = addedDiffLines(commit.hash, PREP_FIXTURE);
  const removed = removedDiffLines(commit.hash, PREP_FIXTURE);
  if (added.length === 0) return false;

  const addedPin = new RegExp(
    `^\\+\\s*"(release|version)"\\s*:\\s*"${escapeRe(version)}"\\s*,?\\s*$`
  );
  const removedPin = /^-\s*"(release|version)"\s*:\s*"[^"]+"\s*,?\s*$/;
  const addedFields = [];
  for (const line of added) {
    const match = addedPin.exec(line);
    if (!match) return false;
    addedFields.push(match[1]);
  }
  const removedFields = [];
  for (const line of removed) {
    const match = removedPin.exec(line);
    if (!match) return false;
    removedFields.push(match[1]);
  }

  const parent = fixtureJsonAt(commit.hash, true);
  const target = fixtureJsonAt(commit.hash, false);
  if (!parent || !target) return false;
  if (target.version !== version) return false;
  if (
    (Object.prototype.hasOwnProperty.call(parent, "release") ||
      Object.prototype.hasOwnProperty.call(target, "release")) &&
    target.release !== version
  ) {
    return false;
  }

  for (const field of ["release", "version"]) {
    const parentHas = Object.prototype.hasOwnProperty.call(parent, field);
    const addedCount = addedFields.filter((name) => name === field).length;
    const removedCount = removedFields.filter((name) => name === field).length;
    if (parentHas) {
      if (removedCount > 1 || addedCount !== removedCount) return false;
    } else if (removedCount !== 0 || addedCount > 1) {
      return false;
    }
  }

  const keys = new Set([...Object.keys(parent), ...Object.keys(target)]);
  for (const key of keys) {
    if (key === "release" || key === "version") continue;
    if (!isDeepStrictEqual(parent[key], target[key])) return false;
  }
  return true;
}

function isPrepCommit(commit, version) {
  const paths = commit.paths;
  const cargoOnly = paths.length === 1 && paths[0] === "Cargo.toml";
  const cargoAndFixture =
    paths.length === 2 && paths.includes("Cargo.toml") && paths.includes(PREP_FIXTURE);
  if (!cargoOnly && !cargoAndFixture) return false;
  const wanted = new RegExp(`^\\+\\s*version\\s*=\\s*"${escapeRe(version)}"\\s*$`);
  const cargoAdded = addedDiffLines(commit.hash, "Cargo.toml");
  if (!(cargoAdded.length > 0 && cargoAdded.every((line) => wanted.test(line)))) return false;
  if (cargoAndFixture && !fixtureOnlyMovesPins(commit, version)) return false;
  return true;
}

function parseLedger(path, rel) {
  if (!existsSync(path)) {
    fail(`coverage ledger is missing: ${rel}`);
    return null;
  }
  const rows = new Map();
  const lines = readFileSync(path, "utf8").replace(/\r\n/g, "\n").split("\n");
  lines.forEach((line, index) => {
    const n = index + 1;
    if (line.trim() === "" || line.trim().startsWith("#")) return;
    const fields = line.split("\t");
    if (fields.length !== 3) {
      fail(`ledger line ${n} is malformed: expected three tab-separated columns`);
      return;
    }
    const [hashRaw, marker, breakingRaw] = fields.map((f) => f.trim());
    if (!/^[0-9a-f]{7,40}$/i.test(hashRaw)) {
      fail(`ledger line ${n} is malformed: "${hashRaw}" is not a commit hash`);
      return;
    }
    if (!/^(bullet|internal): \S/.test(marker)) {
      fail(`ledger line ${n} is malformed: the marker must be "bullet: <label>" or "internal: <reason>"`);
      return;
    }
    const breaking = breakingRaw.toLowerCase();
    if (breaking !== "yes" && breaking !== "no") {
      fail(`ledger line ${n} is malformed: breaking must be yes or no`);
      return;
    }
    const full = commitOf(`${hashRaw}^{commit}`);
    if (!full) {
      fail(`ledger line ${n} names an unknown commit: ${hashRaw}`);
      return;
    }
    if (rows.has(full)) {
      fail(`ledger line ${n} repeats commit ${hashRaw}`);
      return;
    }
    rows.set(full, { hash: full, marker, breaking, line: n });
  });
  return rows;
}

function sectionOf(changelog, headingRe) {
  if (changelog === null) return null;
  const lines = changelog.split("\n");
  const start = lines.findIndex((l) => headingRe.test(l));
  if (start < 0) return null;
  const body = [];
  for (let i = start + 1; i < lines.length; i += 1) {
    if (/^## /.test(lines[i])) break;
    body.push(lines[i]);
  }
  return { title: lines[start], body };
}

const escapeRe = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

function main() {
  const version = crateVersion();
  if (!version) {
    fail("Cargo.toml declares no version");
    return finish();
  }

  const onTag = tagOnHead();
  const releaseTag = opts.tag || onTag || `v${version}`;
  const releaseVersion = releaseTag.replace(/^v/, "");
  const tagShipped = tagExists(releaseTag);
  // The tag run: HEAD is exactly the release tag, which is what release step 7 and the
  // tag facts job see. A prepare run has no such tag yet. A tree that sits on no tag
  // while its derived tag is already shipped holds no release in flight.
  const tagIsHead = onTag !== null && onTag === releaseTag;
  if (!tagIsHead && tagShipped && !opts.tag) {
    legSkipped = true;
    skip(`no release in flight: ${releaseTag} is already tagged and HEAD is not that tag; bump the crate version or pass --tag`);
    return finish();
  }

  let baseRef = opts.base;
  if (!baseRef) baseRef = tagShipped ? latestTag(`${releaseTag}^`) : latestTag(null);
  if (!baseRef) {
    fail(`no previous tag before ${releaseTag}: pass --base <ref> for a first release`);
    return finish();
  }
  const headRef = tagShipped ? releaseTag : "HEAD";

  if (tagShipped && predatesGate(releaseTag)) {
    legSkipped = true;
    skip(`${releaseTag} predates the changelog coverage gate: it carries no ${SELF}`);
    return finish();
  }

  const window = windowCommits(`${baseRef}..${headRef}`);
  pass(`window ${baseRef}..${headRef}: ${window.length} commit(s) touch src, tests, or Cargo.toml`);

  const ledgerRel = opts.ledger
    ? posix(relative(ROOT, opts.ledger))
    : `docs/evidence/coverage-${releaseVersion}.tsv`;
  const ledgerPath = opts.ledger || join(ROOT, "docs", "evidence", `coverage-${releaseVersion}.tsv`);
  const rows = parseLedger(ledgerPath, ledgerRel);

  if (rows) {
    const prepExempt = new Set(
      window.filter((c) => isPrepCommit(c, releaseVersion)).map((c) => c.hash)
    );
    const uncovered = window.filter((c) => !rows.has(c.hash) && !prepExempt.has(c.hash));
    for (const commit of uncovered) {
      fail(`${commit.hash.slice(0, 8)} (${commit.subject}) has no coverage ledger row`);
    }
    const inWindow = new Set(window.map((c) => c.hash));
    for (const [hash, row] of rows) {
      if (!inWindow.has(hash)) {
        fail(`ledger line ${row.line} names a commit outside the window ${baseRef}..${headRef}: ${hash.slice(0, 8)}`);
      }
    }
    if (uncovered.length === 0) {
      pass(`coverage ledger covers ${window.length - prepExempt.size} window commit(s)`);
    }
  }

  const entry = sectionOf(readRepo("CHANGELOG.md"), new RegExp(`^## ${escapeRe(releaseTag)}(\\s|$)`));
  if (!entry) {
    fail(`CHANGELOG.md carries no entry for ${releaseTag}`);
    return finish();
  }
  checkEntry(entry, rows, releaseTag);

  if (tagIsHead) {
    const staging = sectionOf(readRepo("CHANGELOG.md"), /^## (?:Unreleased|\[Unreleased\])(\s|$)/);
    if (staging) {
      const content = staging.body.filter(
        (l) => l.trim() !== "" && !/^#{1,6} /.test(l)
      );
      if (content.length > 0) {
        fail("## Unreleased still holds content at tag time: stamp it into the dated entry");
      } else {
        pass("## Unreleased is empty at tag time");
      }
    }
  }

  return finish();
}

function checkEntry(entry, rows, releaseTag) {
  const text = entry.body.join("\n");
  const bullets = entry.body.filter((l) => /^-\s/.test(l));
  const sections = [...text.matchAll(/^### (.+?)\s*$/gm)].map((m) => m[1]);

  if (!/^Upgrade urgency:/m.test(text)) {
    fail(`entry for ${releaseTag} names no upgrade urgency: add an "Upgrade urgency:" line`);
  } else {
    pass(`entry for ${releaseTag} names its upgrade urgency`);
  }

  if (bullets.length === 0) {
    fail(`entry for ${releaseTag} carries no bullet`);
  } else {
    pass(`entry for ${releaseTag} carries ${bullets.length} bullet(s)`);
  }

  if (sections.includes("Internal")) {
    fail(`entry for ${releaseTag} carries an Internal section: internal work stays out of the entry`);
  }
  for (const name of sections) {
    if (name !== "Internal" && !CANONICAL.has(name)) {
      fail(`entry for ${releaseTag} uses the non-canonical section ${name}`);
    }
  }
  if (!sections.includes("Internal")) pass(`entry for ${releaseTag} carries no Internal section`);

  let declared = true;
  for (const name of REQUIRED) {
    if (sections.includes(name)) continue;
    if (!new RegExp(`^${name}: none\\b`, "m").test(text)) {
      fail(`entry for ${releaseTag} omits ${name} without a "${name}: none" declaration`);
      declared = false;
    }
  }
  if (declared) pass(`entry for ${releaseTag} declares every unused required section`);

  const breakingRows = rows ? [...rows.values()].filter((row) => row.breaking === "yes") : [];
  const saysBreaking = bullets.some((b) => /\bbreaking\b/i.test(b));
  for (const row of breakingRows) {
    if (!saysBreaking) {
      fail(`ledger marks ${row.hash.slice(0, 8)} breaking but no bullet says breaking`);
    }
  }
  if (rows) {
    if (breakingRows.length === 0 || saysBreaking) {
      pass("every breaking row is named in a bullet");
    }
  }
}

function finish() {
  if (failCount > 0) {
    console.log(`CHANGELOG COVERAGE FAIL (${failCount})`);
    process.exit(1);
  }
  if (legSkipped) {
    console.log(`CHANGELOG COVERAGE SKIP (1): ${notes[0]}`);
    process.exit(0);
  }
  console.log("CHANGELOG COVERAGE PASS");
  process.exit(0);
}

try {
  main();
} catch (error) {
  console.log(`FAIL changelog coverage check cannot run: ${error.message}`);
  console.log("CHANGELOG COVERAGE FAIL (1)");
  process.exit(1);
}
