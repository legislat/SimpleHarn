// Falsifier tests for scripts/check-docs.mjs. Plain Node ESM, built-ins only.
// Builds throwaway git fixtures so candidates, freshness, handoff-root
// resolution, and GOTCHAS format checks run against real git tags and roots.
// Exit 0 on PASS, 1 on any failure.

import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";
import { handoffRoot } from "./lib/handoff-root.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const checkerPath = join(here, "check-docs.mjs");
const repoRoot = dirname(here);
const gitEnvBase = {
  ...process.env,
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_TERMINAL_PROMPT: "0",
};
const MODEL_SOURCE = `#[error("attribution {0} is not one of measured|reported")]
pub enum BadAttribution {
    Unknown(String),
}
pub enum MeasuredAttribution {
    Measured,
    Reported,
}
fn parse(v: &str) -> Result<MeasuredAttribution, BadAttribution> {
    match v {
        "measured" => Ok(MeasuredAttribution::Measured),
        "reported" => Ok(MeasuredAttribution::Reported),
        _ => Err(BadAttribution::Unknown(v.to_string())),
    }
}
`;

function git(dir, args, env = {}) {
  try {
    return execFileSync(
      "git",
      [
        "-c", "user.name=check-docs-test",
        "-c", "user.email=check-docs-test@example.invalid",
        "-c", "commit.gpgsign=false",
        "-c", "core.autocrlf=false",
        "-c", "core.hooksPath=.no-hooks",
        "-c", "init.defaultBranch=main",
        "-c", "log.showSignature=false",
        ...args,
      ],
      {
        cwd: dir,
        encoding: "utf8",
        env: { ...gitEnvBase, ...env },
        stdio: ["ignore", "pipe", "pipe"],
      },
    ).trim();
  } catch (error) {
    throw new Error(`git ${args.join(" ")} failed: ${error.stderr || error.message}`);
  }
}

function write(dir, rel, text) {
  const target = join(dir, rel);
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, text);
}

function frontMatter(overrides = {}) {
  const fields = {
    title: "Fixture doc",
    owner: "operator",
    status: "active",
    audience: "[user]",
    source_of_truth_for: "[fixture]",
    last_reviewed: "2026-12-20",
    review_trigger: "behavior-change",
    ...overrides,
  };
  const lines = Object.entries(fields)
    .filter(([, value]) => value !== null)
    .map(([key, value]) => `${key}: ${value}`);
  return `---\n${lines.join("\n")}\n---\n`;
}

function gotchasDoc(body) {
  return `${frontMatter({
    title: "Gotchas",
    source_of_truth_for: "[contributor traps]",
    review_trigger: "none",
  })}\n# Gotchas\n\n${body}`;
}

