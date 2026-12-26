# DB Connector Roadmap

This document tracks completed milestones and planned future improvements for DB Connector.

## Completed (v0.1.x)

- **Multi-database support**: MySQL, PostgreSQL, SQLite, Redis with connection pooling (`PoolManager`).
- **Security & credentials**: Local encrypted credential storage (`ring` AES-256-GCM + OS Keychain support), environment tags (`PROD` / `TEST` / `DEV`), read-only mode, high-risk SQL confirmation, SSH tunnel with TOFU host key fingerprint verification.
- **Workbench**: Multi-tab connections, auto-select configured database, resizable sidebar & SQL editor panels, light & unified dark mode, multi-query subtabs, SQL autocomplete/format/syntax check/EXPLAIN, saved queries, SQL history, command palette (`Ctrl/Cmd + K`).
- **Data & Schema**: Paginated data browser, filter wizard, inline row editing, cell viewer, visual table structure editor, table creation wizard, interactive ER diagram, SQL & CSV import/export, Navicat `.ncx` import (pure Rust crypto, zero OpenSSL dependency).
- **Cross-DB Sync**: Structure + data sync across MySQL/PostgreSQL/SQLite, fast parallel SQL preview with SHA-256 staleness detection, duplicate sync config, cancellation, history, failed-table retry, and scheduled sync tasks.

## Planned

- **TLS / SSL enhancements**: Granular SSL modes (`Prefer`, `Require`, `Verify-CA`, `Verify-Full`) and custom CA certificate paths in UI.
- **Large-table streaming sync**: Keyset-paginated streaming for tables exceeding 100k rows with byte-bounded memory budgets.
- **Auto-updater & signed releases**: `tauri-plugin-updater` integration with code-signed Windows/macOS installers.
- **Additional engines**: MariaDB-specific metadata, ClickHouse, DuckDB, and SQL Server drivers.
- **Full UI i18n**: Complete English & Simplified Chinese localization across all modals and diagnostics.
