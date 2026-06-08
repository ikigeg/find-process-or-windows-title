# RF2 Unusual Window Monitor

Small Windows utility for monitoring unusual rFactor2 / rFactor2 Dedicated windows and appending structured JSON log entries to the existing game-daemon log.

This was created to detect native rFactor2 error dialogs such as:

- Error / Another instance of rFactor2 is already running.
- Server network initialize error / Ensure ports set in multiplayer.ini are available.

The monitor is intentionally rFactor2-specific. It is not intended to be a general-purpose window/process monitor.

---

## Behaviour

The application repeatedly scans the current interactive Windows desktop session for visible rFactor2 dialog windows.

It only considers windows where:

- the process is rFactor2.exe or rFactor2 Dedicated.exe
- the top-level window class is #32770
- the window is visible
- the title or child static text contains a known unusual/error phrase

It extracts useful diagnostic text from native child controls, then appends a single JSON log line when the window state changes.

The monitor logs:

- rf2_unusual_window_appeared
- rf2_unusual_window_disappeared

It does not repeatedly log the same window every poll. A window is logged once when it appears, then again when it disappears. If it appears again later, it is logged again.

---

## Example log line

```json
{
  "className": "Rf2UnusualWindowMonitor",
  "hostname": "BEE66-SP",
  "level": "warn",
  "message": "rFactor2 unusual window appeared: Server network initialize error - Ensure ports set in multiplayer.ini are available.",
  "service": "game-daemon",
  "timestamp": "2026-06-08T20:04:00.809Z",
  "version": "CUSTOM",
  "eventType": "rf2_unusual_window_appeared",
  "processName": "rFactor2 Dedicated.exe",
  "pid": 8516,
  "ppid": 6780,
  "windowTitle": "Server network initialize error",
  "windowClass": "#32770",
  "diagnostic": "Ensure ports set in multiplayer.ini are available."
}
```

Disappearing windows are logged at info level, even if the original appearance was a warning.

---

## Log format

The monitor appends JSON-lines to the same style of log used by game-daemon.

Fields include:

| Field       | Description                                                   |
| ----------- | ------------------------------------------------------------- |
| className   | Always Rf2UnusualWindowMonitor                                |
| hostname    | Windows hostname                                              |
| level       | warn for unusual/error appearances, info for disappearances   |
| message     | Human-readable summary                                        |
| service     | Always game-daemon                                            |
| timestamp   | UTC timestamp in ISO format                                   |
| version     | Version value passed by CLI, default CUSTOM                   |
| eventType   | rf2_unusual_window_appeared or rf2_unusual_window_disappeared |
| processName | RF2 process name                                              |
| pid         | Process ID                                                    |
| ppid        | Parent process ID                                             |
| windowTitle | Native window title                                           |
| windowClass | Native window class, usually #32770                           |
| diagnostic  | Extracted useful child-window text                            |

---

## Build

Requires Rust on Windows.

`powershell cargo build --release`

The executable will be created at:

`powershell .\target\release\rf2-unusual-window-monitor.exe`

---

## Usage

powershell .\rf2-unusual-window-monitor.exe `  --log-file "C:\Path\To\game-daemon.log"` --interval-seconds 10 `  --version "CUSTOM"` --suppress-initial

### Options

| Option             | Required | Default | Description                                                |
| ------------------ | -------: | ------: | ---------------------------------------------------------- |
| --log-file         |      Yes |    none | Path to the game-daemon JSON-lines log file                |
| --interval-seconds |       No |      10 | Poll interval in seconds                                   |
| --version          |       No |  CUSTOM | Value written to the log version field                     |
| --once             |       No |   false | Run one scan and exit                                      |
| --suppress-initial |       No |   false | Do not log windows already present when the monitor starts |

---

## Recommended production command

```powershell
C:\Tools\rf2-unusual-window-monitor.exe `
--log-file "C:\Path\To\game-daemon.log" `
--interval-seconds 10 `
--version "CUSTOM" `
--suppress-initial
```