function makeFixture(opts = {}) {
  const base = mkdtempSync(join(tmpdir(), "check-docs-test-"));
  const repoDir = join(base, "repo");
  mkdirSync(repoDir, { recursive: true });

  write(repoDir, "README.md", "# Fixture\n\nSee [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).\n");
  const conductDefault = `${frontMatter({
    title: "Code of Conduct",
    audience: "[user, contributor]",
    source_of_truth_for: "[code of conduct]",
    last_reviewed: opts.conductLastReviewed ?? "2026-12-20",
    review_trigger: opts.conductReviewTrigger ?? "behavior-change, release",
    owner: opts.conductOwner === undefined ? "operator" : opts.conductOwner,
  })}\n# Code of Conduct\n`;
  write(repoDir, "CODE_OF_CONDUCT.md", opts.conductRaw ?? conductDefault);

  const archivePages = opts.archivePages ?? [];
  const archiveRows = opts.archiveIndexRows !== undefined
    ? opts.archiveIndexRows
    : archivePages
      .filter((page) => page.listed !== false)
      .map((page) => `| [${page.name}](${page.name}) | 2026-12-20 | replacement |`)
      .join("\n");
  write(repoDir, "docs/archive/README.md", `${frontMatter({
    title: "Archive",
    source_of_truth_for: "[archive conventions]",
  })}\n# Archive\n\n| Archived document | Archived | Replaced by |\n|---|---|---|\n${archiveRows || "| (none) | - | - |"}\n`);
  for (const page of archivePages) {
    const raw = page.raw ?? `${frontMatter({
      title: page.name,
      status: page.status ?? "archived",
      audience: "[user]",
      source_of_truth_for: "[archived]",
      last_reviewed: page.lastReviewed ?? "2026-12-20",
      review_trigger: page.reviewTrigger ?? "none",
    })}\n# ${page.name}\n`;
    write(repoDir, `docs/archive/${page.name}`, raw);
  }

  let docsMap = "# Docs\n\n";
  if (opts.listCodeOfConduct !== false) {
    docsMap += "- [CODE_OF_CONDUCT.md](../CODE_OF_CONDUCT.md)\n";
  }
  docsMap += "- [README.md](../README.md)\n";
  docsMap += "- [docs/archive/README.md](archive/README.md)\n";
  docsMap += "- [docs/reference/API.md](reference/API.md)\n";
  if (opts.publicGotchas) docsMap += "- [docs/process/GOTCHAS.md](process/GOTCHAS.md)\n";
  write(repoDir, "docs/DOCS_README.md", `${frontMatter({
    title: "Documentation map",
    source_of_truth_for: "[documentation routing]",
  })}\n${docsMap}`);

  write(repoDir, "docs/reference/API.md", `${frontMatter({
    title: "API",
    source_of_truth_for: "[API]",
  })}\n# API\n\n- \`measured_attribution\`: one of \`measured\`, \`reported\`.\n`);
  write(repoDir, "src/model/mod.rs", MODEL_SOURCE);
  if (opts.publicGotchas) {
    const body = opts.gotchasText ??
      "Tag prefix from: `[test] [proc]`.\n\n- [test] **Valid trap** - one line.\n";
    write(repoDir, "docs/process/GOTCHAS.md", gotchasDoc(body));
  }

  git(repoDir, ["init", "-q", "-b", "main"]);
  git(repoDir, ["add", "--", "."]);
  git(repoDir, ["commit", "-q", "-m", "fixture"], {
    GIT_AUTHOR_DATE: "2026-12-07T12:00:00Z",
    GIT_COMMITTER_DATE: "2026-12-07T12:00:00Z",
  });
  git(repoDir, ["tag", "v1.0.0"]);

  return {
    base,
    repoDir,
    siblingDir: join(base, "SimpleHarn_handoff"),
    legacyDir: join(repoDir, "handoff"),
    cleanup() {
      rmSync(base, { recursive: true, force: true });
    },
  };
}

function writeHandoff(dir, lines, gotchas) {
  mkdirSync(dir, { recursive: true });
  write(dir, "HANDOFF.md", `${Array(lines).fill("- line").join("\n")}\n`);
  if (gotchas !== undefined) write(dir, "GOTCHAS.md", gotchas);
}

function runChecker(rootOrFixture, envOverrides = {}) {
  const root = typeof rootOrFixture === "string" ? rootOrFixture : rootOrFixture.repoDir;
  const env = { ...process.env, ...envOverrides };
  if (!Object.prototype.hasOwnProperty.call(envOverrides, "SIMPLEHARN_HANDOFF")) {
    delete env.SIMPLEHARN_HANDOFF;
  }
  return spawnSync(process.execPath, [checkerPath, "--root", root], {
    encoding: "utf8",
    env,
  });
}

function output(result) {
  return `${result.stdout ?? ""}\n${result.stderr ?? ""}`;
}

const psTwinPath = join(here, "lib", "handoff-root.ps1");

