# tokenwatch

[![CI](https://github.com/B055-dev/tokenwatch/actions/workflows/ci.yml/badge.svg)](https://github.com/B055-dev/tokenwatch/actions/workflows/ci.yml) [![Release](https://img.shields.io/github/v/release/B055-dev/tokenwatch)](https://github.com/B055-dev/tokenwatch/releases/latest)

Live token usage, estimated cost and plan limits for **Claude Code** and **Codex**, in a small native desktop app. Experimental readers also support Gemini CLI and OpenCode.

> **Upgrading to v0.2.1?** Quit tokenwatch from the tray before replacing the executable. Claude login support has been removed. Choose a [local limits source](#getting-started) if you used it. See the [changelog](CHANGELOG.md) for the full release notes.

Like [`ccusage`](https://github.com/ryoppippi/ccusage), but with a GUI. Written in Rust with [egui](https://github.com/emilk/egui).

![The tokenwatch window, showing token totals, plan limits and daily activity](docs/main.png)

<sub>Screenshots use made-up sample data.</sub>

## Features

- **Live usage:** tokens, cost, requests and burn rate, read from local logs. Filter by tool, today, 7 days, 30 days, all time or an inclusive custom date range.
- **Reports:** compare against the previous period, see projects by token count and export matching requests to CSV or JSON.
- **Alerts:** set a monthly budget and get desktop notifications for high usage, thresholds and resets.
- **Offline mode:** pause requests and use previously downloaded prices.
- **Plan limits:** how much of your 5-hour and weekly limits you've used, and when they reset if the source supplies reset times.
- **Overlay:** an optional always-on-top pill at the top of your screen that expands when you hover it.
- **Copy summary:** your usage as plain text, ready to paste into Discord or Slack.
- **Tray and startup:** can keep running in the tray and start when you sign in. Both are optional.
- **Private:** no telemetry, and your usage data is never uploaded. See [Privacy](#privacy).

## Install

### Download

Get the file for your system from the [latest release](../../releases/latest):

| System | File | Status |
|---|---|---|
| Windows (x64) | `tokenwatch-windows-x64.exe` | Tested on Windows 11 |
| macOS (Apple silicon app) | `tokenwatch-macos-arm64.zip` | Local app bundle smoke-tested; see below |
| macOS (Apple silicon CLI binary) | `tokenwatch-macos-arm64` | Standalone executable |
| Linux (x64) | `tokenwatch-linux-x64` | **Untested** |

> [!WARNING]
> Linux builds have not been tested interactively. macOS testing covers a local app bundle on Apple silicon: dashboard, live usage, overlay expansion/collapse and restoring a hidden window through a second launch. Login startup and notifications still need verification.

On macOS, extract the ZIP and open `Token Watch.app`. The standalone binaries are single files with no installer, so put them wherever you like. On macOS and Linux, make standalone binaries executable first with `chmod +x`.

Windows or macOS may warn you when opening an unsigned build. If you'd rather not run an unsigned binary, build it yourself.

### Build from source

You need a recent stable [Rust toolchain](https://rustup.rs). From a clone of this repository:

```sh
cargo build --release --locked
```

The binary is `target/release/tokenwatch` (`tokenwatch.exe` on Windows). On Linux, install the packages listed in [ci.yml](.github/workflows/ci.yml) first.

On macOS, build a Finder-launchable app bundle with:

```sh
sh scripts/build-macos.sh
open "target/release/Token Watch.app"
```

The script uses the macOS command-line tools to sign the local build with an ad hoc signature. Pass `debug` for a development build. Keep the app at a stable path before enabling **Open at login** or connecting a Claude status line.

For builds with SHA256SUMS, compare the hash of your binary against that file. See [release verification](docs/RELEASING.md) for commands and signing information.

## Getting started

Open tokenwatch to see local token counts and Codex limits. Claude plan limits are optional. You can enable either source, both or neither. Tokenwatch does not read Claude login credentials or contact Anthropic.

### Claude Code terminal status line

Select **Connect → Use status line** in Usage limits. If Desktop is already enabled, select **Connect status line** instead. Claude Code sends percentages and reset times through its [documented status line](https://code.claude.com/docs/en/statusline) while you use it in a terminal.

- Tokenwatch backs up Claude Code’s `settings.json` to `settings.json.tokenwatch-backup` and registers itself as the status line command. If you already had a status line, tokenwatch runs it and passes its output through.
- **Disconnect status line** restores your previous command and leaves the Desktop preference unchanged. If you move tokenwatch, reconnect to update the executable path.

### Claude Desktop history (experimental)

**Off by default, including after an upgrade.** To opt in, open **Settings → Claude Desktop · Experimental**. You can also choose **Connect → Enable Desktop** when neither source is connected. Desktop works on its own without editing Claude Code settings or requiring a terminal.

While enabled, tokenwatch reads Claude Desktop’s local `plan-usage-history.json` (version 2) for five-hour and weekly percentages. This unofficial format may change. The dashboard shows the snapshot age. Desktop supplies no reset times, and the figures may be stale until Claude Desktop writes another sample. Tokenwatch hides five-hour samples after five hours and weekly samples after seven days.

When both sources are enabled, the newest usable report wins. The terminal report wins a tie. Turn off the Desktop switch to stop reading its history without disconnecting the terminal. The same preferences apply to `--summary` and `--dump`.

## Overlay

![The overlay collapsed into a small pill, and expanded with usage by tool](docs/overlay.png)

Turn it on with the **Overlay** button. The pill shows today's tokens, the cost and one limit. Hover it for a breakdown by tool, with reset times when available.

By default it shows whichever limit is closest to running out. To pick another, click a limit in the expanded overlay or the main window, or use **Overlay gauge** in Settings. Click the chosen limit again to go back to automatic.

The overlay keeps running while the main window is minimized or in the tray.

## Settings

Click the gear icon in the top-right corner.

| Setting | Default | What it does |
|---|---|---|
| **Start with Windows** (or **Open at login**) | Off | Starts tokenwatch when you sign in, hidden in the tray, or minimized if the tray is off. If you move the file, turn this off and on again. |
| **Keep running in the tray** | On | Closing or minimizing the window hides it in the tray. When this is off, closing the window quits the app. |
| **Overlay** | Off | Shows the overlay. |
| **Overlay gauge** | Closest to running out | Chooses the limit shown in the overlay and tray tooltip. |
| **Monthly budget** | $0 | Compares estimated calendar-month spending across all tools. Zero disables the budget. |
| **Claude Desktop · Experimental** | Off | Reads local Claude Desktop plan snapshots independently of the Claude Code status line. |
| **Desktop notifications** | Off | Enables budget, high burn, threshold and reset alerts. Allow notifications in your OS. |
| **Usage thresholds** | 75%, 90%, 100% | Alerts per threshold during a window while running. A jump past several reports the highest one. |
| **High burn** | 0 | Five-minute average tokens per minute across tools. Zero disables it. |
| **Offline mode** | Off | Pauses price downloads and release checks. In-flight requests can finish. Restart online to refresh prices. |
| **Check GitHub for updates** | Off | Check for a newer release on startup or choose **Check now**. Downloads are manual. |

Only one copy runs at a time. Launching the executable again brings the existing window forward. On macOS, use `open -n "Token Watch.app"` to send a new launch to an already running app.

### Test notifications

Enable **Desktop notifications** and choose **Send test notification**. On Windows, alerts appear under **tokenwatch**. If alerts are missing, check **Settings → System → Notifications → tokenwatch** and Do not disturb. Older alerts can remain under PowerShell in Notification Center.

Windows registers the sender for the current user on the first notification or manual test. The app stores its name and icon path in `HKCU\Software\Classes\AppUserModelId\B055dev.Tokenwatch` and writes `notification.png` in the tokenwatch data folder. No administrator access or PowerShell script is required. Turning alerts off stops automatic notifications and keeps the registration for future use.

## Reports and forecasts

- **Custom** accepts local dates in YYYY-MM-DD format. The end date is included. Previous periods use the same number of calendar days, so today compares a partial day with all of yesterday. Monthly budget, plan limits and burn rate stay live regardless of date filters.
- **Projects** groups by working directory name. Directories with the same name are combined. Missing names appear as Unassigned. Gemini reports the session folder identifier.
- **CSV** and **JSON** save one row per matching request in Downloads, falling back to your home folder. They include timestamps, tool, model, project, token counts and cost estimates. Unknown prices are blank or null. Check files for identifying details before sharing.
- Forecasts use up to one hour of observed plan percentages from the current run. They appear after at least three minutes of rising utilization when 100% is projected before reset. Samples older than 15 minutes suppress the forecast. Provider accounting and your pace can change.
- The budget tracks API list price estimates, including partial totals. It cannot cap usage or measure the actual subscription bill.

## Privacy

- Usage is read from local log files and never uploaded. There is no telemetry or analytics.
- When online, tokenwatch can make these requests:
  - It checks the latest release at api.github.com only when you enable update checks or request one.
  - It downloads [LiteLLM's public price list](https://github.com/BerriAI/litellm/blob/main/model_prices_and_context_window.json) when it starts.
- Preferences and saved limits stay in tokenwatch's data folder (`%LOCALAPPDATA%\tokenwatch` on Windows).
- The OS cache directory under tokenwatch holds prices.json and usage-v1.sqlite. The database stores log paths, offsets, timestamps, deduplication identifiers, project names, model names, counts and Codex limits. It does not store prompts or answers. Close tokenwatch and delete the database to clear it. The next scan rebuilds it. Deleted logs may leave cached metadata.
- Only when you enable Claude Desktop history does tokenwatch look for `plan-usage-history.json` in the Claude configuration folder or, on Windows, under `%LOCALAPPDATA%\Claude-Data\claude_*`. It reads snapshots locally and does not modify that file.
- Status line mode writes a settings backup and a per-profile restoration file next to Claude settings. Treat them as private. An existing status line command runs as before and has its own network behavior.

## How it counts

| Tool | Logs | Counting |
|---|---|---|
| Claude Code | `~/.claude/projects`, `~/.config/claude/projects` or `$CLAUDE_CONFIG_DIR` | Each response is counted once, by message and request ID |
| Codex | `~/.codex/sessions` and `archived_sessions`, or the same folders in `$CODEX_HOME` | `token_count` events, without the copies in forked or sub-agent sessions |
| Gemini CLI (experimental) | `~/.gemini/tmp/*/chats/*.jsonl` | Gemini messages with token summaries, including thoughts. Legacy JSON files are skipped. |
| OpenCode (experimental) | `~/.local/share/opencode/opencode.db` or `$XDG_DATA_HOME/opencode/opencode.db` | Read-only SQLite query for assistant message token totals. |

tokenwatch checks known log files every 2 seconds and discovers new files every 20 seconds. Costs are estimates at API list prices, not what your subscription charges you. Models missing from the price list show `—`. A trailing + marks a subtotal with some unpriced requests. The price card displays coverage.

## Command line

| Flag | What it does |
|---|---|
| `--version` | Prints the installed version |
| `--test-notification` | Sends one test alert without changing your automatic alert settings |
| `--summary` | Prints today's usage, in the same format as **Copy summary** |
| `--dump` | Prints totals per model, for checking against `ccusage` |
| `--autostart on` / `--autostart off` | Turns starting at sign-in on or off |
| `--connect-claude` / `--disconnect-claude` | Sets up or removes the status line option |
| `--minimized` | Starts hidden in the tray, or minimized if the tray is off |

## Platform support

| | Windows | macOS | Linux |
|---|---|---|---|
| **Tested by hand** | Yes, on Windows 11 | Dashboard and overlay, Apple silicon | Not yet |
| **Tray icon** | Yes | Yes | No |
| **Start at sign-in** | Yes | Yes | Yes |
| **Overlay** | Yes | Rounded, transparent background | Rectangular background |

If you try it on macOS or Linux, please open an issue to say how it went.

## Contributing

Bug reports and pull requests are welcome. Use synthetic examples and redact credentials, project names, private paths and conversation content. See [SECURITY.md](SECURITY.md) for private reporting. Before opening a pull request, run:

```sh
cargo fmt --check
cargo test --locked
cargo build --locked
cargo clippy --locked --all-targets -- -D warnings
```

`cargo run` starts a debug build, which keeps a console window open for logs on Windows.

<details>
<summary><b>Environment variables for UI work</b></summary>

| Variable | Effect |
|---|---|
| `TOKENWATCH_ISLAND_EXPANDED=1` | Keeps the overlay expanded |
| `TOKENWATCH_ISLAND_CYCLE=1` | Expands and collapses the overlay every 0.8 seconds |
| `TOKENWATCH_DEMO=1` | Shows made-up usage instead of yours, for screenshots. Saves no preferences, and can run next to your normal copy. |
| `TOKENWATCH_DEMO_SETTINGS=1` | Opens Settings when demo mode is active. |
| `TOKENWATCH_SHOW_COPIED=1` | Keeps the copy button in its "Copied" state |

</details>

## License

[MIT](LICENSE). tokenwatch is not affiliated with Anthropic or OpenAI.
