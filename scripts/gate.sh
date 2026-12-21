#!/usr/bin/env bash
# Cardless gate: the executable form of the command list and tiers in
# docs/process/VERIFICATION.md. Linux primary runner; scripts/gate.ps1 is the
# Windows twin and both implement the same commands and tier switches.
#
# The gate never starts an engine, never loads a model, never binds a port,
# and never calls a live harness. It runs the commands in order, stops on
# the first failure, and prints PASS/FAIL per command plus the overall result.
# Counts are taken from the command output only; nothing is hardcoded.
# The cargo commands carry `--features tray`: that is the shipped feature set
# (a Windows release builds with `--features tray`), so the gate exercises the
# tray module and every tray pin exactly as the release binary carries them.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

FAST=0
for arg in "$@"; do
  case "$arg" in
    --fast|-Fast) FAST=1 ;;
    *)
      echo "FAIL gate.sh :: unknown argument: $arg" >&2
      exit 1
      ;;
  esac
done

NAMES=(
  "cargo check --all-targets --features tray"
  "cargo test --features tray"
  "cargo clippy --all-targets --features tray -- -D warnings"
  "cargo fmt --check"
  "node tests/webui/webui_dom_test.mjs"
  "node scripts/check-docs.mjs"
  "node scripts/check-instructions.mjs"
  "node scripts/check-comments.mjs -Fail"
  "node scripts/check-test-paths.mjs"
  "node scripts/check-engine-knobs.mjs"
  "node scripts/check-findings.mjs --strict"
  "node scripts/check-tasks.mjs -Strict"
  "node scripts/check-release-sums.test.mjs"
)

EXES=(cargo cargo cargo cargo node node node node node node node node node)

ARG_LINES=(
  "check --all-targets --features tray"
  "test --features tray"
  "clippy --all-targets --features tray -- -D warnings"
  "fmt --check"
  "tests/webui/webui_dom_test.mjs"
  "scripts/check-docs.mjs"
  "scripts/check-instructions.mjs"
  "scripts/check-comments.mjs -Fail"
  "scripts/check-test-paths.mjs"
  "scripts/check-engine-knobs.mjs"
  "scripts/check-findings.mjs --strict"
  "scripts/check-tasks.mjs -Strict"
  "scripts/check-release-sums.test.mjs"
)

FAST_INDICES=(0 3 4 5 6 7 8 9 10 11 12)
ALL_INDICES=(0 1 2 3 4 5 6 7 8 9 10 11 12)

if [ "$FAST" -eq 1 ]; then
  INDICES=("${FAST_INDICES[@]}")
else
  INDICES=("${ALL_INDICES[@]}")
fi

show_counts() {
  # Print only counts the command itself printed. Never invent a count.
  local name="$1" output="$2"
  local line passed failed
  if [[ "$name" == node\ * ]]; then
    passed=0
    failed=0
    while IFS= read -r line; do
      if [[ "$line" =~ ^PASS[[:space:]] ]]; then
        passed=$((passed + 1))
      fi
      if [[ "$line" =~ ^FAIL[[:space:]] ]]; then
        failed=$((failed + 1))
      fi
    done <<< "$output"
    echo "COUNTS $name: $passed passed, $failed failed (from tool output)"
    return
  fi
  while IFS= read -r line; do
    if [[ "$line" == *"test result:"* ]]; then
      line="${line#"${line%%[![:space:]]*}"}"
      line="${line%"${line##*[![:space:]]}"}"
      echo "COUNTS $name: $line"
    fi
  done <<< "$output"
}

overall_pass=1

for i in "${INDICES[@]}"; do
  name="${NAMES[$i]}"
  exe="${EXES[$i]}"
  arg_line="${ARG_LINES[$i]}"

  if ! command -v "$exe" >/dev/null 2>&1; then
    echo "FAIL $name :: executable not found: $exe"
    overall_pass=0
    break
  fi

  echo "RUN $name"
  start="$(date +%s.%N)"
  read -r -a step_args <<< "$arg_line"
  if output="$("$exe" "${step_args[@]}" 2>&1)"; then
    code=0
  else
    code=$?
  fi
  end="$(date +%s.%N)"
  duration="$(awk -v start="$start" -v end="$end" 'BEGIN { printf "%.1f", end - start }')"

  if [[ -n "$output" ]]; then
    printf '%s\n' "$output"
  fi

  show_counts "$name" "$output"
  if [ "$code" -eq 0 ]; then
    echo "PASS $name (exit 0, ${duration}s)"
  else
    echo "FAIL $name (exit $code, ${duration}s)"
    overall_pass=0
    break
  fi
done

if [ "$overall_pass" -eq 1 ]; then
  echo "GATE PASS (cardless)"
  exit 0
fi

echo "GATE FAIL (cardless): stop on the first failed command, fix the cause, re-run."
exit 1