function psHandoffRoot(repoDir, envValue) {
  const env = { ...process.env };
  if (envValue === undefined) delete env.SIMPLEHARN_HANDOFF;
  else env.SIMPLEHARN_HANDOFF = envValue;
  const quoted = psTwinPath.replace(/'/g, "''");
  const command = `. '${quoted}'; $r = Get-HandoffRoot; if ($null -eq $r) { 'NULL' } else { $r }`;
  return spawnSync("pwsh", ["-NoProfile", "-NonInteractive", "-Command", command], {
    cwd: repoDir,
    encoding: "utf8",
    env,
  });
}

function jsHandoffRoot(repoDir, envValue) {
  const saved = process.env.SIMPLEHARN_HANDOFF;
  if (envValue === undefined) delete process.env.SIMPLEHARN_HANDOFF;
  else process.env.SIMPLEHARN_HANDOFF = envValue;
  try {
    return handoffRoot(repoDir);
  } finally {
    if (saved === undefined) delete process.env.SIMPLEHARN_HANDOFF;
    else process.env.SIMPLEHARN_HANDOFF = saved;
  }
}

function psResultPath(result) {
  assert.equal(result.status, 0, output(result));
  const text = (result.stdout ?? "").trim();
  return text === "NULL" ? null : text;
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

test("clean fixture checks CODE_OF_CONDUCT candidate", () => {
  const fixture = makeFixture();
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 0, output(result));
    assert.match(result.stdout, /check-docs: PASS \(5 durable docs checked\)/);
  } finally {
    fixture.cleanup();
  }
});

test("CODE_OF_CONDUCT hidden freshness defect fails", () => {
  const fixture = makeFixture({ conductLastReviewed: "2026-11-06" });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result),
      /CODE_OF_CONDUCT\.md:1: last_reviewed 2026-11-06 predates the latest release tag v1\.0\.0 \(2026-12-07\)/);
  } finally {
    fixture.cleanup();
  }
});

test("CODE_OF_CONDUCT missing required front matter key fails", () => {
  const fixture = makeFixture({ conductOwner: null });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /CODE_OF_CONDUCT\.md:1: front matter missing key: owner/);
  } finally {
    fixture.cleanup();
  }
});

test("CODE_OF_CONDUCT omitted from docs map fails orphan check", () => {
  const fixture = makeFixture({ listCodeOfConduct: false });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result),
      /CODE_OF_CONDUCT\.md:1: orphan doc: not listed in docs\/DOCS_README\.md/);
  } finally {
    fixture.cleanup();
  }
});

test("archive page is a durable candidate with front matter and index coverage", () => {
  const fixture = makeFixture({ archivePages: [{ name: "old-page.md" }] });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 0, output(result));
    assert.match(result.stdout, /check-docs: PASS \(6 durable docs checked\)/);
  } finally {
    fixture.cleanup();
  }
});

test("archive page missing front matter fails", () => {
  const fixture = makeFixture({
    archivePages: [{ name: "old-page.md", raw: "# no front matter\n" }],
  });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /docs\/archive\/old-page\.md:1: missing front matter block/);
  } finally {
    fixture.cleanup();
  }
});

test("archive page freshness defect fails", () => {
  const fixture = makeFixture({
    archivePages: [{
      name: "old-page.md",
      lastReviewed: "2026-11-06",
      reviewTrigger: "release",
    }],
  });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result),
      /docs\/archive\/old-page\.md:1: last_reviewed 2026-11-06 predates the latest release tag v1\.0\.0/);
  } finally {
    fixture.cleanup();
  }
});

test("conforming archived page with review_trigger none skips freshness", () => {
  const fixture = makeFixture({
    archivePages: [{
      name: "old-page.md",
      lastReviewed: "2026-11-06",
      reviewTrigger: "none",
    }],
  });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 0, output(result));
    assert.match(result.stdout, /check-docs: PASS \(6 durable docs checked\)/);
  } finally {
    fixture.cleanup();
  }
});

test("unlisted archive page fails orphan archive check", () => {
  const fixture = makeFixture({
    archivePages: [{ name: "old-page.md", listed: false }],
  });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result),
      /docs\/archive\/old-page\.md:1: orphan archive doc: not listed in docs\/archive\/README\.md/);
  } finally {
    fixture.cleanup();
  }
});

