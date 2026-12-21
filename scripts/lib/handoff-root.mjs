// Resolves the handoff layer root (the PowerShell twin lives beside this file).
// Order: SIMPLEHARN_HANDOFF, the sibling ../SimpleHarn_handoff directory, then
// the legacy <repo>/handoff. Returns null when none exists. A candidate counts
// only when it is a directory, matching the PowerShell Test-Path -PathType Container.

import { statSync } from "node:fs";
import { dirname, join, resolve } from "node:path";

function isDirectory(path) {
  try {
    return statSync(path).isDirectory();
  } catch {
    return false;
  }
}

export function handoffRoot(repoRoot) {
  const fromEnv = process.env.SIMPLEHARN_HANDOFF;
  if (fromEnv && isDirectory(fromEnv)) return resolve(fromEnv);
  const sibling = join(dirname(resolve(repoRoot)), "SimpleHarn_handoff");
  if (isDirectory(sibling)) return sibling;
  const legacy = join(resolve(repoRoot), "handoff");
  if (isDirectory(legacy)) return legacy;
  return null;
}
