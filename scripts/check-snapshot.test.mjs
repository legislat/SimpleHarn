// Falsifier tests for scripts/check-snapshot.mjs. Plain Node ESM, built-ins
// only. Builds temp git repositories and fake HANDOFF snapshots; no real
// services, ports, models, or handoff paths are touched. Exit 0 on PASS,
// 1 on any failure.

import { spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";

const here = dirname(fileURLToPath(import.meta.url));
const checkerPath = join(here, "check-snapshot.mjs");
const gitEnv = {
  ...process.env,
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_TERMINAL_PROMPT: "0",
};

function git(dir, args) {
  const result = spawnSync("git", ["-C", dir, ...args], {
    encoding: "utf8",
    env: gitEnv,
  });
  if (result.status !== 0) {
    throw new Error(`git ${args.join(" ")} failed: ${result.stderr}`);
  }
  return result.stdout;
}

function revParse(dir) {
  return git(dir, ["rev-parse", "HEAD"]).trim();
}

function initGit(dir) {
  mkdirSync(dir, { recursive: true });
  git(dir, ["init", "-q", "-b", "main"]);
  git(dir, ["config", "user.name", "check-snapshot-test"]);
  git(dir, ["config", "user.email", "check-snapshot-test@example.invalid"]);
}

function commitAll(dir, message) {
  git(dir, ["add", "."]);
  git(dir, ["commit", "-q", "-m", message]);
  return revParse(dir);
}

function makeFixture(opts = {}) {
  const base = mkdtempSync(join(tmpdir(), "check-snapshot-test-"));
  const repoDir = join(base, "repo");
  const handoffDir = join(base, "SimpleHarn_handoff");
  const allowlist = opts.publicAllowlist ?? ["n", "nattempt=0nwhile"];

  initGit(repoDir);
  writeFileSync(join(repoDir, "README.md"), "base\n");
  if (opts.trackedAllowlist) {
    for (const name of allowlist) {
      writeFileSync(join(repoDir, name), opts.allowlistNonZero ? "x" : "");
    }
  }
  const pubBase = commitAll(repoDir, "public base");
  git(repoDir, ["update-ref", "refs/remotes/origin/main", pubBase]);

  const unpushed = opts.unpushed ?? 2;
  let pubHead = pubBase;
  for (let i = 0; i < unpushed; i += 1) {
    writeFileSync(join(repoDir, `public-${i}.txt`), `p${i}\n`);
    pubHead = commitAll(repoDir, `public ${i}`);
  }

  if (!opts.trackedAllowlist) {
    for (const name of allowlist) {
      writeFileSync(join(repoDir, name), opts.allowlistNonZero ? "x" : "");
    }
  }
  const pubHeadShort = pubHead.slice(0, 7);
  const originShort = pubBase.slice(0, 7);

  initGit(handoffDir);
  mkdirSync(join(handoffDir, "tasks"), { recursive: true });
  writeFileSync(join(handoffDir, "tasks", "TASK-TEST-01.md"), "# TASK-TEST-01\n");
  const hBase = commitAll(handoffDir, "handoff base");
  git(handoffDir, ["update-ref", "refs/remotes/origin/main", hBase]);

  writeFileSync(join(handoffDir, "closure.txt"), "closure\n");
  const hClosure = commitAll(handoffDir, "closure");
  const closureShort = opts.statedHandoffHead ?? hClosure.slice(0, 7);

  const mountDir = opts.mountMissing
    ? join(base, "MissingMount")
    : join(base, opts.backupMountName ?? "Garnet");
  const latestDir = opts.backupLatestName
    ? join(base, opts.backupLatestName)
    : join(mountDir, "backups", "simpleharn-handoff-test");
  if (!opts.mountMissing) {
    if (opts.mountIsFile) {
      mkdirSync(dirname(mountDir), { recursive: true });
      writeFileSync(mountDir, "x\n");
    } else {
      mkdirSync(mountDir, { recursive: true });
    }
  }
  if (opts.backupExists !== false) {
    mkdirSync(dirname(latestDir), { recursive: true });
    mkdirSync(latestDir, { recursive: true });
  }
  if (opts.mountMode !== undefined) chmodSync(mountDir, opts.mountMode);
  if (opts.latestMode !== undefined) chmodSync(latestDir, opts.latestMode);

  const aheadActual = Number(
    git(handoffDir, ["rev-list", "--count", `origin/main..${hClosure}`]).trim(),
  );
  const statedUnpushed = opts.statedUnpushed ?? unpushed;
  const statedAhead = opts.statedAhead ?? aheadActual;
  const activeTaskId = opts.statedActiveTask ?? "TASK-TEST-01";

  const allowClause =
    allowlist.length > 0
      ? ` except untracked zero-byte ${allowlist
          .map((name) => `\`${name}\``)
          .join(" and\n  ")} (test junk)`
      : "";

  let snapshotText;
  if (opts.machineFacts) {
    const machine = {
      public: {
        branch: "main",
        head: pubHeadShort,
        originMain: originShort,
        unpushed: statedUnpushed,
      },
      handoff: {
        branch: "main",
        head: closureShort,
        ahead: statedAhead,
      },
      tree: {
        publicAllowlist: allowlist,
        allowlistZeroByte: true,
        handoffClean: true,
      },
      backup: { mount: mountDir, latest: latestDir },
      activeTask: activeTaskId,
    };
    if (opts.machineEdit) opts.machineEdit(machine);
    const body =
      typeof opts.machineRaw === "string" ? opts.machineRaw : JSON.stringify(machine, null, 2);
    const closeFence = opts.machineUnclosed ? "" : "```";
    snapshotText = [
      "# SimpleHarn - Handoff",
      "",
      "## 2. Current snapshot (2026-12-20)",
      "",
      "```json check-snapshot",
      body,
      closeFence,
      "",
    ].join("\n");
  } else if (opts.proseStyle === "closureParent") {
    const hOriginShort = hBase.slice(0, 7);
    snapshotText = [
      "# SimpleHarn - Handoff",
      "",
      "## 2. Current snapshot (2026-12-20)",
      "",
      `- **Branch/HEAD:** public \`main @ ${pubHeadShort}\`, origin/main \`${originShort}\`; unpushed ${statedUnpushed} through`,
      `  \`${pubHeadShort}\` (test). Handoff \`main\` parent \`${closureShort}\` (origin/main \`${hOriginShort}\`; ${statedAhead} unpushed through parent); this snapshot lands in the child`,
      `  closure commit of \`${closureShort}\` (hash not self-referenced).`,
      `- **Tree state:** public tree clean${allowClause}. Handoff tree carries this bookkeeping/rulings batch`,
      `  uncommitted on parent \`${closureShort}\` (closure commit pending).`,
      `- **Backup:** \`Garnet\` (ext4, \`${mountDir}\`), latest`,
      `  \`${latestDir}\` (test).`,
      `- **Active task:** next approved queue order: \`${activeTaskId}\` (test).`,
    ].join("\n");
    if (opts.advisories !== false) {
      snapshotText +=
        "\n- **Gate status:** full cardless gate PASS (advisory test)." +
        "\n- **Live services:** live harness inactive (advisory test).";
    }
    snapshotText += "\n";
  } else {
    snapshotText = [
      "# SimpleHarn - Handoff",
      "",
      "## 2. Current snapshot (2026-12-20)",
      "",
      `- **Branch/HEAD:** public \`main @ ${pubHeadShort}\`, origin/main \`${originShort}\`; unpushed ${statedUnpushed} through`,
      `  \`${pubHeadShort}\` (test). Handoff \`main @ ${closureShort}\` (origin/main ahead`,
      `  ${statedAhead} through \`${closureShort}\`; test).`,
      `- **Tree state:** public tree clean${allowClause}. Handoff clean`,
      "  after the checkpoint commit.",
      `- **Backup:** \`Garnet\` (ext4, \`${mountDir}\`), latest`,
      `  \`${latestDir}\` (test).`,
      `- **Active task:** blocked \`${activeTaskId}\` (test).`,
    ].join("\n");
    if (opts.advisories !== false) {
      snapshotText +=
        "\n- **Gate status:** full cardless gate PASS (advisory test)." +
        "\n- **Live services:** live harness inactive (advisory test).";
    }
    snapshotText += "\n";
  }

  writeFileSync(join(handoffDir, "HANDOFF.md"), snapshotText);
  const hHead = commitAll(handoffDir, "snapshot");

  if (opts.extraHandoffCommit) {
    writeFileSync(join(handoffDir, "after.txt"), "after\n");
    commitAll(handoffDir, "after snapshot");
  }
  if (opts.extraPublicCommit) {
    writeFileSync(join(repoDir, "after-public.txt"), "after\n");
    commitAll(repoDir, "after public snapshot");
  }

  return {
    base,
    repoDir,
    handoffDir,
    mountDir,
    latestDir,
    pubHead,
    pubBase,
    hBase,
    hClosure,
    hHead,
    allowlist,
    unpushed,
    cleanup() {
      try {
        chmodSync(mountDir, 0o755);
      } catch {
        // mount may be missing or a file
      }
      try {
        chmodSync(latestDir, 0o755);
      } catch {
        // latest may be missing
      }
      rmSync(base, { recursive: true, force: true });
    },
  };
}

