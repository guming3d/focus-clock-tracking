# focus-clock-tracking

[简体中文](README.zh-CN.md)

I built this small Windows app in Rust to time my focus sessions and see where my day went. It runs locally, without an account or cloud service.

| Focus | Retrospective | App usage |
| --- | --- | --- |
| ![25-minute timer with an optional topic field](assets/screenshots/focus.png) | ![Four completed sessions with topics and durations](assets/screenshots/retrospective.png) | ![Daily timeline and time spent in each app](assets/screenshots/app-usage.png) |

1. **Focus:** Choose 10, 15, 20, or 25 minutes. Add an optional topic and select **Start focus**.
2. **Retrospective:** Review completed sessions and open **Activity** to see app switches during a session.
3. **App usage:** Select **Enable tracking** for all-day reports. Pick a day on the weekly or monthly chart, then select **Timeline** to see each visit.

To keep the timer running when you close the window, choose **Apps → Run in background**. Right-click the tray icon and select **Exit** to quit.

## Run on Windows

With [rustup](https://rustup.rs/) installed, run these commands in PowerShell from the repository root:

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal
.\build.ps1
.\target\release\focus-clock-tracking.exe
```

**Privacy:** All-day tracking is off by default. Tracking during focus sessions has a separate switch under **Apps**. App logs contain foreground app names and time intervals, not window titles, URLs, or keystrokes. Data stays in `%LOCALAPPDATA%\FocusClock`. All-day logs are capped at 16 MB, with up to 90 days of timelines and 12 months of totals.