`--suppress-initial` is recommended so that restarting the monitor does not flood the log with windows that already existed before the monitor started.

---

## Safe test command

Use a temporary log file first:

```powershell
.\target\release\rf2-unusual-window-monitor.exe `
--log-file "C:\Temp\rf2-window-test.log" `
--interval-seconds 10 `
--version "CUSTOM"`
--once
```

Inspect the output:

`powershell Get-Content C:\Temp\rf2-window-test.log`

Note that `--once` will log currently visible matching windows as appeared, unless combined with `--suppress-initial`.`

---

## Detection notes

The monitor currently focuses on visible native rFactor2 dialog windows.

The main useful cases observed so far are:

```text
Title: Error Diagnostic: Another instance of rFactor2 is already running.
```

```text
Title: Server network initialize error Diagnostic: Ensure ports set in multiplayer.ini are available.
```

Normal RF2 render/helper windows are ignored, including classes such as:

```text
DIEmWin
CUBERealtime
IME
MSCTFIME
UI
```

Normal dedicated server setup labels such as `Mech Failures` should not be logged.

---

## Running via Ansible

This monitor needs to run in the same interactive desktop session as rFactor2.

Do not run it as a normal background service or plain SYSTEM process from WinRM and expect it to see the RF2 windows. Windows services usually run in session 0 and do not have access to the logged-in user’s desktop windows.

Recommended approach:

- install the executable to a fixed path, for example C:\Tools\rf2-unusual-window-monitor.exe
- create a scheduled task that runs at logon for the same user/session that launches RF2
- ensure that user has append/write access to the game-daemon log file

Example scheduled task shape:

```yaml
- name: Create RF2 unusual window monitor task
  community.windows.win_scheduled_task:
    name: RF2 Unusual Window Monitor
    description: Monitor visible rFactor2 error dialogs and append to game-daemon log
    actions:
      - path: C:\Tools\rf2-unusual-window-monitor.exe
        arguments: >-
          --log-file "C:\Path\To\game-daemon.log"
          --interval-seconds 10
          --version CUSTOM
          --suppress-initial
    triggers:
      - type: logon
        user_id: "{{ game_user }}"
    username: "{{ game_user }}"
    password: "{{ game_user_password }}"
    run_level: highest
    state: present
    enabled: true
```

If it needs to be started immediately after deployment, launch it inside the active interactive session rather than the WinRM session.

---

## Performance

The monitor is designed to be low impact.

At each poll it:

1. enumerates visible top-level windows
2. filters to native dialog windows
3. checks whether the process is rFactor2/rFactor2 Dedicated
4. extracts child text only for matching RF2 dialogs
5. appends a log line only when a window appears or disappears

The default 10 second interval is recommended for production.

The PPID map is built once per scan, rather than snapshotting the process list for every window.

---

## Known limitations

- It only detects native Windows dialogs that expose their text through Win32 controls.
- If rFactor2 renders an error directly inside a graphics surface, this monitor may not see the message.
- It must run in the interactive desktop session where RF2 is running.
- The unusual/error phrase list is intentionally conservative and may need expanding if new RF2 dialogs are discovered.

---

## Troubleshooting

### No log entries are written

Check:

- the monitor is running in the same logged-in desktop session as RF2
- the RF2 error dialog is visible
- the log file path exists or the parent directory exists
- the user running the monitor has permission to append to the log file
- the window title or diagnostic text contains one of the monitored phrases

### Startup logs too many existing windows

Run with:

```powershell
--suppress-initial
```

### A normal RF2 window is being logged

Tighten the positive phrase list in:

```rust
is_unusual_rf2_dialog(...)
```

and make sure common labels are not being treated as diagnostics.

### An expected RF2 error is not being logged

Temporarily run a diagnostic build or one-shot version that prints all RF2 #32770 window titles and child Static text. Add the new phrase to the detection list once confirmed.
