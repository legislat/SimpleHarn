// Falsifier tests for the control-page freshness leg of
// scripts/check-doc-facts.mjs (TASK-SHOT-GATE). Plain Node ESM: exit 0 on
// PASS, 1 on any failure. Each case builds a throwaway root from copies of
// the release-fact support files, so the leg is proven on real git history
// while the existing checks 1..9 stay green inside the temp root.

import { chmodSync, cpSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { execFileSync, spawnSync as spawn } from "node:child_process";
import assert from "node:assert/strict";

const here = dirname(fileURLToPath(import.meta.url));
const checker = join(here, "check-doc-facts.mjs");
const repoRoot = join(here, "..");

const GIT_FLAGS = [
  "-c", "user.name=falsifier",
  "-c", "user.email=falsifier@example.invalid",
  "-c", "commit.gpgsign=false",
  "-c", "core.autocrlf=false",
  "-c", "core.hooksPath=.no-hooks",
  "-c", "init.defaultBranch=main",
  "-c", "log.showSignature=false",
];

function git(dir, args) {
  try {
    return execFileSync("git", [...GIT_FLAGS, ...args], {
      cwd: dir,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    }).trim();
  } catch (error) {
    throw new Error(`git ${args.join(" ")} failed: ${error.stderr || error.message}`);
  }
}

// Copies of the real support files keep checks 1..9 green in the temp root,
// so only the new leg can fail a case.
const SUPPORT_FILES = [
  "Cargo.toml",
  "CHANGELOG.md",
  "README.md",
  "docs/reference/COMPATIBILITY.md",
  "tests/webui/fixtures/status.json",
  ".github/workflows/release-facts.yml",
  "scripts/make-public-asset.ps1",
  "docs/assets/control-page.png",
];

const PNG = "docs/assets/control-page.png";
const CONTROL_FAIL = /FAIL docs\/assets\/control-page\.png/;
const TRIP = (window) =>
  `FAIL ${PNG}: expected the image to change together with src/webui in ${window}, actual the window changes src/webui but not the image`;
const MISSING = `FAIL ${PNG}: expected the shipped control-page image, actual file not found`;

function write(dir, rel, text) {
  const target = join(dir, rel);
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, text);
}

// One throwaway root: the support files committed once, then the v1.6.0
// window base. options.tag false ships no tag; options.git false ships no
// repository at all; options.webuiUnderTag also ships a src/webui file
// under the tag, so a case can change that path across the window.
function base(options = {}) {
  const dir = mkdtempSync(join(tmpdir(), "doc-facts-shot-"));
  for (const rel of SUPPORT_FILES) {
    const target = join(dir, rel);
    mkdirSync(dirname(target), { recursive: true });
    cpSync(join(repoRoot, rel), target);
  }
  if (options.webuiUnderTag) write(dir, "src/webui/app.js", "render();\n");
  if (options.git !== false) {
    git(dir, ["init", "-q", "-b", "main"]);
    git(dir, ["add", "-A"]);
    git(dir, ["commit", "-q", "-m", "base"]);
    if (options.tag !== false) git(dir, ["tag", "-a", "v1.6.0", "-m", "v1.6.0"]);
  }
  return dir;
}

function commitWebui(dir) {
  write(dir, "src/webui/app.js", "render();\n");
  git(dir, ["add", "-A"]);
  git(dir, ["commit", "-q", "-m", "tweak the control page"]);
}

function run(args) {
  return spawn(process.execPath, [checker, ...args], { encoding: "utf8" });
}

