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

## Completed (v0.2.0-dev)

- **CodeMirror 6 SQL Workbench**: Syntax highlighting (light/dark), multi-table `FROM`/`JOIN` alias autocomplete, inline syntax error diagnostics, and multi-statement multi-result tabs.
- **Server-Side Cancel & Row Cap**: Real MySQL `KILL QUERY`, PostgreSQL `pg_cancel_backend`, and SQLite `InterruptHandle` cancellation on cancel/timeout, plus streaming query row-cap protection (default 5,000 rows).
- **Enterprise Connectivity**: One-click connection URI parser, custom CA root & client mTLS certificates (MySQL-compatible, PostgreSQL, ClickHouse, MongoDB), Redis `rediss://` TLS, and cross-platform local `ssh-agent` authentication (macOS/Linux `SSH_AUTH_SOCK` + Windows OpenSSH Named Pipe).
- **Server Activity Monitor**: Live `SHOW FULL PROCESSLIST` / `pg_stat_activity` inspection with auto-refresh, slow-query highlights, and audited cancel/kill actions.
- **Large-Table Keyset Streaming Sync**: Automatic keyset-cursor streaming sync (single & composite primary keys) for tables exceeding 100k rows with an 8 MiB byte-level memory budget, adaptive page sizing, and chunked commits.
- **Auto-Updater & Signing Pipeline**: Integrated `tauri-plugin-updater` + `tauri-plugin-process` with an in-app update checker (plus GitHub Releases fallback for unsigned builds) and opt-in CI signing/notarization & `latest.json` publishing.
- **Full EN/ZH UI & Diagnostic Localization**: Completed bilingual coverage across all frontend modals, URI errors, and all 10 backend connection diagnostic stages.

## Planned

- **Modularization & Live DB Integration Matrix**: Split large frontend/backend modules and add live integration test matrices against real MySQL / PostgreSQL / Redis instances.
- **Production Signing Certificates**: Provision Windows Authenticode and Apple Developer ID secrets to enable fully signed & notarized auto-updating releases.