function runChecker(repoDir, args = [], envOverrides = {}) {
  const env = { ...process.env, ...envOverrides };
  if (!Object.prototype.hasOwnProperty.call(envOverrides, "SIMPLEHARN_HANDOFF")) {
    delete env.SIMPLEHARN_HANDOFF;
  }
  return spawnSync(process.execPath, [checkerPath, "--root", repoDir, ...args], {
    encoding: "utf8",
    env,
  });
}

function output(result) {
  return `${result.stdout ?? ""}\n${result.stderr ?? ""}`;
}

function writeClosureSnapshot(fixture, statedHandoffHash, statedAhead) {
  const pubHeadShort = fixture.pubHead.slice(0, 7);
  const originShort = fixture.pubBase.slice(0, 7);
  const handoffOriginShort = fixture.hBase.slice(0, 7);
  const allowClause = ` except untracked zero-byte ${fixture.allowlist
    .map((name) => `\`${name}\``)
    .join(" and\n  ")} (test junk)`;
  const snapshot = [
    "# SimpleHarn - Handoff",
    "",
    "## 2. Current snapshot (2026-12-20)",
    "",
    `- **Branch/HEAD:** public \`main @ ${pubHeadShort}\`, origin/main \`${originShort}\`; unpushed ${fixture.unpushed} through`,
    `  \`${pubHeadShort}\` (test). Handoff \`main\` parent \`${statedHandoffHash}\` (origin/main \`${handoffOriginShort}\`; ${statedAhead} unpushed through parent); this snapshot lands in the child`,
    `  closure commit of \`${statedHandoffHash}\` (hash not self-referenced).`,
    `- **Tree state:** public tree clean${allowClause}. Handoff tree carries this bookkeeping/rulings batch`,
    `  uncommitted on parent \`${statedHandoffHash}\` (closure commit pending).`,
    `- **Backup:** \`Garnet\` (ext4, \`${fixture.mountDir}\`), latest`,
    `  \`${fixture.latestDir}\` (test).`,
    "- **Active task:** blocked `TASK-TEST-01` (test).",
  ].join("\n");
  writeFileSync(join(fixture.handoffDir, "HANDOFF.md"), `${snapshot}\n`);
}

