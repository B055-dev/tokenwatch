# Security reporting

Please use [GitHub private vulnerability reporting](https://github.com/B055-dev/tokenwatch/security/advisories/new) if available. If the form is disabled, ask the maintainer to enable it in a public issue without sharing vulnerability details.

Include the affected version, operating system, impact and steps using synthetic data. Never attach real session logs, credential files, backups, OAuth tokens, caches or unredacted exports. If you accidentally published a credential, revoke it through the provider.

## Local data

Treat the usage database, exports and Claude settings backups as private. They can contain project names, local paths and configuration details. Claude limits are supplied locally through the optional Claude Code status line or separately enabled Claude Desktop usage history. Desktop history is off by default. See the README for network behavior and offline mode.