test("archive orphan substring inside another listed filename fails", () => {
  const fixture = makeFixture({
    archivePages: [
      { name: "gold.md" },
      { name: "old.md", listed: false },
    ],
  });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result),
      /docs\/archive\/old\.md:1: orphan archive doc: not listed in docs\/archive\/README\.md/);
  } finally {
    fixture.cleanup();
  }
});

test("archive page listed by exact path passes orphan archive check", () => {
  const fixture = makeFixture({
    archivePages: [{ name: "exact.md", listed: false }],
    archiveIndexRows: "| docs/archive/exact.md | 2026-12-20 | replacement |",
  });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 0, output(result));
    assert.match(result.stdout, /check-docs: PASS \(6 durable docs checked\)/);
  } finally {
    fixture.cleanup();
  }
});

test("clean public clone skips handoff rule; missing env falls back cleanly", () => {
  const fixture = makeFixture();
  try {
    const clean = runChecker(fixture);
    assert.equal(clean.status, 0, output(clean));
    assert.doesNotMatch(output(clean), /FAIL/);

    const missingEnv = runChecker(fixture, {
      SIMPLEHARN_HANDOFF: join(fixture.base, "missing-handoff"),
    });
    assert.equal(missingEnv.status, 0, output(missingEnv));
    assert.doesNotMatch(output(missingEnv), /FAIL/);
  } finally {
    fixture.cleanup();
  }
});

test("legacy handoff root enforces snapshot budget", () => {
  const fixture = makeFixture();
  try {
    writeHandoff(fixture.legacyDir, 121);
    let result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result),
      /handoff snapshot exceeds its 120-line budget: 121 lines/);

    writeHandoff(fixture.legacyDir, 120);
    result = runChecker(fixture);
    assert.equal(result.status, 0, output(result));
    assert.match(result.stdout, /check-docs: PASS/);
  } finally {
    fixture.cleanup();
  }
});

test("JS checker follows shared resolver order (env/sibling/legacy)", () => {
  const fixture = makeFixture();
  try {
    const envDir = join(fixture.base, "env-handoff");
    writeHandoff(envDir, 121);
    writeHandoff(fixture.siblingDir, 1);
    writeHandoff(fixture.legacyDir, 1);
    let result = runChecker(fixture, { SIMPLEHARN_HANDOFF: envDir });
    assert.equal(result.status, 1, output(result));
    assert.ok(output(result).includes(join(envDir, "HANDOFF.md")), output(result));

    rmSync(envDir, { recursive: true, force: true });
    writeHandoff(fixture.siblingDir, 121);
    result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.ok(output(result).includes(join(fixture.siblingDir, "HANDOFF.md")), output(result));

    rmSync(fixture.siblingDir, { recursive: true, force: true });
    writeHandoff(fixture.legacyDir, 121);
    result = runChecker(fixture, {
      SIMPLEHARN_HANDOFF: join(fixture.base, "missing-handoff"),
    });
    assert.equal(result.status, 1, output(result));
    assert.ok(output(result).includes(join(fixture.legacyDir, "HANDOFF.md")), output(result));

    const envFile = join(fixture.base, "env-file");
    writeFileSync(envFile, "not a directory\n");
    result = runChecker(fixture, { SIMPLEHARN_HANDOFF: envFile });
    assert.equal(result.status, 1, output(result));
    assert.ok(output(result).includes(join(fixture.legacyDir, "HANDOFF.md")), output(result));
  } finally {
    fixture.cleanup();
  }
});