let failed = 0;
function test(name, body) {
  try {
    body();
    console.log(`PASS ${name}`);
  } catch (error) {
    failed += 1;
    console.log(`FAIL ${name}: ${String(error.message).replace(/\s+/g, " ")}`);
  }
}

test("clean prose fixture with allowlist junk passes", () => {
  const fixture = makeFixture();
  try {
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 0, output(result));
    assert.match(result.stdout, /check-snapshot: PASS/);
    assert.match(result.stdout, /ADVISORY HANDOFF\.md:\d+: Gate status/);
  } finally {
    fixture.cleanup();
  }
});

test("machine-readable facts block passes strict", () => {
  const fixture = makeFixture({ machineFacts: true });
  try {
    const result = runChecker(fixture.repoDir, ["--strict"]);
    assert.equal(result.status, 0, output(result));
    assert.match(result.stdout, /check-snapshot: PASS/);
  } finally {
    fixture.cleanup();
  }
});

test("absent handoff root skips cleanly", () => {
  const base = mkdtempSync(join(tmpdir(), "check-snapshot-skip-"));
  try {
    const repoDir = join(base, "repo");
    mkdirSync(repoDir, { recursive: true });
    const result = runChecker(repoDir);
    assert.equal(result.status, 0, output(result));
    assert.match(result.stdout, /check-snapshot: SKIP/);
  } finally {
    rmSync(base, { recursive: true, force: true });
  }
});

