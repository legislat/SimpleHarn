# Cardless gate: the executable form of the command list and tiers in
# docs/process/VERIFICATION.md. PowerShell 5.1 compatible. The Linux twin is
# scripts/gate.sh (Linux primary), which implements the same commands and
# tier switches (--fast or -Fast there, -Fast here).
#
# The gate never starts an engine, never loads a model, never binds a port,
# and never calls a live harness. It runs the commands in order, stops on
# the first failure, and prints PASS/FAIL per command plus the overall result.
# Counts are taken from the command output only; nothing is hardcoded.
# The cargo commands carry `--features tray`: that is the shipped feature set
# (a Windows release builds with `--features tray`), so the gate exercises the
# tray module and every tray pin exactly as the release binary carries them.

$ErrorActionPreference = 'Continue'

# No param block: parse raw $args so only the exact -Fast spelling is accepted.
$fast = $false
foreach ($arg in $args) {
  if ($arg -ceq '-Fast') {
    $fast = $true
    continue
  }
  Write-Output ("FAIL gate.ps1 :: unknown argument: " + $arg)
  Write-Output 'GATE FAIL (cardless): unknown argument, no command ran.'
  exit 1
}

$gate = @(
  @{ Name = 'cargo check --all-targets --features tray'; Exe = 'cargo'; CmdArgs = @('check', '--all-targets', '--features', 'tray') },
  @{ Name = 'cargo test --features tray'; Exe = 'cargo'; CmdArgs = @('test', '--features', 'tray') },
  @{ Name = 'cargo clippy --all-targets --features tray -- -D warnings'; Exe = 'cargo'; CmdArgs = @('clippy', '--all-targets', '--features', 'tray', '--', '-D', 'warnings') },
  @{ Name = 'cargo fmt --check'; Exe = 'cargo'; CmdArgs = @('fmt', '--check') },
  @{ Name = 'node tests/webui/webui_dom_test.mjs'; Exe = 'node'; CmdArgs = @('tests/webui/webui_dom_test.mjs') },
  @{ Name = 'node scripts/check-docs.mjs'; Exe = 'node'; CmdArgs = @('scripts/check-docs.mjs') },
  @{ Name = 'node scripts/check-instructions.mjs'; Exe = 'node'; CmdArgs = @('scripts/check-instructions.mjs') },
  @{ Name = 'node scripts/check-comments.mjs -Fail'; Exe = 'node'; CmdArgs = @('scripts/check-comments.mjs', '-Fail') },
  @{ Name = 'node scripts/check-test-paths.mjs'; Exe = 'node'; CmdArgs = @('scripts/check-test-paths.mjs') },
  @{ Name = 'node scripts/check-engine-knobs.mjs'; Exe = 'node'; CmdArgs = @('scripts/check-engine-knobs.mjs') },
  @{ Name = 'node scripts/check-findings.mjs --strict'; Exe = 'node'; CmdArgs = @('scripts/check-findings.mjs', '--strict') },
  @{ Name = 'node scripts/check-tasks.mjs -Strict'; Exe = 'node'; CmdArgs = @('scripts/check-tasks.mjs', '-Strict') },
  @{ Name = 'node scripts/check-release-sums.test.mjs'; Exe = 'node'; CmdArgs = @('scripts/check-release-sums.test.mjs') }
)

function Show-Counts([string]$name, [string[]]$output) {
  # Print only counts the command itself printed. Never invent a count.
  if ($name -like 'node *') {
    $passed = @($output | Where-Object { $_ -match '^PASS ' }).Count
    $failed = @($output | Where-Object { $_ -match '^FAIL ' }).Count
    Write-Output ("COUNTS " + $name + ": " + $passed + " passed, " + $failed + " failed (from tool output)")
    return
  }
  foreach ($line in $output) {
    if ($line -match 'test result:') {
      Write-Output ("COUNTS " + $name + ": " + $line.Trim())
    }
  }
}

if ($fast) {
  # Fast tier: cargo check, cargo fmt --check, webui DOM, and every node checker.
  $indices = @(0, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12)
} else {
  $indices = 0..12
}

$overallPass = $true

foreach ($index in $indices) {
  $step = $gate[$index]
  if (-not (Get-Command $step.Exe -CommandType Application -ErrorAction SilentlyContinue)) {
    Write-Output ("FAIL " + $step.Name + " :: executable not found: " + $step.Exe)
    $overallPass = $false
    break
  }

  Write-Output ("RUN " + $step.Name)
  $stopwatch = [System.Diagnostics.Stopwatch]::StartNew()
  $argList = $step.CmdArgs
  $output = & $step.Exe @argList 2>&1 | ForEach-Object { $_.ToString() }
  $stopwatch.Stop()
  $code = $LASTEXITCODE
  $duration = [Math]::Round($stopwatch.Elapsed.TotalSeconds, 1)

  foreach ($line in $output) {
    Write-Output $line
  }

  if ($code -eq 0) {
    Show-Counts $step.Name $output
    Write-Output ("PASS " + $step.Name + " (exit 0, " + $duration + "s)")
  } else {
    Show-Counts $step.Name $output
    Write-Output ("FAIL " + $step.Name + " (exit " + $code + ", " + $duration + "s)")
    $overallPass = $false
    break
  }
}

if ($overallPass) {
  Write-Output 'GATE PASS (cardless)'
  exit 0
}

Write-Output 'GATE FAIL (cardless): stop on the first failed command, fix the cause, re-run.'
exit 1
