# tokenwatch

Live token usage, estimated cost and plan limits for **Claude Code** and **Codex**, in a small native desktop app.

Like [`ccusage`](https://github.com/ryoppippi/ccusage), but with a GUI. Written in Rust with [egui](https://github.com/emilk/egui).

![The tokenwatch window, showing token totals, plan limits and daily activity](docs/main.png)

<sub>Screenshots use made-up sample data.</sub>

## Features

- **Live usage:** tokens, cost, requests and burn rate, read from the logs both tools already write. Filter by tool and by today, 7 days, 30 days or all time.
- **Plan limits:** how much of your 5-hour and weekly limits you've used, and when they reset.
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
| macOS (Apple silicon) | `tokenwatch-macos-arm64` | **Untested** |
| Linux (x64) | `tokenwatch-linux-x64` | **Untested** |

> [!WARNING]
> The macOS and Linux versions have not been tested. They compile, but nobody has tried running them yet.

It's a single file with no installer, so put it wherever you like. On macOS and Linux, make it executable first with `chmod +x`.

The binaries aren't code-signed, so Windows or macOS may warn you the first time you open one. If you'd rather not run an unsigned binary, build it yourself.

### Build from source

You need a recent stable [Rust toolchain](https://rustup.rs). From a clone of this repository:

```sh
cargo build --release
```

The binary is `target/release/tokenwatch` (`tokenwatch.exe` on Windows). On Linux, install the packages listed in [ci.yml](.github/workflows/ci.yml) first.

## Getting started

Open tokenwatch. Usage from both tools, and your Codex limits, appear without any setup.

Claude limits need one extra step, because Claude Code doesn't write them to its logs. Click **Connect** in the Usage limits panel and choose one of these:

| | Claude Code login (recommended) | Status line |
|---|---|---|
| **How it works** | Asks Anthropic for your limits every 3 minutes, using the login saved by the `claude` CLI | Claude Code passes your limits to tokenwatch through its [status line](https://code.claude.com/docs/en/statusline) |
| **Shows** | 5-hour, weekly and model-specific weekly limits | 5-hour and weekly limits |
| **Updates** | Whenever tokenwatch is running | Only while you use Claude Code in a terminal |
| **Network requests** | Yes, to `api.anthropic.com` only | None |
| **Officially documented** | No, so it could stop working | Yes |

<details>
<summary><b>More about the Claude Code login option</b></summary>

- You need to have signed in with the `claude` CLI. tokenwatch reads the login from `~/.claude/.credentials.json`. If the CLI keeps your login somewhere else, such as the macOS Keychain, use the status line instead.
- The token is sent only to `api.anthropic.com`. tokenwatch never stores, logs or renews it. If it expires, run `claude` once to renew it.
- If Anthropic rate-limits the checks, tokenwatch backs off for 5, 10, 20, then 30 minutes, or longer if the server asks. It keeps showing the last values meanwhile, and restarting the app doesn't trigger an early request.

</details>

<details>
<summary><b>More about the status line option</b></summary>

- tokenwatch registers itself as the status line command in Claude Code's `settings.json`, after backing the file up to `settings.json.tokenwatch-backup`. **Disconnect** restores your original status line.
- If you already had a status line, tokenwatch runs it and passes its output through.
- If you move the tokenwatch file, reconnect so the status line points to the new location.

</details>

## Overlay

![The overlay collapsed into a small pill, and expanded with usage by tool](docs/overlay.png)

Turn it on with the **Overlay** button. The pill shows today's tokens, the cost and one limit. Hover it for a breakdown by tool, with reset times.

By default it shows whichever limit is closest to running out. To pick another, click a limit in the expanded overlay or the main window, or use **Overlay gauge** in Settings. Click the chosen limit again to go back to automatic.

The overlay keeps running while the main window is minimized or in the tray.

## Settings

Click the gear icon in the top-right corner.

| Setting | Default | What it does |
|---|---|---|
| **Start with Windows** (or **Open at login**) | Off | Starts tokenwatch when you sign in, hidden in the tray, or minimized if the tray is off. If you move the file, turn this off and on again. |
| **Keep running in the tray** | On | Closing or minimizing the window hides it in the tray. When this is off, closing the window quits the app. |
| **Overlay** | Off | Shows the overlay. |
| **Overlay gauge** | Closest to running out | Chooses the limit shown in the overlay. |

Only one copy runs at a time. On Windows, opening tokenwatch again brings the existing window forward.

## Privacy

- Usage is read from local log files and never uploaded. There is no telemetry or analytics.
- tokenwatch makes only two kinds of network request:
  - It downloads [LiteLLM's public price list](https://github.com/BerriAI/litellm/blob/main/model_prices_and_context_window.json) when it starts.
  - It asks `api.anthropic.com` for your Claude limits, **only if you choose the Claude Code login option**.
- Preferences and cached data stay in tokenwatch's data folder (`%LOCALAPPDATA%\tokenwatch` on Windows).

## How it counts

| Tool | Logs | Counting |
|---|---|---|
| Claude Code | `~/.claude/projects`, `~/.config/claude/projects` or `$CLAUDE_CONFIG_DIR` | Each response is counted once, by message and request ID |
| Codex | `~/.codex/sessions` and `archived_sessions`, or the same folders in `$CODEX_HOME` | `token_count` events, without the copies in forked or sub-agent sessions |

tokenwatch checks for new log lines every 2 seconds. Costs are estimates at API list prices, not what your subscription charges you. Models missing from the price list show `—`.

## Command line

| Flag | What it does |
|---|---|
| `--summary` | Prints today's usage, in the same format as **Copy summary** |
| `--dump` | Prints totals per model, for checking against `ccusage` |
| `--claude-usage` | Tests the Claude Code login option and prints the raw response and your limits |
| `--autostart on` / `--autostart off` | Turns starting at sign-in on or off |
| `--connect-claude` / `--disconnect-claude` | Sets up or removes the status line option |
| `--minimized` | Starts hidden in the tray, or minimized if the tray is off |

## Platform support

| | Windows | macOS | Linux |
|---|---|---|---|
| **Tested by hand** | Yes, on Windows 11 | Not yet | Not yet |
| **Tray icon** | Yes | Yes | No |
| **Start at sign-in** | Yes | Yes | Yes |
| **Overlay** | Yes | Rectangular background | Rectangular background |

If you try it on macOS or Linux, please open an issue to say how it went.

## Contributing

Bug reports and pull requests are welcome. Before opening a pull request, run:

```sh
cargo build
cargo clippy
```

`cargo run` starts a debug build, which keeps a console window open for logs on Windows.

<details>
<summary><b>Environment variables for UI work</b></summary>

| Variable | Effect |
|---|---|
| `TOKENWATCH_ISLAND_EXPANDED=1` | Keeps the overlay expanded |
| `TOKENWATCH_ISLAND_CYCLE=1` | Expands and collapses the overlay every 0.8 seconds |
| `TOKENWATCH_DEMO=1` | Shows made-up usage instead of yours, for screenshots. Saves no preferences, and can run next to your normal copy. |
| `TOKENWATCH_SHOW_COPIED=1` | Keeps the copy button in its "Copied" state |

</details>

## License

[MIT](LICENSE). tokenwatch is not affiliated with Anthropic or OpenAI.
