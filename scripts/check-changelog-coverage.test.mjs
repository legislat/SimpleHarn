// Falsifier tests for scripts/check-changelog-coverage.mjs (TASK-CHLOG-COVERAGE).
// Plain Node ESM: exit 0 on PASS, 1 on any failure. Each case builds a throwaway
// git repository, so the window walk, the ledger match, and the entry structure
// are proven on real commits instead of on a stubbed commit list.

import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { execFileSync, spawnSync as spawn } from "node:child_process";
import assert from "node:assert/strict";

const here = dirname(fileURLToPath(import.meta.url));
const checker = join(here, "check-changelog-coverage.mjs");
const releaseCheck = join(here, "release-check.ps1");
const releaseFacts = join(here, "..", ".github", "workflows", "release-facts.yml");

const GIT_FLAGS = [
  "-c", "user.name=falsifier",
  "-c", "user.email=falsifier@example.invalid",
  "-c", "commit.gpgsign=false",
  "-c", "core.autocrlf=false",
  "-c", "core.hooksPath=.no-hooks",
  "-c", "init.defaultBranch=main",
  "-c", "log.showSignature=false",
];

const PREP_FIXTURE = "tests/webui/fixtures/status.json";
const BASE_FIXTURE = `{
  "status": {},
  "release": "1.0.0",
  "version": "1.0.0"
}
`;

function pinFixture(source, version) {
  return source
    .replace(/"release": "[^"]*"/, `"release": "${version}"`)
    .replace(/"version": "[^"]*"/, `"version": "${version}"`);
}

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

function write(dir, rel, text) {
  const target = join(dir, rel);
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, text);
}

const V0_ENTRY = `# Changelog

## v1.0.0 - 2026-12-01

### Added

- The first release serves one model.
`;

const RELEASE_ENTRY = `# Changelog

## v1.0.1 - 2026-12-08

Upgrade urgency: LOW for existing deployments.

### Added

- A new serve flag is documented.

### Changed

- A refusal names its blocker.

Fixed: none

Security: none

Tag: \`v1.0.1\`. Commit: \`abc1234\` (release prep).

## v1.0.0 - 2026-12-01

### Added

- The first release serves one model.
`;

