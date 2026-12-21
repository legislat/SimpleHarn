// Falsifier tests for scripts/check-findings.mjs (TASK-CHECK-FINDINGS-01).
// Plain Node ESM: exit 0 on PASS, 1 on any failure. Each case builds throwaway
// public and handoff git repositories, so commits, ancestry, tags, blame, paths,
// line bounds, duplicates, stale phrases, sections, baselines and argv parsing
// are exercised against real git state. No secrets or external state are used.

import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync, utimesSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { execFileSync, spawnSync as spawn } from "node:child_process";
import assert from "node:assert/strict";

const here = dirname(fileURLToPath(import.meta.url));
const checker = join(here, "check-findings.mjs");

const GIT_FLAGS = [
  "-c", "user.name=falsifier",
  "-c", "user.email=falsifier@example.invalid",
  "-c", "commit.gpgsign=false",
  "-c", "core.autocrlf=false",
  "-c", "core.hooksPath=.no-hooks",
  "-c", "init.defaultBranch=main",
  "-c", "log.showSignature=false",
];

function git(dir, args, env = {}) {
  try {
    return execFileSync("git", [...GIT_FLAGS, ...args], {
      cwd: dir,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
      env: { ...process.env, ...env },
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

function cleanRegister(fixCommit) {
  return `# FINDINGS-OPEN - fixture register

## Register

| ID | Sev | Where | Claim | Class | Owner | Target | Status |
|---|---|---|---|---|---|---|---|
| FIX-1 | LOW | \`src/app.rs:1\` | Fix applied; tagged v1.0.0. | S | agent | next cycle | fixed: ${fixCommit} |
| OPEN-1 | LOW | \`src/app.rs\` | Open item. | S | agent | next cycle | open |
| REC-1 | INFO | \`src/app.rs\` | Recorded note. | S | agent | none | recorded |
| ACC-1 | INFO | \`src/app.rs\` | Accepted risk. Operator ruling 2026-12-01. | S | operator | none | accepted: 2026-12-01 (operator ruling) |
| DEF-1 | INFO | \`src/app.rs\` | Deferred item. Operator ruling 2026-11-06. | S | operator | none | deferred: 2026-11-06 (operator ruling) |
| SCH-1 | INFO | \`src/app.rs\` | Scheduled item. | S | agent | next cycle | scheduled: TASK-1 |
| CTX-1 | INFO | \`src/app.rs\` | Basalt engine v0.2.1; Strata v3.3; planned v1.6.1. | S | agent | none | recorded |

## Accepted / closed

| ID | Disposition |
|---|---|
| CLOSED-ACC-1 | accepted: 2026-12-01 (operator ruling) |
`;
}

function addRegisterRow(base, row) {
  const marker = "\n## Accepted / closed";
  if (base.includes(marker)) return base.replace(marker, `\n${row}${marker}`);
  return `${base.trimEnd()}\n${row}\n`;
}

function addAcceptedRow(base, row) {
  return `${base.trimEnd()}\n${row}\n`;
}

function fixture(options = {}) {
  const dir = mkdtempSync(join(tmpdir(), "findings-check-"));
  const publicDir = join(dir, "public");
  const handoffDir = join(dir, "handoff");
  mkdirSync(publicDir, { recursive: true });
  mkdirSync(handoffDir, { recursive: true });

  git(publicDir, ["init", "-q", "-b", "main"]);
  write(publicDir, "src/app.rs", "fn main() {}\n");
  write(publicDir, "README.md", "# fixture\n");
  git(publicDir, ["add", "--", "src/app.rs", "README.md"]);
  const baseEnv = options.baseDate
    ? { GIT_AUTHOR_DATE: options.baseDate, GIT_COMMITTER_DATE: options.baseDate }
    : {};
  git(publicDir, ["commit", "-q", "-m", "base"], baseEnv);
  git(publicDir, ["tag", "-a", "v1.0.0", "-m", "v1.0.0"]);

  write(publicDir, "src/app.rs", "fn main() { serve(); }\n");
  git(publicDir, ["add", "--", "src/app.rs"]);
  git(publicDir, ["commit", "-q", "-m", "fix app"]);
  const fixCommit = git(publicDir, ["rev-parse", "HEAD"]);

  write(publicDir, "src/second.rs", "pub fn second() {}\n");
  git(publicDir, ["add", "--", "src/second.rs"]);
  git(publicDir, ["commit", "-q", "-m", "second fix"]);
  const fixCommit2 = git(publicDir, ["rev-parse", "HEAD"]);

  let forkCommit = null;
  if (options.forkCommit) {
    git(publicDir, ["checkout", "-q", "-b", "side"]);
    write(publicDir, "src/side.rs", "pub fn side() {}\n");
    git(publicDir, ["add", "--", "src/side.rs"]);
    git(publicDir, ["commit", "-q", "-m", "side commit"]);
    forkCommit = git(publicDir, ["rev-parse", "HEAD"]);
    git(publicDir, ["checkout", "-q", "main"]);
  }

  git(handoffDir, ["init", "-q", "-b", "main"]);
  const registerText = typeof options.register === "function"
    ? options.register(fixCommit, fixCommit2)
    : options.registerText ?? cleanRegister(fixCommit);
  write(handoffDir, "FINDINGS-OPEN.md", registerText);
  write(handoffDir, "tasks/TASK-1.md", "# TASK-1\n\n| Field | Value |\n|---|---|\n| Readiness | ready |\n");
  if (!options.untrackedRegister) {
    git(handoffDir, ["add", "--", "FINDINGS-OPEN.md", "tasks/TASK-1.md"]);
    const env = options.handoffDate
      ? { GIT_AUTHOR_DATE: options.handoffDate, GIT_COMMITTER_DATE: options.handoffDate }
      : {};
    git(handoffDir, ["commit", "-q", "-m", "register"], env);
  }

  return {
    dir,
    publicDir,
    handoffDir,
    registerPath: join(handoffDir, "FINDINGS-OPEN.md"),
    fixCommit,
    fixCommit2,
    forkCommit,
  };
}

const tempDirs = new Set();
const STALE_DAYS_MS = 30 * 24 * 60 * 60 * 1000;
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

function run(args, options = {}) {
  const env = { ...process.env };
  if (options.handoff === null) delete env.SIMPLEHARN_HANDOFF;
  else if (options.handoff !== undefined) env.SIMPLEHARN_HANDOFF = options.handoff;
  return spawn(process.execPath, [checker, ...args], { encoding: "utf8", env });
}

function runFixture(fx, args) {
  return run([...args, "--root", fx.publicDir], { handoff: fx.handoffDir });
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

try {
  test("clean fixture passes strict and advisory", () => {
    withFixture((fx) => {
      const advisory = runFixture(fx, []);
      assert.equal(advisory.status, 0, out(advisory));
      assert.match(out(advisory), /check-findings: PASS/);
      const strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 0, out(strict));
      assert.match(out(strict), /check-findings: PASS/);
    });
  });

  test("CRLF register parses and remains byte-preserved", () => {
    withFixture((fx) => {
      const crlf = cleanRegister(fx.fixCommit).replace(/\n/g, "\r\n");
      writeFileSync(fx.registerPath, crlf);
      const result = runFixture(fx, ["--strict"]);
      assert.equal(result.status, 0, out(result));
      assert.equal(readFileSync(fx.registerPath, "utf8"), crlf);
    }, {
      register: (fixCommit) => cleanRegister(fixCommit).replace(/\n/g, "\r\n"),
    });
  });

  test("fabricated unresolved commit fails strict and prints in advisory", () => {
    withFixture((fx) => {
      const register = addRegisterRow(cleanRegister(fx.fixCommit),
        "| FALSE-COMMIT | LOW | `src/app.rs` | Bad commit. | S | agent | none | fixed: deadbee0 |");
      writeFileSync(fx.registerPath, register);
      const advisory = runFixture(fx, []);
      assert.equal(advisory.status, 0, out(advisory));
      assert.match(out(advisory), /commit deadbee0 does not resolve/);
      assert.match(out(advisory), /ADVISORY/);
      const strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /commit deadbee0 does not resolve/);
    });
  });

  test("commit from a non-ancestor branch fails strict", () => {
    withFixture((fx) => {
      const register = addRegisterRow(cleanRegister(fx.fixCommit),
        `| NON-ANCESTOR | LOW | \`src/app.rs\` | Side commit. | S | agent | none | fixed: ${fx.forkCommit} |`);
      writeFileSync(fx.registerPath, register);
      const strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /is not an ancestor of HEAD/);
    }, { forkCommit: true });
  });

  test("fabricated tag fails strict; context tokens stay allowed", () => {
    withFixture((fx) => {
      const clean = runFixture(fx, ["--strict"]);
      assert.equal(clean.status, 0, out(clean));
      const register = addRegisterRow(cleanRegister(fx.fixCommit),
        "| FALSE-TAG | LOW | `src/app.rs` | Bad release v9.9.9. | S | agent | none | recorded |");
      writeFileSync(fx.registerPath, register);
      const strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /tag "v9\.9\.9" does not exist/);
    });
  });

  test("tag pointing to a non-commit fails strict", () => {
    withFixture((fx) => {
      const blob = git(fx.publicDir, ["rev-parse", "HEAD:src/app.rs"]);
      git(fx.publicDir, ["tag", "v9.9.8", blob]);
      const register = addRegisterRow(cleanRegister(fx.fixCommit),
        "| BAD-TAG-OBJ | LOW | `src/app.rs` | Bad release v9.9.8. | S | agent | none | recorded |");
      writeFileSync(fx.registerPath, register);
      const strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /tag "v9\.9\.8"/);
    });
  });

  test("fabricated missing path fails strict", () => {
    withFixture((fx) => {
      const register = addRegisterRow(cleanRegister(fx.fixCommit),
        "| FALSE-PATH | LOW | `src/missing.rs:5` | Bad path. | S | agent | none | recorded |");
      writeFileSync(fx.registerPath, register);
      const strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /path "src\/missing\.rs:5" does not exist/);
    });
  });

  test("out-of-bounds line citation fails strict", () => {
    withFixture((fx) => {
      const register = addRegisterRow(cleanRegister(fx.fixCommit),
        "| FALSE-BOUNDS | LOW | `src/app.rs:99` | Bad line. | S | agent | none | recorded |");
      writeFileSync(fx.registerPath, register);
      const strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /out-of-bounds/);
    });
  });

  test("deliberate DOCRV-29/30 absent paths stay allowed; other missing paths fail", () => {
    withFixture((fx) => {
      const base = cleanRegister(fx.fixCommit);
      const withAllowed = addRegisterRow(base,
        "| DOCRV-29 | INFO | `docs/reference/GLOSSARY.md`, `docs/reference/FAQ.md` | Deferred item. Operator ruling 2026-11-06. | O | agent | none | deferred: 2026-11-06 (operator ruling) |");
      const withAllowed2 = addRegisterRow(withAllowed,
        "| DOCRV-30 | LOW | `docs/templates/` | Deferred item. Operator ruling 2026-11-06. | O | agent | none | deferred: 2026-11-06 (operator ruling) |");
      writeFileSync(fx.registerPath, withAllowed2);
      const allowed = runFixture(fx, ["--strict"]);
      assert.equal(allowed.status, 0, out(allowed));
      const other = addRegisterRow(withAllowed2,
        "| OTHER-MISSING | LOW | `docs/reference/NOPE.md` | Bad path. | S | agent | none | recorded |");
      writeFileSync(fx.registerPath, other);
      const strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /NOPE\.md/);
    });
  });

  test("duplicate IDs fail strict", () => {
    withFixture((fx) => {
      let register = cleanRegister(fx.fixCommit);
      register = addRegisterRow(register, "| DUP-ID | INFO | `src/app.rs` | First row. | S | agent | none | recorded |");
      register = addRegisterRow(register, "| DUP-ID | INFO | `src/second.rs` | Second row. | S | agent | none | recorded |");
      writeFileSync(fx.registerPath, register);
      const strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /duplicate ID "DUP-ID"/);
    });
  });

  test("duplicate normalized (Where, Claim) pair fails unless annotated", () => {
    withFixture((fx) => {
      let register = cleanRegister(fx.fixCommit);
      const sameWhere = "`src/app.rs`";
      const sameClaim = "Same normalized claim text.";
      register = addRegisterRow(register, `| PAIR-1 | INFO | ${sameWhere} | ${sameClaim} | S | agent | none | recorded |`);
      register = addRegisterRow(register, `| PAIR-2 | INFO | ${sameWhere} | ${sameClaim} | S | agent | none | recorded |`);
      writeFileSync(fx.registerPath, register);
      const strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /duplicate normalized \(Where, Claim\) pair/);

      const annotated = addRegisterRow(cleanRegister(fx.fixCommit),
        `| PAIR-1 | INFO | ${sameWhere} | ${sameClaim} | S | agent | none | recorded |`);
      const annotated2 = addRegisterRow(annotated,
        `| PAIR-2 | INFO | ${sameWhere} | ${sameClaim} | S | agent | none | duplicate-of: PAIR-1 |`);
      writeFileSync(fx.registerPath, annotated2);
      const pass = runFixture(fx, ["--strict"]);
      assert.equal(pass.status, 0, out(pass));
    });
  });

  test("duplicate fix commits fail unless annotated duplicate-of", () => {
    withFixture((fx) => {
      let register = cleanRegister(fx.fixCommit);
      register = addRegisterRow(register,
        `| DUP-FIX-1 | LOW | \`src/app.rs\` | First fix. | S | agent | none | fixed: ${fx.fixCommit2} |`);
      register = addRegisterRow(register,
        `| DUP-FIX-2 | LOW | \`src/second.rs\` | Second fix. | S | agent | none | fixed: ${fx.fixCommit2} |`);
      writeFileSync(fx.registerPath, register);
      const strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 1, out(strict));
      assert.match(out(strict), /duplicate fix commit/);

      let annotated = cleanRegister(fx.fixCommit);
      annotated = addRegisterRow(annotated,
        `| DUP-FIX-1 | LOW | \`src/app.rs\` | First fix. | S | agent | none | fixed: ${fx.fixCommit2} |`);
      annotated = addRegisterRow(annotated,
        `| DUP-FIX-2 | LOW | \`src/second.rs\` | Second fix. | S | agent | none | fixed: ${fx.fixCommit2} - duplicate of DUP-FIX-1 |`);
      writeFileSync(fx.registerPath, annotated);
      const pass = runFixture(fx, ["--strict"]);
      assert.equal(pass.status, 0, out(pass));
    });
  });

  test("duplicate-of missing target fails strict", () => {
    withFixture((fx) => {
      const register = addRegisterRow(cleanRegister(fx.fixCommit),
        "| DUP-BAD | INFO | `src/app.rs` | Duplicate annotation. | S | agent | none | duplicate-of: NO-SUCH-ID |");
      writeFileSync(fx.registerPath, register);
      const strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /duplicate-of target NO-SUCH-ID does not exist/);
    });
  });

  test("unknown status, missing fixed commit, and missing accepted pointer fail", () => {
    withFixture((fx) => {
      const register = addRegisterRow(cleanRegister(fx.fixCommit),
        "| BAD-STATUS | LOW | `src/app.rs` | Bad status. | S | agent | none | nonsense |");
      writeFileSync(fx.registerPath, register);
      let strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /unknown status "nonsense"/);

      const missingCommit = addRegisterRow(cleanRegister(fx.fixCommit),
        "| NO-COMMIT | LOW | `src/app.rs` | Fixed but uncited. | S | agent | none | fixed: operator config 2026-11-04 |");
      writeFileSync(fx.registerPath, missingCommit);
      strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /fixed status lacks a commit hash/);

      const missingPointer = addRegisterRow(cleanRegister(fx.fixCommit),
        "| NO-POINTER | LOW | `src/app.rs` | Accepted without pointer. | S | agent | none | accepted: no action |");
      writeFileSync(fx.registerPath, missingPointer);
      strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /accepted status lacks a named ruling/);
    });
  });

  test("accepted/deferred arbitrary existing path is not proof; ledger pointer is", () => {
    withFixture((fx) => {
      const arbitraryAccepted = addRegisterRow(cleanRegister(fx.fixCommit),
        "| ACC-ARBITRARY | INFO | `src/app.rs` | Accepted risk in `src/app.rs`. | S | agent | none | accepted: no action |");
      writeFileSync(fx.registerPath, arbitraryAccepted);
      let strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 1, out(strict));
      assert.match(out(strict), /accepted status lacks a named ruling\/ledger\/file pointer/);

      const arbitraryDeferred = addRegisterRow(cleanRegister(fx.fixCommit),
        "| DEF-ARBITRARY | INFO | `src/app.rs` | Deferred risk in `src/app.rs`. | S | agent | none | deferred: no action |");
      writeFileSync(fx.registerPath, arbitraryDeferred);
      strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 1, out(strict));
      assert.match(out(strict), /deferred status lacks a named ruling\/ledger\/file pointer/);

      write(fx.publicDir, "docs/architecture/DECISIONS.md", "# fixture decisions\n");
      write(fx.handoffDir, "DECISIONS-PRIVATE.md", "# fixture private decisions\n");
      const ledgerAccepted = addRegisterRow(cleanRegister(fx.fixCommit),
        "| ACC-LEDGER | INFO | `src/app.rs` | Accepted risk; ledger DECISIONS.md. | S | agent | none | accepted: DECISIONS.md |");
      writeFileSync(fx.registerPath, ledgerAccepted);
      strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 0, out(strict));

      const ledgerDeferred = addRegisterRow(cleanRegister(fx.fixCommit),
        "| DEF-LEDGER | INFO | `src/app.rs` | Deferred item; ledger DECISIONS-PRIVATE.md. | S | agent | none | deferred: DECISIONS-PRIVATE.md |");
      writeFileSync(fx.registerPath, ledgerDeferred);
      strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 0, out(strict));
    });
  });

  test("compact date and run tokens are not commits; true commits still resolve", () => {
    withFixture((fx) => {
      write(fx.handoffDir, "evidence/proof.txt", "proof\n");
      const compactDate = addRegisterRow(cleanRegister(fx.fixCommit),
        "| COMPACT-DATE | LOW | `src/app.rs` | Closed proof in `evidence/proof.txt`. | S | agent | none | closed: operator ruling 20261220 |");
      writeFileSync(fx.registerPath, compactDate);
      let strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 0, out(strict));
      assert.doesNotMatch(out(strict), /commit 20261220/);

      const runTokens = addRegisterRow(cleanRegister(fx.fixCommit),
        `| RUN-TOKEN | LOW | \`src/app.rs\` | Fixed; run ids are context only. | S | agent | none | fixed: ${fx.fixCommit2} - CI run 41907866455 green; job 1234567890 |`);
      writeFileSync(fx.registerPath, runTokens);
      strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 0, out(strict));
      assert.doesNotMatch(out(strict), /commit 41907866455|commit 1234567890/);

      const trueCommit = addRegisterRow(cleanRegister(fx.fixCommit),
        `| TRUE-COMMIT | LOW | \`src/app.rs\` | Fixed in a real commit. | S | agent | none | fixed: ${fx.fixCommit2} |`);
      writeFileSync(fx.registerPath, trueCommit);
      strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 0, out(strict));
    });
  });

  test("unresolved proof-pending phrase fails strict", () => {
    withFixture((fx) => {
      const register = addRegisterRow(cleanRegister(fx.fixCommit),
        `| PENDING-1 | LOW | \`src/app.rs\` | Still proof pending. | S | agent | none | fixed: ${fx.fixCommit2} - proof pending |`);
      writeFileSync(fx.registerPath, register);
      const strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /unresolved proof-pending phrase/);
    });
  });

  test("dated recent proof-pending pointer passes", () => {
    withFixture((fx) => {
      const register = addRegisterRow(cleanRegister(fx.fixCommit),
        `| PENDING-RECENT | LOW | \`src/app.rs\` | Proof pending. Operator ruling 2026-12-20 records proof. | S | agent | none | fixed: ${fx.fixCommit2} - proof pending 2026-12-20 |`);
      writeFileSync(fx.registerPath, register);
      const strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 0, out(strict));
    });
  });

  test("stale proof-pending phrase fails strict using old blame date", () => {
    withFixture((fx) => {
      const strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /stale proof-pending phrase/);
    }, {
      handoffDate: "2020-01-01T00:00:00Z",
      register: (fixCommit) => addRegisterRow(cleanRegister(fixCommit),
        "| STALE-1 | LOW | `src/app.rs` | Proof pending. Operator ruling 2026-01-01 records proof. | S | agent | none | closed: proof pending 2026-01-01 (operator ruling) |"),
    });
  });

  test("dirty tracked register stale pending fails strict instead of blame-now masking", () => {
    withFixture((fx) => {
      const register = addRegisterRow(cleanRegister(fx.fixCommit),
        "| STALE-DIRTY | LOW | `src/app.rs` | Proof pending. Operator ruling 2026-01-01 records proof. | S | agent | none | closed: proof pending 2026-01-01 (operator ruling) |");
      writeFileSync(fx.registerPath, register);
      assert.match(git(fx.handoffDir, ["status", "--porcelain", "--", "FINDINGS-OPEN.md"]), /FINDINGS-OPEN\.md/);
      const strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 1, out(strict));
      assert.match(out(strict), /stale proof-pending phrase/);
    });
  });

  test("untracked register stale dated pending falls back to row date and fails strict", () => {
    withFixture((fx) => {
      const strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 1, out(strict));
      assert.match(out(strict), /stale proof-pending phrase/);
    }, {
      untrackedRegister: true,
      register: (fixCommit) => addRegisterRow(cleanRegister(fixCommit),
        "| STALE-UNTRACKED | LOW | `src/app.rs` | Proof pending. Operator ruling 2026-01-01 records proof. | S | agent | none | closed: proof pending 2026-01-01 (operator ruling) |"),
    });
  });

  test("section/status mismatch fails strict", () => {
    withFixture((fx) => {
      const register = addAcceptedRow(cleanRegister(fx.fixCommit),
        "| OPEN-IN-CLOSED | LOW | `src/app.rs` | Open row placed in closed section. | S | agent | none | open |");
      writeFileSync(fx.registerPath, register);
      const strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /Accepted \/ closed section has non-closed status/);
    });
  });

  test("register without section headings parses rows and passes clean strict", () => {
    withFixture((fx) => {
      const register = cleanRegister(fx.fixCommit).replace(/^## .*$/gm, "");
      writeFileSync(fx.registerPath, register);
      const strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 0, out(strict));
      assert.match(out(strict), /rows checked/);
    });
  });

  test("malformed row fails strict with parse violation and exit 1", () => {
    withFixture((fx) => {
      const register = addRegisterRow(cleanRegister(fx.fixCommit), "| BAD-ROW | broken | cells |");
      writeFileSync(fx.registerPath, register);
      const advisory = runFixture(fx, []);
      assert.equal(advisory.status, 0, out(advisory));
      assert.match(out(advisory), /BAD-ROW: row has 3 cells \(expected 2 or 8\)/);
      const strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 1, out(strict));
      assert.match(out(strict), /BAD-ROW: row has 3 cells \(expected 2 or 8\)/);
    });
  });

  test("task consistency warnings are advisory and leave exit status unchanged", () => {
    withFixture((fx) => {
      write(fx.handoffDir, "tasks/TASK-WARN.md", "# TASK-WARN\n\nRemaining: none\n\nCites OPEN-1.\n");
      const advisory = runFixture(fx, []);
      assert.equal(advisory.status, 0, out(advisory));
      assert.match(out(advisory), /tasks\/TASK-WARN\.md: advisory: accepted task cites open finding OPEN-1/);
      const strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 0, out(strict));
      assert.match(out(strict), /tasks\/TASK-WARN\.md: advisory: accepted task cites open finding OPEN-1/);
    });
  });

  test("scheduled missing task file fails strict", () => {
    withFixture((fx) => {
      const register = addRegisterRow(cleanRegister(fx.fixCommit),
        "| SCHED-BAD | INFO | `src/app.rs` | Scheduled missing task. | S | agent | next cycle | scheduled: TASK-NOPE |");
      writeFileSync(fx.registerPath, register);
      const strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /scheduled task file tasks\/TASK-NOPE\.md does not exist/);
    });
  });

  test("baseline grandfathers exact legacy IDs and never hides new rows", () => {
    withFixture((fx) => {
      const register = addRegisterRow(cleanRegister(fx.fixCommit),
        "| LEGACY-1 | LOW | `src/app.rs` | Legacy uncited fix. | S | agent | none | fixed: operator config 2026-11-04 |");
      writeFileSync(fx.registerPath, register);
      const advisory = runFixture(fx, []);
      assert.equal(advisory.status, 0, out(advisory));
      assert.match(out(advisory), /LEGACY-1: fixed status lacks a commit hash/);
      const strictNoBaseline = runFixture(fx, ["--strict"]);
      assert.notEqual(strictNoBaseline.status, 0, out(strictNoBaseline));
      assert.match(out(strictNoBaseline), /LEGACY-1/);

      const baselineFile = join(fx.dir, "baseline.txt");
      writeFileSync(baselineFile, "# frozen 2026-12-20\nLEGACY-1\n");
      const strictBaseline = runFixture(fx, ["--strict", "--baseline", baselineFile]);
      assert.equal(strictBaseline.status, 0, out(strictBaseline));
      assert.match(out(strictBaseline), /grandfathered/);

      const newBad = addRegisterRow(register,
        "| NEW-1 | LOW | `src/app.rs` | New uncited fix. | S | agent | none | fixed: operator config 2026-11-05 |");
      writeFileSync(fx.registerPath, newBad);
      const strictNew = runFixture(fx, ["--strict", "--baseline", baselineFile]);
      assert.notEqual(strictNew.status, 0, out(strictNew));
      assert.match(out(strictNew), /NEW-1/);
      assert.doesNotMatch(out(strictNew), /LEGACY-1:/);
    });
  });

  test("default baseline file applies without --baseline", () => {
    withFixture((fx) => {
      const register = addRegisterRow(cleanRegister(fx.fixCommit),
        "| LEGACY-DEFAULT | LOW | `src/app.rs` | Legacy uncited fix. | S | agent | none | fixed: operator config 2026-11-04 |");
      writeFileSync(fx.registerPath, register);
      writeFileSync(join(fx.handoffDir, "FINDINGS-OPEN.baseline"), "LEGACY-DEFAULT\n");
      const strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 0, out(strict));
      assert.match(out(strict), /grandfathered/);
    });
  });

  test("malformed and duplicate argv fail closed", () => {
    const cases = [
      ["--unknown"],
      ["--strict", "--strict"],
      ["--strict=1"],
      ["--baseline"],
      ["--baseline="],
      ["--root="],
      ["--baseline", "a", "--baseline", "b"],
      ["--root", "/tmp", "--root", "/tmp"],
      ["--help", "--strict"],
      ["positional"],
    ];
    for (const args of cases) {
      const result = run(args);
      assert.equal(result.status, 2, `${args.join(" ")}: ${out(result)}`);
      assert.match(out(result), /check-findings: (unknown|duplicate|missing|unexpected|malformed|--help)/);
    }
    const help = run(["--help"]);
    assert.equal(help.status, 0, out(help));
    assert.match(out(help), /Usage:/);
  });

  test("explicit missing or invalid baseline fails closed with exit 2", () => {
    withFixture((fx) => {
      const missing = runFixture(fx, ["--strict", "--baseline", join(fx.dir, "no-such-baseline.txt")]);
      assert.equal(missing.status, 2, out(missing));
      assert.match(out(missing), /baseline file does not exist/);
      const baselineDir = join(fx.dir, "baseline-dir");
      mkdirSync(baselineDir, { recursive: true });
      const invalid = runFixture(fx, ["--strict", "--baseline", baselineDir]);
      assert.equal(invalid.status, 2, out(invalid));
      assert.match(out(invalid), /check-findings: error:/);
    });
  });

  test("clean public clone skips cleanly even in strict mode", () => {
    const dir = mkdtempSync(join(tmpdir(), "findings-skip-"));
    tempDirs.add(dir);
    try {
      const publicDir = join(dir, "public");
      mkdirSync(publicDir, { recursive: true });
      const result = run(["--strict", "--root", publicDir], { handoff: null });
      assert.equal(result.status, 0, out(result));
      assert.match(out(result), /check-findings: SKIP/);
      assert.doesNotMatch(out(result), /FAIL/);
    } finally {
      rmSync(dir, { recursive: true, force: true });
      tempDirs.delete(dir);
    }
  });

  test("evidence mtime fallback can flag stale pending when blame is unavailable", () => {
    withFixture((fx) => {
      const evidencePath = join(fx.handoffDir, "evidence", "old-proof.txt");
      write(fx.handoffDir, "evidence/old-proof.txt", "old proof\n");
      const old = new Date("2020-01-01T00:00:00Z");
      utimesSync(evidencePath, old, old);
      const strict = runFixture(fx, ["--strict"]);
      assert.notEqual(strict.status, 0, out(strict));
      assert.match(out(strict), /stale proof-pending phrase/);
    }, {
      untrackedRegister: true,
      register: (fixCommit) => addRegisterRow(cleanRegister(fixCommit),
        "| STALE-MTIME | LOW | `src/app.rs` | Proof pending. Operator ruling 2026-01-01 records proof in `evidence/old-proof.txt`. | S | agent | none | closed: proof pending 2026-01-01 (operator ruling) |"),
    });
  });

  test("stale pending age boundary uses 30-day cutoff when tag is older", () => {
    withFixture((fx) => {
      const evidencePath = join(fx.handoffDir, "evidence", "boundary.txt");
      write(fx.handoffDir, "evidence/boundary.txt", "boundary proof\n");
      const register = addRegisterRow(cleanRegister(fx.fixCommit),
        "| STALE-BOUNDARY | LOW | `src/app.rs` | Proof pending. Operator ruling 2026-12-01 records proof in `evidence/boundary.txt`. | S | agent | none | closed: proof pending 2026-12-01 (operator ruling) |");
      writeFileSync(fx.registerPath, register);
      const recent = new Date(Date.now() - STALE_DAYS_MS + 60_000);
      utimesSync(evidencePath, recent, recent);
      let strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 0, out(strict));
      const stale = new Date(Date.now() - STALE_DAYS_MS - 60_000);
      utimesSync(evidencePath, stale, stale);
      strict = runFixture(fx, ["--strict"]);
      assert.equal(strict.status, 1, out(strict));
      assert.match(out(strict), /stale proof-pending phrase/);
    }, { untrackedRegister: true, baseDate: "2020-01-01T00:00:00Z" });
  });
} finally {
  for (const dir of tempDirs) rmSync(dir, { recursive: true, force: true });
}

if (failed > 0) {
  console.log(`CHECK FINDINGS TEST FAIL (${failed})`);
  process.exit(1);
}
console.log("CHECK FINDINGS TEST PASS");