function out(result) {
  return `${result.stdout || ""}${result.stderr || ""}`;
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

const tempDirs = new Set();
function withBase(body, options) {
  const dir = base(options);
  tempDirs.add(dir);
  try {
    body(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
    tempDirs.delete(dir);
  }
}

try {
  test("an empty window after the tag passes", () => {
    withBase((dir) => {
      git(dir, ["commit", "-q", "--allow-empty", "-m", "empty window"]);
      const result = run(["--root", dir]);
      assert.equal(result.status, 0, out(result));
      assert.doesNotMatch(out(result), CONTROL_FAIL);
      assert.doesNotMatch(out(result), /SKIP control-page freshness/);
    });
  });

  test("a window that changes src/webui without the image fails", () => {
    withBase((dir) => {
      commitWebui(dir);
      const result = run(["--root", dir]);
      assert.equal(result.status, 1, out(result));
      assert.ok(out(result).includes(TRIP("v1.6.0..HEAD")), out(result));
    });
  });

  test("a window that changes src/webui and the image passes", () => {
    withBase((dir) => {
      commitWebui(dir);
      write(dir, PNG, "re-shot control page bytes\n");
      git(dir, ["add", "-A"]);
      git(dir, ["commit", "-q", "-m", "re-shoot the control page"]);
      const result = run(["--root", dir]);
      assert.equal(result.status, 0, out(result));
    });
  });

  test("a window that changes only docs passes", () => {
    withBase((dir) => {
      write(dir, "docs/staging.md", "staged notes\n");
      git(dir, ["add", "-A"]);
      git(dir, ["commit", "-q", "-m", "stage notes"]);
      const result = run(["--root", dir]);
      assert.equal(result.status, 0, out(result));
    });
  });

  test("a deleted image fails with file not found", () => {
    withBase((dir) => {
      rmSync(join(dir, ...PNG.split("/")));
      git(dir, ["add", "-A"]);
      git(dir, ["commit", "-q", "-m", "drop the image"]);
      const result = run(["--root", dir]);
      assert.equal(result.status, 1, out(result));
      assert.ok(out(result).includes(MISSING), out(result));
    });
  });

  test("the tag-time window fails the same way", () => {
    withBase((dir) => {
      commitWebui(dir);
      git(dir, ["tag", "-a", "v1.6.1", "-m", "v1.6.1"]);
      const result = run(["--root", dir]);
      assert.equal(result.status, 1, out(result));
      assert.ok(out(result).includes(TRIP("v1.6.0..v1.6.1")), out(result));
    });
  });

  test("a window whose diff cannot be read fails as unreadable", () => {
    withBase((dir) => {
      write(dir, "src/webui/app.js", "render(); refresh();\n");
      git(dir, ["add", "-A"]);
      git(dir, ["commit", "-q", "-m", "refresh the control page script"]);
      // Remove the base-side loose blob that v1.6.0 references, so the
      // window diff cannot read src/webui. A fresh repo keeps loose
      // objects, and git marks them read-only on Windows.
      const blob = git(dir, ["rev-parse", "v1.6.0:src/webui/app.js"]);
      const loose = join(dir, ".git", "objects", blob.slice(0, 2), blob.slice(2));
      chmodSync(loose, 0o600);
      rmSync(loose);
      const result = run(["--root", dir]);
      assert.equal(result.status, 1, out(result));
      assert.ok(
        out(result).includes(
          `FAIL ${PNG}: expected the window v1.6.0..HEAD to be readable, actual git diff failed`
        ),
        out(result)
      );
    }, { webuiUnderTag: true });
  });

  test("a tree with no previous release tag skips, and says so", () => {
    withBase((dir) => {
      const result = run(["--root", dir]);
      assert.equal(result.status, 0, out(result));
      assert.match(out(result), /SKIP control-page freshness: no previous release tag/);
      assert.doesNotMatch(out(result), CONTROL_FAIL);
    }, { tag: false });
  });

  test("a root that is not a git work tree skips, and says so", () => {
    withBase((dir) => {
      const result = run(["--root", dir]);
      assert.equal(result.status, 0, out(result));
      assert.match(out(result), /SKIP control-page freshness: not a git work tree/);
      assert.doesNotMatch(out(result), CONTROL_FAIL);
    }, { git: false });
  });
} finally {
  for (const dir of tempDirs) rmSync(dir, { recursive: true, force: true });
}

if (failed > 0) {
  console.log(`CHECK-DOC-FACTS TEST FAIL (${failed})`);
  process.exit(1);
}
console.log("CHECK-DOC-FACTS TEST PASS");
process.exit(0);