test("stale public HEAD fails with file:line", () => {
  const fixture = makeFixture({ extraPublicCommit: true });
  try {
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /FAIL HANDOFF\.md:\d+:/);
    assert.match(output(result), /public HEAD mismatch/);

    const strict = runChecker(fixture.repoDir, ["--strict"]);
    assert.equal(strict.status, 1, output(strict));
    assert.match(output(strict), /FAIL HANDOFF\.md:\d+:/);
    assert.match(output(strict), /public HEAD mismatch/);
  } finally {
    fixture.cleanup();
  }
});

test("wrong unpushed count fails", () => {
  const fixture = makeFixture({ statedUnpushed: 3 });
  try {
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /FAIL HANDOFF\.md:\d+:/);
    assert.match(output(result), /public unpushed count mismatch/);
  } finally {
    fixture.cleanup();
  }
});

test("public dirty tree outside allowlist fails", () => {
  const fixture = makeFixture();
  try {
    writeFileSync(join(fixture.repoDir, "dirty.txt"), "x\n");
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /FAIL HANDOFF\.md:\d+:/);
    assert.match(output(result), /public tree is dirty/);
    assert.match(output(result), /dirty\.txt/);
  } finally {
    fixture.cleanup();
  }
});

test("non-zero allowlisted junk fails", () => {
  const fixture = makeFixture({ allowlistNonZero: true });
  try {
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /allowlisted untracked file .* is not zero-byte/);
  } finally {
    fixture.cleanup();
  }
});

test("handoff dirty tree fails", () => {
  const fixture = makeFixture();
  try {
    writeFileSync(join(fixture.handoffDir, "extra.txt"), "x\n");
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /FAIL HANDOFF\.md:\d+:/);
    assert.match(output(result), /handoff tree is dirty/);
  } finally {
    fixture.cleanup();
  }
});

test("missing backup path fails", () => {
  const fixture = makeFixture({ backupExists: false });
  try {
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /FAIL HANDOFF\.md:\d+:/);
    assert.match(output(result), /backup latest path is missing/);
  } finally {
    fixture.cleanup();
  }
});

test("closure-parent mismatch fails", () => {
  const fixture = makeFixture({ extraHandoffCommit: true });
  try {
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /FAIL HANDOFF\.md:\d+:/);
    assert.match(output(result), /closure-parent mismatch/);
  } finally {
    fixture.cleanup();
  }
});

test("missing active task file fails", () => {
  const fixture = makeFixture({ statedActiveTask: "TASK-MISSING-01" });
  try {
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /FAIL HANDOFF\.md:\d+:/);
    assert.match(output(result), /active task file missing: tasks\/TASK-MISSING-01\.md/);
  } finally {
    fixture.cleanup();
  }
});

test("advisory live fields pass default and fail strict", () => {
  const fixture = makeFixture();
  try {
    const normal = runChecker(fixture.repoDir);
    assert.equal(normal.status, 0, output(normal));
    assert.match(normal.stdout, /ADVISORY HANDOFF\.md:\d+: Live services/);
    assert.match(normal.stdout, /check-snapshot: PASS/);

    const strict = runChecker(fixture.repoDir, ["--strict"]);
    assert.equal(strict.status, 1, output(strict));
    assert.match(output(strict), /FAIL HANDOFF\.md:\d+:/);
    assert.match(output(strict), /advisory field Live services/);
  } finally {
    fixture.cleanup();
  }
});

test("checker is read-only", () => {
  const fixture = makeFixture();
  try {
    const statusArgs = ["status", "--porcelain=v1", "-z", "--untracked-files=all"];
    const before = {
      publicStatus: git(fixture.repoDir, statusArgs),
      handoffStatus: git(fixture.handoffDir, statusArgs),
      snapshot: readFileSync(join(fixture.handoffDir, "HANDOFF.md"), "utf8"),
      rootEntries: readdirSync(fixture.base).sort(),
    };
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 0, output(result));
    const after = {
      publicStatus: git(fixture.repoDir, statusArgs),
      handoffStatus: git(fixture.handoffDir, statusArgs),
      snapshot: readFileSync(join(fixture.handoffDir, "HANDOFF.md"), "utf8"),
      rootEntries: readdirSync(fixture.base).sort(),
    };
    assert.deepEqual(after, before);
  } finally {
    fixture.cleanup();
  }
});