// One release window: v1.0.0, then a src change, a Cargo.lock change, an optional
// merged branch change, and the release-prep commit that bumps the crate version,
// writes the entry, and writes the ledger. `finalTag` decides at-tag versus prepare
// mode. The returned hashes let a case edit one ledger row.
function fixture(options = {}) {
  const dir = mkdtempSync(join(tmpdir(), "chlog-cov-"));
  git(dir, ["init", "-q", "-b", "main"]);
  write(dir, "Cargo.toml", '[package]\nname = "simpleharn"\nversion = "1.0.0"\n');
  write(dir, "src/app.rs", "fn main() {}\n");
  write(dir, "scripts/check-changelog-coverage.mjs", "// fixture gate marker\n");
  write(dir, "CHANGELOG.md", V0_ENTRY);
  write(dir, PREP_FIXTURE, BASE_FIXTURE);
  git(dir, ["add", "--", "Cargo.toml", "src/app.rs", "scripts/check-changelog-coverage.mjs", "CHANGELOG.md", PREP_FIXTURE]);
  git(dir, ["commit", "-q", "-m", "base"]);
  git(dir, ["tag", "-a", "v1.0.0", "-m", "v1.0.0"]);

  write(dir, "src/app.rs", "fn main() { serve(); }\n");
  git(dir, ["add", "--", "src/app.rs"]);
  git(dir, ["commit", "-q", "-m", "serve the flag"]);
  const srcCommit = git(dir, ["rev-parse", "HEAD"]);

  write(dir, "Cargo.lock", "version = 3\n");
  git(dir, ["add", "--", "Cargo.lock"]);
  git(dir, ["commit", "-q", "-m", "refresh the lock"]);

  let branchCommit = null;
  if (options.merge) {
    git(dir, ["checkout", "-q", "-b", "side"]);
    write(dir, "src/side.rs", "fn side() {}\n");
    git(dir, ["add", "--", "src/side.rs"]);
    git(dir, ["commit", "-q", "-m", "side work"]);
    branchCommit = git(dir, ["rev-parse", "HEAD"]);
    git(dir, ["checkout", "-q", "main"]);
    git(dir, ["merge", "-q", "--no-ff", "-m", "Merge branch 'side'", "side"]);
  }

  const rows = [`${srcCommit}\tbullet: A new serve flag is documented.\tno`];
  if (branchCommit) rows.push(`${branchCommit}\tbullet: A new serve flag is documented.\tno`);

  // The release-prep commit is the only commit that carries the new crate version, so
  // the checker exempts it: it cannot name its own hash in the ledger.
  write(dir, "Cargo.toml", '[package]\nname = "simpleharn"\nversion = "1.0.1"\n');
  write(dir, "CHANGELOG.md", options.entry ?? RELEASE_ENTRY);
  write(dir, "docs/evidence/coverage-1.0.1.tsv", rows.join("\n") + "\n");
  const prepPaths = ["Cargo.toml", "CHANGELOG.md", "docs/evidence/coverage-1.0.1.tsv"];
  if (options.fixturePrep === "match") {
    write(dir, PREP_FIXTURE, pinFixture(BASE_FIXTURE, "1.0.1"));
    prepPaths.push(PREP_FIXTURE);
  } else if (options.fixturePrep === "wrong") {
    write(dir, PREP_FIXTURE, pinFixture(BASE_FIXTURE, "1.0.2"));
    prepPaths.push(PREP_FIXTURE);
  } else if (options.fixturePrep === "wrongRelease") {
    write(
      dir,
      PREP_FIXTURE,
      pinFixture(BASE_FIXTURE, "1.0.1").replace(/"release": "[^"]*"/, '"release": "1.0.2"')
    );
    prepPaths.push(PREP_FIXTURE);
  } else if (options.fixturePrep === "missingRelease") {
    write(dir, PREP_FIXTURE, BASE_FIXTURE.replace(/"version": "[^"]*"/, '"version": "1.0.1"'));
    prepPaths.push(PREP_FIXTURE);
  } else if (options.fixturePrep === "missingVersion") {
    write(dir, PREP_FIXTURE, BASE_FIXTURE.replace(/"release": "[^"]*"/, '"release": "1.0.1"'));
    prepPaths.push(PREP_FIXTURE);
  } else if (options.fixturePrep === "unrelated") {
    write(dir, PREP_FIXTURE, BASE_FIXTURE.replace('"status": {}', '"status": { "extra": true }'));
    prepPaths.push(PREP_FIXTURE);
  } else if (options.fixturePrep === "extra") {
    write(
      dir,
      PREP_FIXTURE,
      pinFixture(BASE_FIXTURE, "1.0.1").replace('"status": {}', '"status": { "extra": true }')
    );
    prepPaths.push(PREP_FIXTURE);
  } else if (options.fixturePrep === "delete") {
    write(
      dir,
      PREP_FIXTURE,
      pinFixture(BASE_FIXTURE, "1.0.1").replace('  "status": {},\n', "")
    );
    prepPaths.push(PREP_FIXTURE);
  }
  git(dir, ["add", "--", ...prepPaths]);
  git(dir, ["commit", "-q", "-m", "prepare v1.0.1"]);

  if (options.fixtureOnlyCommit) {
    write(dir, PREP_FIXTURE, pinFixture(BASE_FIXTURE, "1.0.1"));
    git(dir, ["add", "--", PREP_FIXTURE]);
    git(dir, ["commit", "-q", "-m", "pin the fixture version alone"]);
  }

  if (options.finalTag !== false) git(dir, ["tag", "-a", "v1.0.1", "-m", "v1.0.1"]);
  return {
    dir,
    srcCommit,
    ledger: join(dir, "docs", "evidence", "coverage-1.0.1.tsv"),
    changelog: join(dir, "CHANGELOG.md"),
  };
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
function withFixture(body, options) {
  const fx = fixture(options);
  tempDirs.add(fx.dir);
  try {
    body(fx);
  } finally {
    rmSync(fx.dir, { recursive: true, force: true });
    tempDirs.delete(fx.dir);
  }
}

try {
  test("a compliant tagged release window passes", () => {
    withFixture((fx) => {
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 0, out(result));
      assert.match(out(result), /CHANGELOG COVERAGE PASS/);
    });
  });

  test("the same window passes before the tag exists", () => {
    withFixture((fx) => {
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 0, out(result));
    }, { finalTag: false });
  });

  test("a tree with no release in flight skips, and says so", () => {
    withFixture((fx) => {
      write(fx.dir, "docs/next.md", "staging for the next release\n");
      git(fx.dir, ["add", "--", "docs/next.md"]);
      git(fx.dir, ["commit", "-q", "-m", "work after the tag"]);
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 0, out(result));
      assert.match(out(result), /CHANGELOG COVERAGE SKIP \(1\)/);
      assert.match(out(result), /no release in flight/);
      assert.doesNotMatch(out(result), /CHANGELOG COVERAGE PASS/);
    });
  });

  test("a stub entry alone fails", () => {
    withFixture((fx) => {
      writeFileSync(fx.changelog, "# Changelog\n\n## v9.9.9 - 2026-01-01\n");
      const result = run(["--root", fx.dir, "--tag", "v9.9.9", "--base", "v1.0.0"]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /no upgrade urgency/);
      assert.match(out(result), /carries no bullet/);
    });
  });

  test("an uncovered src-touching commit fails", () => {
    withFixture((fx) => {
      const text = readFileSync(fx.ledger, "utf8")
        .split("\n")
        .filter((line) => !line.startsWith(fx.srcCommit))
        .join("\n");
      writeFileSync(fx.ledger, text);
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /has no coverage ledger row/);
    });
  });

  test("a missing ledger fails", () => {
    withFixture((fx) => {
      writeFileSync(fx.ledger, "");
      rmSync(fx.ledger);
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /coverage ledger is missing/);
    });
  });

  test("a missing upgrade urgency line fails", () => {
    withFixture((fx) => {
      const text = readFileSync(fx.changelog, "utf8").replace(
        /Upgrade urgency: [^\n]*\n\n/,
        ""
      );
      writeFileSync(fx.changelog, text);
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /no upgrade urgency/);
    });
  });

  test("an Internal section fails", () => {
    withFixture((fx) => {
      const text = readFileSync(fx.changelog, "utf8").replace(
        "Fixed: none",
        "### Internal\n\n- A review sweep ran.\n\nFixed: none"
      );
      writeFileSync(fx.changelog, text);
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /Internal section/);
    });
  });

  test("a non-canonical section name fails", () => {
    withFixture((fx) => {
      const text = readFileSync(fx.changelog, "utf8").replace(
        "Fixed: none",
        "### Notes\n\n- A note.\n\nFixed: none"
      );
      writeFileSync(fx.changelog, text);
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /non-canonical section Notes/);
    });
  });

  test("a missing section declaration fails", () => {
    withFixture((fx) => {
      const text = readFileSync(fx.changelog, "utf8").replace("Security: none\n\n", "");
      writeFileSync(fx.changelog, text);
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /omits Security/);
    });
  });

  test("a breaking row without the word breaking fails", () => {
    withFixture((fx) => {
      const text = readFileSync(fx.ledger, "utf8").replace(
        `${fx.srcCommit}\tbullet: A new serve flag is documented.\tno`,
        `${fx.srcCommit}\tbullet: A new serve flag is documented.\tyes`
      );
      writeFileSync(fx.ledger, text);
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /no bullet says breaking/);
    });
  });

  test("a breaking row with the word breaking passes", () => {
    withFixture((fx) => {
      const ledger = readFileSync(fx.ledger, "utf8").replace(
        `${fx.srcCommit}\tbullet: A new serve flag is documented.\tno`,
        `${fx.srcCommit}\tbullet: A new serve flag is documented.\tyes`
      );
      writeFileSync(fx.ledger, ledger);
      writeFileSync(
        fx.changelog,
        readFileSync(fx.changelog, "utf8").replace(
          "- A refusal names its blocker.",
          "- A refusal names its blocker. This change is breaking."
        )
      );
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 0, out(result));
    });
  });

  test("a non-empty Unreleased section fails a tag", () => {
    withFixture((fx) => {
      writeFileSync(
        fx.changelog,
        readFileSync(fx.changelog, "utf8").replace(
          "## v1.0.1 - 2026-12-08",
          "## Unreleased\n\n- A staged bullet.\n\n## v1.0.1 - 2026-12-08"
        )
      );
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /Unreleased still holds content/);
    });
  });

  test("a non-empty [Unreleased] section fails a tag", () => {
    withFixture((fx) => {
      writeFileSync(
        fx.changelog,
        readFileSync(fx.changelog, "utf8").replace(
          "## v1.0.1 - 2026-12-08",
          "## [Unreleased]\n\n- A staged bullet.\n\n## v1.0.1 - 2026-12-08"
        )
      );
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /Unreleased still holds content/);
    });
  });

  test("an empty Unreleased section passes a tag", () => {
    withFixture((fx) => {
      writeFileSync(
        fx.changelog,
        readFileSync(fx.changelog, "utf8").replace(
          "## v1.0.1 - 2026-12-08",
          "## Unreleased\n\n## v1.0.1 - 2026-12-08"
        )
      );
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 0, out(result));
    });
  });

  test("a merge commit needs no ledger row", () => {
    withFixture((fx) => {
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 0, out(result));
    }, { merge: true });
  });

  test("a ledger row outside the window fails", () => {
    withFixture((fx) => {
      const base = git(fx.dir, ["rev-parse", "v1.0.0"]);
      writeFileSync(fx.ledger, readFileSync(fx.ledger, "utf8") + `${base}\tinternal: stale\tno\n`);
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /outside the window/);
    });
  });

  test("a malformed ledger row fails", () => {
    withFixture((fx) => {
      writeFileSync(fx.ledger, readFileSync(fx.ledger, "utf8") + "deadbeef\n");
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /malformed/);
    });
  });

  test("a repeated ledger row fails", () => {
    withFixture((fx) => {
      const text = readFileSync(fx.ledger, "utf8");
      writeFileSync(fx.ledger, text + text.split("\n")[0] + "\n");
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /repeats/);
    });
  });

  test("a prep commit that also edits Cargo.toml needs a row", () => {
    withFixture((fx) => {
      write(fx.dir, "Cargo.toml", '[package]\nname = "simpleharn"\nversion = "1.0.2"\n\n[dependencies]\nserde = "1"\n');
      writeFileSync(join(fx.dir, "docs", "evidence", "coverage-1.0.2.tsv"), "");
      git(fx.dir, ["add", "--", "Cargo.toml", "docs/evidence/coverage-1.0.2.tsv"]);
      git(fx.dir, ["commit", "-q", "-m", "bump to 1.0.2 and add serde"]);
      git(fx.dir, ["tag", "-a", "v1.0.2", "-m", "v1.0.2"]);
      const result = run(["--root", fx.dir, "--base", "v1.0.1"]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /has no coverage ledger row/);
    });
  });

  test("a prep commit with the matching fixture pin is exempt", () => {
    withFixture((fx) => {
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 0, out(result));
      assert.match(out(result), /CHANGELOG COVERAGE PASS/);
    }, { fixturePrep: "match" });
  });

  test("a Cargo-only prep commit is exempt", () => {
    withFixture((fx) => {
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 0, out(result));
      assert.match(out(result), /CHANGELOG COVERAGE PASS/);
    });
  });

  test("a combined prep commit with matching release and version pins is exempt", () => {
    withFixture((fx) => {
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 0, out(result));
      assert.match(out(result), /CHANGELOG COVERAGE PASS/);
    }, { fixturePrep: "match" });
  });

  test("a wrong release pin needs a row", () => {
    withFixture((fx) => {
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /has no coverage ledger row/);
    }, { fixturePrep: "wrongRelease" });
  });

  test("a missing release pin needs a row", () => {
    withFixture((fx) => {
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /has no coverage ledger row/);
    }, { fixturePrep: "missingRelease" });
  });

  test("a missing version pin needs a row", () => {
    withFixture((fx) => {
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /has no coverage ledger row/);
    }, { fixturePrep: "missingVersion" });
  });

  test("a fixture-only prep commit needs a ledger row", () => {
    withFixture((fx) => {
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /has no coverage ledger row/);
    }, { fixtureOnlyCommit: true });
  });

  test("a fixture pin that does not match the crate version needs a row", () => {
    withFixture((fx) => {
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /has no coverage ledger row/);
    }, { fixturePrep: "wrong" });
  });

  test("a fixture change without the version pin needs a row", () => {
    withFixture((fx) => {
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /has no coverage ledger row/);
    }, { fixturePrep: "unrelated" });
  });

  test("an unrelated fixture change beside the matching pin needs a row", () => {
    withFixture((fx) => {
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /has no coverage ledger row/);
    }, { fixturePrep: "extra" });
  });

  test("a deleted unrelated fixture line beside the matching pin needs a row", () => {
    withFixture((fx) => {
      const result = run(["--root", fx.dir]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /has no coverage ledger row/);
    }, { fixturePrep: "delete" });
  });

  test("a dependency-only Cargo.toml commit needs a row", () => {
    withFixture((fx) => {
      write(fx.dir, "Cargo.toml", '[package]\nname = "simpleharn"\nversion = "1.0.1"\n\n[dependencies]\ntokio = "1"\n');
      writeFileSync(join(fx.dir, "docs", "evidence", "coverage-1.0.2.tsv"), "");
      git(fx.dir, ["add", "--", "Cargo.toml", "docs/evidence/coverage-1.0.2.tsv"]);
      git(fx.dir, ["commit", "-q", "-m", "add tokio without a version bump"]);
      git(fx.dir, ["tag", "-a", "v1.0.2", "-m", "v1.0.2"]);
      const result = run(["--root", fx.dir, "--base", "v1.0.1"]);
      assert.equal(result.status, 1, out(result));
      assert.match(out(result), /has no coverage ledger row/);
    });
  });

  test("a tagged tree without the gate script skips, never passes", () => {
    const dir = mkdtempSync(join(tmpdir(), "chlog-old-"));
    tempDirs.add(dir);
    try {
      git(dir, ["init", "-q", "-b", "main"]);
      write(dir, "Cargo.toml", '[package]\nname = "simpleharn"\nversion = "1.0.0"\n');
      write(dir, "src/app.rs", "fn main() {}\n");
      write(dir, "CHANGELOG.md", V0_ENTRY);
      git(dir, ["add", "--", "Cargo.toml", "src/app.rs", "CHANGELOG.md"]);
      git(dir, ["commit", "-q", "-m", "base"]);
      git(dir, ["tag", "-a", "v1.0.0", "-m", "v1.0.0"]);
      write(dir, "Cargo.toml", '[package]\nname = "simpleharn"\nversion = "1.0.1"\n');
      write(dir, "CHANGELOG.md", RELEASE_ENTRY);
      git(dir, ["add", "--", "Cargo.toml", "CHANGELOG.md"]);
      git(dir, ["commit", "-q", "-m", "ship without the gate"]);
      git(dir, ["tag", "-a", "v1.0.1", "-m", "v1.0.1"]);
      const result = run(["--root", dir]);
      assert.equal(result.status, 0, out(result));
      assert.match(out(result), /predates the changelog coverage gate/);
      assert.doesNotMatch(out(result), /CHANGELOG COVERAGE PASS/);
    } finally {
      rmSync(dir, { recursive: true, force: true });
      tempDirs.delete(dir);
    }
  });

  test("the release check and the tag run both carry the leg", () => {
    assert.match(readFileSync(releaseCheck, "utf8"), /check-changelog-coverage\.mjs/);
    const facts = readFileSync(releaseFacts, "utf8");
    const tagJob = facts.split(/^  release-artifact:/m)[0];
    assert.match(tagJob, /node scripts\/check-changelog-coverage\.mjs/);
  });
} finally {
  for (const dir of tempDirs) rmSync(dir, { recursive: true, force: true });
}

if (failed > 0) {
  console.log(`CHANGELOG COVERAGE TEST FAIL (${failed})`);
  process.exit(1);
}
console.log("CHANGELOG COVERAGE TEST PASS");
