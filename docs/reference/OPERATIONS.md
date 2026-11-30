---
title: Operations reference
owner: operator
status: active
audience: [user, contributor, agent]
source_of_truth_for: [autostart, file layout, upgrade, uninstall, backup, log retention]
last_reviewed: 2026-11-26
review_trigger: behavior-change, release
---

# Operations reference

Up: `docs/DOCS_README.md`. This file owns autostart, file layout, upgrade,
uninstall, backup, and log retention. The sections describe Windows, the
tray-and-registry platform. On Linux the harness is headless: start it from a
shell or your init system, stop it with Ctrl+C (SIGINT); it closes the
listeners and kills its engine group, and the harness has no SIGTERM handler.
A service unit needs `ExecStop=/bin/kill -INT $MAINPID` because systemd's
default stop signal is SIGTERM. The single-instance lock lives at
`/dev/shm/simpleharn-<uid>.lock`, or at `/tmp/simpleharn-<uid>.lock` on a host
without a `/dev/shm` directory.

On Windows, a console Ctrl+C or Ctrl+Break requests the same clean shutdown as
the tray Exit: the harness logs `shutdown requested`, closes the listeners, and
kills its engine group. Closing the console window still takes the OS default;
the kill-on-close job reaps the engines either way.

## Autostart

Manual launch: double-click `SimpleHarn.vbs` beside the exe to start the harness
with no console window. Run `simpleharn.exe` directly when you want the live
tracing console. The launcher starts the exe in its own folder and passes no
arguments. When you run `simpleharn.exe` directly and the boot fails, the
console stays open with the reason and waits for Enter; a fatal error that ends
the serve loop does the same. A redirected launch, a hidden window, and the
`.vbs` launcher do not wait.

Replace `<install-dir>` below with the folder that holds
`simpleharn.exe` and `autostart.vbs`. Create `autostart.vbs` at the path
the `Run` key below names. It runs the harness hidden at logon, once:

```vb
Option Explicit
Dim dir, exe, sh, wmi, procs
dir = "<install-dir>"
exe = dir & "\simpleharn.exe"
If Not CreateObject("Scripting.FileSystemObject").FileExists(exe) Then WScript.Quit 1
Set sh = CreateObject("WScript.Shell")
Set wmi = GetObject("winmgmts:\\.\root\cimv2")
Set procs = wmi.ExecQuery("Select * from Win32_Process Where Name = 'simpleharn.exe'")
If procs.Count > 0 Then WScript.Quit 0
sh.CurrentDirectory = dir
sh.Run """" & exe & """", 0, False
```

```powershell
# register / unregister
Set-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name SimpleHarn -Value 'wscript.exe "<install-dir>\autostart.vbs"'
Remove-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name SimpleHarn
```

## File layout

The harness keeps its state beside the exe:

| Item | Role |
|---|---|
| `simpleharn.exe` | The harness itself. |
| `simpleharn.json` | The config file, beside the exe. `SIMPLEHARN_CONFIG` overrides the path. |
| `ModelConf\` | The catalog directory. Default `<exe dir>\ModelConf`. |
| `logs\` | The harness log and the engine child logs. |
| `.simpleharn\strata-profiles\` | The rendered strata profile JSONs, written at each load. |
| `.simpleharn\basalt-profiles\` | The rendered basalt profile JSONs, written at each load. |
| `.simpleharn\maya-profiles\` | The rendered maya config JSONs, written at each load. |
| `.simpleharn\xolotl-profiles\` | The rendered xolotl serve profiles, written at each load. |
| `ninfer-claims.json` | The ninfer claim ledger beside the harness exe. |
| `autostart.vbs` | Present only when you registered autostart, at the path the `Run` key names. |

The repository carries an exact copy of the canonical ninfer launch template
as `ninfer-autostart-template.sh` at the repository root. The release package
does not include it.

## Upgrade

Stop the running harness (the tray menu offers Exit). Back up
`simpleharn.json` and `ModelConf` first. Then replace `simpleharn.exe`
with the new exe and start the harness again. Keep the existing
`simpleharn.json` and `ModelConf`: the config file beside the exe is
authoritative, and the catalog carries over unchanged.

From a pre-rename build: rename the config file to `simpleharn.json`
before the first start, and replace the pre-rename environment names
with the `SIMPLEHARN_*` names. The harness ignores the old file names and
the old environment names. It does not migrate them.

## Uninstall

Stop the app through the tray menu (Exit). Remove the autostart entry with
the `Remove-ItemProperty` command in Autostart above. Then remove the
install folder.

## Backup

Copy `simpleharn.json` and `ModelConf`; together they are your harness
config and your model catalog. Logs in `logs\` are runtime artifacts and are
disposable.

## Log retention

Logs live in `logs/` next to the exe. The harness keeps **its own**
streaming log, `logs/harness-<boot-epoch>.log`. Each event is one JSON
line, written unbuffered, so a killed process keeps what it logged. The
file is never quieter than `INFO`, whatever `SIMPLEHARN_LOG` asks for, and
it rolls to a new generation at 8 MiB. The last 10 harness log files
survive, rolled generations included. Engine children keep
`logs/<model>-<epoch>.log`. Per model, the newest five launches' client
captures and container snapshots survive; the harness log budget is
separate and can neither consume nor add to that per-model budget.

## Recovery

For repeatable recovery procedures (a down listener, a stuck release, a
stale row, a foreign resident, wrong-looking free memory), see
[RUNBOOK.md](RUNBOOK.md).