test("--help prints usage and exits 0", () => {
  const result = spawnSync(process.execPath, [checkerPath, "--help"], {
    encoding: "utf8",
  });
  assert.equal(result.status, 0, output(result));
  assert.match(result.stdout, /Usage: node scripts\/check-snapshot\.mjs/);
  assert.match(result.stdout, /--strict/);
});

test("closure-parent current prose passes with dirty closure-pending tree", () => {
  const fixture = makeFixture({ proseStyle: "closureParent" });
  try {
    writeFileSync(join(fixture.handoffDir, "closure-pending.txt"), "x\n");
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 0, output(result));
    assert.match(result.stdout, /check-snapshot: PASS/);
  } finally {
    fixture.cleanup();
  }
});

test("closure-parent prose dirty declaration fails on clean handoff tree", () => {
  const fixture = makeFixture({ proseStyle: "closureParent" });
  try {
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /handoff tree is declared dirty but is clean/);
  } finally {
    fixture.cleanup();
  }
});

test("machine block handoffClean false fails on clean handoff tree", () => {
  const fixture = makeFixture({
    machineFacts: true,
    machineEdit: (machine) => {
      machine.tree.handoffClean = false;
    },
  });
  try {
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /handoff tree is declared dirty but is clean/);
  } finally {
    fixture.cleanup();
  }
});

test("machine block handoffClean false accepts dirty handoff tree", () => {
  const fixture = makeFixture({
    machineFacts: true,
    machineEdit: (machine) => {
      machine.tree.handoffClean = false;
    },
  });
  try {
    writeFileSync(join(fixture.handoffDir, "dirty-handoff.txt"), "x\n");
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 0, output(result));
    assert.match(result.stdout, /check-snapshot: PASS/);
  } finally {
    fixture.cleanup();
  }
});

test("machine block rejects missing and invalid required fields", () => {
  const cases = [
    ["missing handoffClean", (m) => delete m.tree.handoffClean, /handoffClean is required/],
    ["missing allowlistZeroByte", (m) => delete m.tree.allowlistZeroByte, /allowlistZeroByte is required/],
    ["non-boolean handoffClean", (m) => { m.tree.handoffClean = "yes"; }, /handoffClean is required and must be boolean/],
    ["non-boolean allowlistZeroByte", (m) => { m.tree.allowlistZeroByte = 1; }, /allowlistZeroByte is required and must be boolean/],
    ["missing activeTask", (m) => delete m.activeTask, /activeTask is required/],
    ["null activeTask", (m) => { m.activeTask = null; }, /activeTask is required/],
    ["invalid activeTask", (m) => { m.activeTask = "NOT-A-TASK"; }, /activeTask is required/],
    ["missing tree", (m) => delete m.tree, /no tree object/],
    ["missing handoff", (m) => delete m.handoff, /no handoff object/],
    ["missing backup", (m) => delete m.backup, /no backup object/],
    ["missing public.head", (m) => delete m.public.head, /public\.head must be a commit hash/],
    ["missing publicAllowlist", (m) => delete m.tree.publicAllowlist, /publicAllowlist is required/],
  ];
  for (const [name, edit, expected] of cases) {
    const fixture = makeFixture({ machineFacts: true, machineEdit: edit });
    try {
      const result = runChecker(fixture.repoDir);
      assert.equal(result.status, 1, `${name}: ${output(result)}`);
      assert.match(output(result), expected, name);
    } finally {
      fixture.cleanup();
    }
  }
});

test("machine block rejects invalid JSON and unclosed fence", () => {
  const invalidJson = makeFixture({ machineFacts: true, machineRaw: "{ not valid json" });
  try {
    const result = runChecker(invalidJson.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /machine-readable facts block is invalid JSON/);
  } finally {
    invalidJson.cleanup();
  }
  const unclosed = makeFixture({ machineFacts: true, machineUnclosed: true });
  try {
    const result = runChecker(unclosed.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /machine-readable facts block is not closed/);
  } finally {
    unclosed.cleanup();
  }
});

