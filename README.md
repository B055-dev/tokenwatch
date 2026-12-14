# tokenwatch

A small native (Rust + egui) app that shows your **Claude Code** and **Codex** token usage, estimated cost and plan limits live, like [`ccusage`](https://github.com/ryoppippi/ccusage) but with a GUI. Everything is read from local log files. Nothing leaves your machine unless you opt in to the Claude limits request described below.

## Install

Download the latest binary from the Releases page, or build it yourself with a recent stable Rust toolchain:

```powershell
cargo build --release
```

The binary is `target/release/tokenwatch(.exe)`. It's a single file with no installer, so put it wherever you like. If you turn on **Start with Windows** and later move the file, toggle the setting off and on again so it points at the new location.

## Settings

Open them with the gear icon in the top-right corner. Everything is off by default except the tray.

| Setting | What it does |
|---|---|
| **Start with Windows** (Open at login on macOS) | Launches tokenwatch when you sign in, hidden in the tray (or minimized if the tray is off). On Windows this adds a `tokenwatch` entry under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, which also appears in Task Manager → Startup apps. Turning it off removes the entry. |
| **Keep running in the tray** | Shows a tray icon, and closing or minimizing the window hides it there instead of quitting. Click the icon to reopen, or right-click it for **Open**, **Overlay** and **Quit**. If this is off, closing the window quits the app. |
| **Overlay** | The always-on-top usage pill (see below). |

Only one copy runs at a time. Launching tokenwatch again just brings the existing window forward.

Preferences are saved in `prefs.json` in tokenwatch's data folder (`%LOCALAPPDATA%\tokenwatch` on Windows).

## Sharing and overlay

- **Copy summary** copies the current view (tool filter and date range) as Discord/Slack-ready text: a monospace table of tokens, cost and requests per tool, plus limits and top models. `tokenwatch.exe --summary` prints the same text for today.
- **Overlay** shows an always-on-top pill at the top-center of your screen with today's tokens, cost and a gauge for your most-used limit. Hover it to expand it into a per-tool breakdown with limit bars and reset times. **Open tokenwatch** brings the main window back, and **Hide** turns the overlay off. It never takes keyboard focus, keeps running while the main window is minimized, and remembers whether it was on.

## What it reads

| Tool | Location | Notes |
|---|---|---|
| Claude Code | `~/.claude/projects/**/*.jsonl`, `~/.config/claude/projects`, `$CLAUDE_CONFIG_DIR` | Each assistant response is counted once (deduped by message id + request id) |
| Codex | `~/.codex/sessions/**`, `archived_sessions` (or `$CODEX_HOME`) | `token_count` events; model taken from `turn_context`; copies in forked/sub-agent rollouts are deduped |

Files are tailed by byte offset every 2 seconds, so only new lines are parsed after the first scan.

## Usage limits

- **Codex:** your weekly (and 5-hour, if present) limit is read from the `rate_limits` Codex already writes to its session logs. No setup needed.
- **Claude Code, option 1: your Claude Code login (recommended).** Click **Connect → Use login**. Every 90 seconds tokenwatch reads the login the Claude Code CLI saved in `~/.claude/.credentials.json` and requests your limits from `api.anthropic.com/api/oauth/usage`, the same request Claude Code's `/usage` makes. This shows the 5-hour, weekly and any model-specific weekly limits, and it works whichever app you use Claude in.
  - The token is sent only to api.anthropic.com. tokenwatch never stores, logs or renews it. If it expires, the app asks you to run `claude` once so the CLI can renew it.
  - This endpoint is undocumented and could change. Failures show as a status message, and the last good values stay on screen.
  - Test from the command line with `tokenwatch.exe --claude-usage`.
- **Claude Code, option 2: the status line.** Claude Code reports your 5-hour and weekly limits only to its [status line command](https://code.claude.com/docs/en/statusline). This is the documented, supported source. There is no public usage API. Click **Connect** in the app, and tokenwatch registers itself as that command (`tokenwatch.exe --statusline`). When Claude Code runs it, tokenwatch saves the limits to `%LOCALAPPDATA%\tokenwatch\claude_limits.json` and prints a short status line.
  - If you already had a status line, tokenwatch runs it and passes its output through, so it looks unchanged.
  - `settings.json` is backed up to `settings.json.tokenwatch-backup`. **Disconnect** restores the original.
  - Status lines run in the terminal CLI (`claude`). The desktop app does not run them, so limits update from CLI sessions.
  - Limits are only available on Pro, Max and Ultra plans. They update while a Claude Code session is open, and the status line points at the exe's current location, so reconnect if you move it.
  - CLI equivalents: `--connect-claude`, `--disconnect-claude`.

Costs are estimates from LiteLLM's public price list (the same source ccusage uses), cached in `%LOCALAPPDATA%\tokenwatch\prices.json`. Models missing from the list show `—`.

## Privacy

- Usage data is read from the local log folders listed above and is never uploaded.
- The only network requests are downloading the public LiteLLM price list when the app starts (a cached copy is used offline) and, **only if you opt in**, the Claude limits request to `api.anthropic.com`.
- No telemetry and no analytics.

## Command-line flags

| Flag | Purpose |
|---|---|
| `--minimized` | Start hidden in the tray (used by Start with Windows) |
| `--summary` | Print today's copy-summary text |
| `--dump` | Print per-model totals, for checking against `ccusage` |
| `--claude-usage` | Test the Claude limits request and print the parsed limits |
| `--autostart on` / `--autostart off` | Turn start-at-login on or off, e.g. from an install script |
| `--connect-claude` / `--disconnect-claude` | Set up or remove the Claude Code status line integration |
| `--statusline` | Used by Claude Code itself, not meant to be run by hand |

## Platform support

tokenwatch is developed and tested on Windows 11.

- **macOS:** builds in CI and should work, including the tray and Open at login. The pill-shaped overlay clipping is Windows-only, so the overlay shows as a rectangle there.
- **Linux:** builds in CI, but there's no tray icon yet, to avoid a GTK dependency. Start on login uses an XDG autostart entry.

Bug reports from macOS and Linux users are very welcome.

## Development

```powershell
cargo run            # debug build with a console window for logs and CLI output
cargo clippy
```

These environment variables help when working on the overlay and UI:

- `TOKENWATCH_ISLAND_EXPANDED=1` keeps the overlay expanded.
- `TOKENWATCH_ISLAND_CYCLE=1` makes the overlay expand and collapse every 0.8 s, to check the animation.
- `TOKENWATCH_SHOW_COPIED=1` keeps the copy button in its "Copied" state.

## License

MIT, see [LICENSE](LICENSE). tokenwatch is not affiliated with Anthropic or OpenAI.