test("PS twin resolver matches JS order and directory parity", () => {
  const probe = spawnSync("pwsh", ["-NoProfile", "-NonInteractive", "-Command", "exit 0"], {
    encoding: "utf8",
  });
  if (probe.error || probe.status !== 0) {
    console.log("SKIP PS twin resolver test (pwsh unavailable)");
    return;
  }
  const fixture = makeFixture();
  try {
    const envDir = join(fixture.base, "env-handoff");
    writeHandoff(envDir, 1);
    writeHandoff(fixture.siblingDir, 1);
    writeHandoff(fixture.legacyDir, 1);
    const envFile = join(fixture.base, "env-file");
    writeFileSync(envFile, "not a directory\n");
    const missingEnv = join(fixture.base, "missing-handoff");

    const cases = [
      [envDir, envDir],
      [missingEnv, fixture.siblingDir],
      [envFile, fixture.siblingDir],
      [undefined, fixture.siblingDir],
    ];
    for (const [envValue, expected] of cases) {
      assert.equal(jsHandoffRoot(fixture.repoDir, envValue), expected,
        `JS resolver env=${envValue ?? "unset"}`);
      assert.equal(psResultPath(psHandoffRoot(fixture.repoDir, envValue)), expected,
        `PS twin resolver env=${envValue ?? "unset"}`);
    }

    rmSync(fixture.siblingDir, { recursive: true, force: true });
    assert.equal(jsHandoffRoot(fixture.repoDir, envFile), fixture.legacyDir);
    assert.equal(psResultPath(psHandoffRoot(fixture.repoDir, envFile)), fixture.legacyDir);
    assert.equal(jsHandoffRoot(fixture.repoDir, undefined), fixture.legacyDir);
    assert.equal(psResultPath(psHandoffRoot(fixture.repoDir, undefined)), fixture.legacyDir);

    rmSync(fixture.legacyDir, { recursive: true, force: true });
    assert.equal(jsHandoffRoot(fixture.repoDir, undefined), null);
    assert.equal(psResultPath(psHandoffRoot(fixture.repoDir, undefined)), null);
  } finally {
    fixture.cleanup();
  }
});

test("resolved handoff root without HANDOFF.md fails", () => {
  const fixture = makeFixture();
  try {
    mkdirSync(fixture.legacyDir, { recursive: true });
    const result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /handoff root resolved but HANDOFF\.md is missing/);
  } finally {
    fixture.cleanup();
  }
});

test("public GOTCHAS tag and format checks pass valid bullets", () => {
  const fixture = makeFixture({
    publicGotchas: true,
    gotchasText: "Tag prefix from: `[test] [proc]`.\n\n- [test] **One trap** - text.\n- [proc][test] **Two tags** - text.\n",
  });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 0, output(result));
    assert.match(result.stdout, /check-docs: PASS \(6 durable docs checked\)/);
  } finally {
    fixture.cleanup();
  }
});

test("undeclared GOTCHAS tag fails", () => {
  const fixture = makeFixture({
    publicGotchas: true,
    gotchasText: "Tag prefix from: `[test] [proc]`.\n\n- [engine] **Trap** - text.\n",
  });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /docs\/process\/GOTCHAS\.md:\d+: GOTCHAS trap uses undeclared tag \[engine\]/);
  } finally {
    fixture.cleanup();
  }
});

test("displaced GOTCHAS tag prefix fails", () => {
  const fixture = makeFixture({
    publicGotchas: true,
    gotchasText: "Tag prefix from: `[test] [proc]`.\n\n- **Trap** [test] - text.\n",
  });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /docs\/process\/GOTCHAS\.md:\d+: GOTCHAS trap tag prefix is displaced or malformed/);
  } finally {
    fixture.cleanup();
  }
});

test("GOTCHAS trap without bold title fails", () => {
  const fixture = makeFixture({
    publicGotchas: true,
    gotchasText: "Tag prefix from: `[test] [proc]`.\n\n- [test] Trap without bold - text.\n",
  });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /docs\/process\/GOTCHAS\.md:\d+: GOTCHAS trap bullet must start with a bold \*\*title\*\*/);
  } finally {
    fixture.cleanup();
  }
});