test("closure-parent HEAD^ is rejected when HEAD does not change HANDOFF.md", () => {
  const fixture = makeFixture({ extraHandoffCommit: true });
  try {
    const parentHash = git(fixture.handoffDir, ["rev-parse", "HEAD^"]).trim();
    const aheadParent = Number(
      git(fixture.handoffDir, ["rev-list", "--count", `origin/main..${parentHash}`]).trim(),
    );
    writeClosureSnapshot(fixture, parentHash.slice(0, 7), aheadParent);
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /closure-parent mismatch/);
  } finally {
    fixture.cleanup();
  }
});

test("closure snapshot citing HEAD passes when HEAD is extra non-snapshot commit", () => {
  const fixture = makeFixture({ extraHandoffCommit: true });
  try {
    const headHash = git(fixture.handoffDir, ["rev-parse", "HEAD"]).trim();
    const aheadHead = Number(
      git(fixture.handoffDir, ["rev-list", "--count", `origin/main..${headHash}`]).trim(),
    );
    writeClosureSnapshot(fixture, headHash.slice(0, 7), aheadHead);
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 0, output(result));
    assert.match(result.stdout, /check-snapshot: PASS/);
  } finally {
    fixture.cleanup();
  }
});

test("backup mount missing fails", () => {
  const fixture = makeFixture({ mountMissing: true, backupLatestName: "latest-outside" });
  try {
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /backup mount is missing/);
  } finally {
    fixture.cleanup();
  }
});

test("backup mount unreadable fails", () => {
  const fixture = makeFixture({ mountMode: 0o000 });
  try {
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /backup mount is not readable/);
  } finally {
    fixture.cleanup();
  }
});

test("backup mount not directory fails", () => {
  const fixture = makeFixture({ mountIsFile: true, backupLatestName: "latest-outside" });
  try {
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /backup mount is not a directory/);
  } finally {
    fixture.cleanup();
  }
});

test("backup latest unreadable fails", () => {
  const fixture = makeFixture({ latestMode: 0o000 });
  try {
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /backup latest path is not readable/);
  } finally {
    fixture.cleanup();
  }
});

test("backup latest outside mount fails", () => {
  const fixture = makeFixture({ backupLatestName: "latest-outside" });
  try {
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /backup latest path is not under the mount/);
  } finally {
    fixture.cleanup();
  }
});

test("missing public origin/main ref fails", () => {
  const fixture = makeFixture();
  try {
    git(fixture.repoDir, ["update-ref", "-d", "refs/remotes/origin/main"]);
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /public origin\/main ref is missing/);
  } finally {
    fixture.cleanup();
  }
});

test("missing handoff origin/main ref fails", () => {
  const fixture = makeFixture();
  try {
    git(fixture.handoffDir, ["update-ref", "-d", "refs/remotes/origin/main"]);
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /handoff origin\/main ref is missing/);
  } finally {
    fixture.cleanup();
  }
});

test("allowlist file absent fails", () => {
  const fixture = makeFixture();
  try {
    rmSync(join(fixture.repoDir, fixture.allowlist[0]), { force: true });
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /allowlisted untracked file n is not present/);
  } finally {
    fixture.cleanup();
  }
});

test("allowlisted tracked modification fails", () => {
  const fixture = makeFixture({ trackedAllowlist: true });
  try {
    writeFileSync(join(fixture.repoDir, fixture.allowlist[0]), "changed\n");
    const result = runChecker(fixture.repoDir);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /public tree is dirty outside allowlist/);
  } finally {
    fixture.cleanup();
  }
});

test("usage, malformed, and unknown arguments exit 2", () => {
  const invocations = [
    [["--root"], /--root needs a directory argument/],
    [["--root", "--strict"], /--root needs a directory argument/],
    [["--root", ""], /--root needs a directory argument/],
    [["--unknown-flag"], /unknown argument: --unknown-flag/],
  ];
  for (const [args, expected] of invocations) {
    const result = spawnSync(process.execPath, [checkerPath, ...args], {
      encoding: "utf8",
    });
    assert.equal(result.status, 2, `${args.join(" ")}: ${output(result)}`);
    assert.match(result.stderr, expected, args.join(" "));
  }
});

test("fixture cleanup removes temporary repo directories", () => {
  const fixture = makeFixture();
  const base = fixture.base;
  assert.equal(existsSync(base), true);
  fixture.cleanup();
  assert.equal(existsSync(base), false);
});

process.exit(failed > 0 ? 1 : 0);
