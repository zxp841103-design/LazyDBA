# LazyDBA (懒人DBA) Roadmap

**English** | [简体中文](ROADMAP.zh-CN.md)

This document tracks completed milestones and planned future improvements for LazyDBA (懒人DBA).

## Completed (v0.1.x)

- **Multi-database support (11 engines)**: MySQL, MariaDB, TiDB, OceanBase, PostgreSQL, SQLite, Redis, SQL Server (MSSQL), MongoDB, ClickHouse, and DuckDB (CLI bridge).
- **Security & credentials**: Local encrypted credential storage (`ring` AES-256-GCM + Windows DPAPI / Unix `0600` random master key), masked frontend credentials (secrets resolved server-side in Rust), granular SSL/TLS modes (`disable` / `prefer` / `require` / `verify-ca` / `verify-full`), per-database local JSONL audit logs with automatic secret redaction, environment tags (`PROD` / `TEST` / `DEV`), read-only mode, high-risk SQL confirmation, and SSH tunnel with TOFU host key fingerprint verification.
- **Workbench**: Multi-tab connections, auto-select configured database, resizable sidebar & SQL editor panels, light & unified dark mode, bilingual EN/ZH switcher, multi-query subtabs, SQL autocomplete/format/syntax check/EXPLAIN, saved queries, command palette (`Ctrl/Cmd + K`).
- **Data & Schema**: Paginated data browser, filter wizard, inline row editing, cell viewer, visual table structure editor, table creation wizard, interactive ER diagram, full-DB streaming SQL & CSV import/export, Navicat `.ncx` import (pure Rust crypto, zero OpenSSL dependency).
- **Cross-DB Sync**: Structure + data sync across MySQL-compatible / PostgreSQL / SQLite, FK topological ordering, fast parallel SQL preview with SHA-256 staleness detection, duplicate sync config, cancellation, history, failed-table retry, and scheduled sync tasks.
- **CLI Installation & Bilingual Docs**: One-line macOS & Ubuntu CLI installer (`scripts/install.sh`), macOS Homebrew Cask (`Casks/lazydba.rb`), and complete English + Simplified Chinese documentation.

## Planned

- **Custom CA & client certificates**: Custom CA / client mTLS certificate paths in connection settings.
- **Large-table streaming sync**: Keyset-paginated streaming for tables exceeding 100k rows with byte-bounded memory budgets.
- **Auto-updater & signed releases**: `tauri-plugin-updater` integration with code-signed Windows/macOS installers.
- **Full UI i18n**: Complete English & Simplified Chinese localization across all modals and diagnostics.