test("GOTCHAS trap with missing tag prefix fails", () => {
  const fixture = makeFixture({
    publicGotchas: true,
    gotchasText: "Tag prefix from: `[test] [proc]`.\n\n- **Trap without tag** - text.\n",
  });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result),
      /docs\/process\/GOTCHAS\.md:\d+: GOTCHAS trap bullet has no tag prefix \(declared at line \d+\)/);
  } finally {
    fixture.cleanup();
  }
});

test("GOTCHAS missing tag declaration fails", () => {
  const fixture = makeFixture({
    publicGotchas: true,
    gotchasText: "- [test] **Trap** - text.\n",
  });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result),
      /docs\/process\/GOTCHAS\.md:\d+: GOTCHAS missing `tag prefix from:` declaration line/);
  } finally {
    fixture.cleanup();
  }
});

test("GOTCHAS declaration with no tags fails", () => {
  const fixture = makeFixture({
    publicGotchas: true,
    gotchasText: "Tag prefix from: `none`.\n\n- [test] **Trap** - text.\n",
  });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result),
      /docs\/process\/GOTCHAS\.md:\d+: GOTCHAS tag declaration lists no tags/);
  } finally {
    fixture.cleanup();
  }
});

test("GOTCHAS with zero trap bullets fails", () => {
  const fixture = makeFixture({
    publicGotchas: true,
    gotchasText: "Tag prefix from: `[test]`.\n\nNo traps yet.\n",
  });
  try {
    const result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result),
      /docs\/process\/GOTCHAS\.md:1: GOTCHAS has no trap bullets/);
  } finally {
    fixture.cleanup();
  }
});

test("handoff GOTCHAS tags are checked through the shared root", () => {
  const fixture = makeFixture();
  try {
    writeHandoff(fixture.legacyDir, 1,
      "Tag prefix from: `[test] [basalt]`.\n\n- [basalt] **Trap** - text.\n");
    let result = runChecker(fixture);
    assert.equal(result.status, 0, output(result));

    writeFileSync(join(fixture.legacyDir, "GOTCHAS.md"),
      "Tag prefix from: `[test] [basalt]`.\n\n- [engine] **Trap** - text.\n");
    result = runChecker(fixture);
    assert.equal(result.status, 1, output(result));
    assert.match(output(result), /GOTCHAS\.md:\d+: GOTCHAS trap uses undeclared tag \[engine\]/);
  } finally {
    fixture.cleanup();
  }
});

test("onboarding lists and docs map cover CODE_OF_CONDUCT and ENGINE_KNOBS", () => {
  const onboarding = readFileSync(join(here, "check-onboarding.ps1"), "utf8");
  assert.match(onboarding, /"CODE_OF_CONDUCT\.md"/);
  assert.match(onboarding, /"docs\/reference\/ENGINE_KNOBS\.md"/);
  const map = readFileSync(join(repoRoot, "docs", "DOCS_README.md"), "utf8");
  assert.match(map, /\[CODE_OF_CONDUCT\.md\]\(\.\.\/CODE_OF_CONDUCT\.md\)/);
  assert.match(map, /\[docs\/reference\/ENGINE_KNOBS\.md\]\(reference\/ENGINE_KNOBS\.md\)/);
});

test("CLI rejects malformed arguments and prints help", () => {
  const cases = [
    [["--root"], /--root needs a directory argument/],
    [["--root", "--help"], /--root needs a directory argument/],
    [["--root", "a", "--root", "b"], /--root given more than once/],
    [["--unknown"], /unknown argument: --unknown/],
  ];
  for (const [args, expected] of cases) {
    const result = spawnSync(process.execPath, [checkerPath, ...args], { encoding: "utf8" });
    assert.equal(result.status, 2, `${args.join(" ")}: ${output(result)}`);
    assert.match(result.stderr, expected, args.join(" "));
  }
  const help = spawnSync(process.execPath, [checkerPath, "--help"], { encoding: "utf8" });
  assert.equal(help.status, 0, output(help));
  assert.match(help.stdout, /Usage: node scripts\/check-docs\.mjs \[--root <dir>\]/);
});

process.exit(failed > 0 ? 1 : 0);
