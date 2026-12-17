# Changelog

## 0.2.1

- Hid the “Reset unavailable” label when Claude has no reset time. Countdown timers still appear when a source provides a reset time.
- Updated the demo and README screenshots to show Claude Desktop snapshots.
- Updated walkdir to 3.1.1 and windows-registry and windows-sys to 0.101.0.

Quit tokenwatch from the tray before replacing the executable. Keep the same path if you use the Claude Code status line.

## 0.2.0

- Removed Claude OAuth and direct plan polling. Claude Desktop history is a separate experimental opt-in, off by default. The terminal status line works independently.
- Added project breakdowns, custom dates, previous-period comparisons and CSV and JSON exports.
- Added experimental Gemini CLI JSONL and OpenCode SQLite readers.
- Added monthly budgets, configurable desktop alerts, utilization forecasts and tray usage.
- Windows alerts now use the tokenwatch name and icon. Use **Send test notification** in Settings to check delivery.
- Added offline mode, opt-in release checks and local SQLite caching.
- Protected existing Claude status lines and marked incomplete prices.
- Added tests, release checksums, provenance and optional Windows signing.

### Upgrading from 0.1.0

Quit the old app from the tray before replacing the executable. If you used Claude login for limits, select the terminal status line or enable Claude Desktop explicitly. Existing terminal connections keep working when the executable path stays the same. Desktop snapshots can be stale and omit reset times. macOS and Linux builds have not been tested interactively.

## 0.1.0

- Initial desktop release with Claude Code and Codex usage, plan limits, overlay, tray and command-line summaries.
