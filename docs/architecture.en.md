# System Architecture & IPC Contract

**English** | [简体中文](architecture.md)

## 1. High-Level Architecture

```text
┌──────────────────────────────────────────────────────────────────────┐
│                   Frontend (React 18 + TS + Vite)                     │
│  src/App.tsx (4 views + Multi-Tab + Resizable Dividers + EN/ZH/Theme) │
│  ├── Connection Manager / Groups / JSON & Navicat Import/Export       │
│  ├── Workbench (DB Select / Schema Tree / Structure / Data / SQL)     │
│  ├── Data Sync (Source/Target Split / Parallel Preview / Scheduler)   │
│  └── Per-DB Audit & SQL Logs (sqllog + audit/<conn>/<db>.jsonl)       │
│  src/services/backend.ts  ← Single Typed Tauri IPC Layer              │
└───────────────────────────────┬──────────────────────────────────────┘
                                │ Tauri 2 IPC (invoke + events)
┌───────────────────────────────▼──────────────────────────────────────┐
│                       Backend (Rust / Tauri 2)                        │
│  Managed State: StoreState (SQLite+AES-256-GCM+DPAPI/0600) /          │
│                 PoolManager / SshTunnelManager (TOFU) / QueryManager  │
│  Connectivity:  db_connect.rs + ssh.rs (russh) + drivers_ext.rs       │
│  Core Modules:  security.rs / conn / groups / schema / structure /    │
│                 sqlcheck / export / import / navicat / sync /         │
│                 scheduler                                             │
└───────────────────────────────┬──────────────────────────────────────┘
                                │ TCP / HTTP / Local File / CLI
     ┌──────────────┬───────────┴────────┬───────────┬─────────────┐
     ▼              ▼                    ▼           ▼             ▼
MySQL / MariaDB  PostgreSQL           SQLite /    Redis /      MSSQL /
TiDB / OceanBase  (sqlx)             DuckDB CLI  MongoDB    ClickHouse
  (sqlx)                            (rusqlite)  (redis/mongo) (tiberius/reqwest)
```

## 2. Tech Stack

| Layer | Dependencies | Purpose |
| --- | --- | --- |
| Desktop Shell | `tauri 2`, `tauri-plugin-opener`, `tauri-plugin-dialog`, `tauri-plugin-fs` | Native window, file dialogs, filesystem access, IPC |
| Async Runtime | `tokio 1 (full)` | Async database drivers, SSH tunnels, background scheduler |
| Core SQL Drivers | `sqlx 0.8` (`mysql`, `postgres`, `sqlite`, `tls-rustls`, `chrono`, `uuid`, `rust_decimal`, `json`) | MySQL, MariaDB, TiDB, OceanBase, PostgreSQL pooling, queries & sync |
| Extended Drivers | `tiberius` (MSSQL), `mongodb`, `reqwest` (ClickHouse HTTP), local `duckdb` CLI | Extends engine coverage to 11 databases (pure Rust, no C++ bloat) |
| Local SQLite | `rusqlite 0.32 (bundled)` | Local metadata (`connections.db`), audit index, SQLite operations & sync |
| Redis Driver | `redis 0.27 (tokio-comp)` | Connectivity test, non-blocking `SCAN`, structured inspection & commands |
| SSH Tunneling | `russh`, `russh-keys`, `async-trait` | Pure-Rust SSH client, local TCP forwarding & TOFU host key verification |
| Crypto & Parsing | `ring` (AES-256-GCM), `aes`, `blowfish`, `cbc`, `quick-xml`, `hex` | 100% pure-Rust credential encryption (DPAPI/`0600` master key) & Navicat `.ncx` decryption — **no OpenSSL required** |
| SQL Parser | `sqlparser` | Offline SQL syntax validation and high-risk SQL detection |
| Frontend | `react 18.3`, `typescript 5.5`, `vite 5.4`, `lucide-react`, `@tauri-apps/api 2` | Lightweight native-feeling desktop UI, dark/light themes & EN/ZH i18n |

## 3. Directory & Module Map

### 3.1 Frontend (`src/`)

| File | Responsibility |
| --- | --- |
| `src/main.tsx` | React mount entry |
| `src/App.tsx` | Main application shell: 4 views (`connections` / `query` / `sync` / `sqllog`), per-connection `TabState` isolation, resizable layout dividers, modals, and workflow orchestration |
| `src/styles.css` | Global styles, layout, tab bar, data grids, sync split panes, and unified light/dark theme tokens |
| `src/services/backend.ts` | Single typed Tauri `invoke` & event subscription wrapper (graceful fallback outside Tauri) |
| `src/types/connection.ts` | `DbKind` (11 engines), `SshConfig`, `ConnectionConfig`, `ConnectionExportFile`, default ports & usernames |
| `src/types/sync.ts` | `SyncMode`, `SyncConfig`, `SyncPreview`, `SyncTableResult`, `SyncReport` |
| `src/components/SqlEditor.tsx` | SQL editor: 400 ms debounced syntax check, dialect/table/column autocomplete, execute selection, `Ctrl/Cmd + Enter` |
| `src/components/TableStructureEditor.tsx` | Visual table structure editor with 4 tabs (Columns / Indexes / Foreign Keys / DDL) |
| `src/components/TableDataEditor.tsx` | Paginated table browser & inline row editor: `WHERE` filter, visual filter wizard, page-size selector, cell viewer/JSON editor, copy as INSERT/JSON/CSV, CSV import/export |
| `src/components/QueryResultGrid.tsx` | Query results grid: in-result search, cell detail/JSON inspection, export/copy as CSV / JSON / INSERT SQL |
| `src/components/CreateTableModal.tsx` | Visual Create Table wizard for MySQL-compatible / PostgreSQL / SQLite with live `CREATE TABLE` preview |
| `src/components/ErDiagramModal.tsx` | Interactive ER diagram: batch loads tables & foreign keys, drag/zoom, highlight relations, SVG export |
| `src/components/CellViewerModal.tsx` | Cell inspection, JSON pretty-printing, and long-text editing modal |
| `src/components/SyncSchedulePanel.tsx` | Scheduled sync tasks panel & editor (interval / daily / weekly / monthly / one-shot, toggle, run now) |
| `src/components/RedisKeyInspector.tsx` | Structured Redis key inspector & editor (String/Hash/List/Set/ZSet, TTL, delete, read-only guard) |
| `src/components/RedisKeyTree.tsx` | Hierarchical `:` namespace key tree for Redis |
| `src/components/CommandPalette.tsx` | Global Command Palette (`Ctrl/Cmd + K`) for connections, objects, views, and themes |
| `src/components/SqlLogView.tsx` | Per-database audit & SQL history view: filter by connection/DB/action, export JSONL/CSV, per-DB clear, load into editor |
| `src/utils/sqlFormat.ts` | Lightweight SQL formatter, `EXPLAIN` builder, JSON formatter, and CSV/JSON/INSERT serializers |

### 3.2 Backend (`src-tauri/src/`)

| File | Responsibility |
| --- | --- |
| `main.rs` | Binary entry point calling `lazydba_lib::run()` |
| `lib.rs` | Plugin setup, managed state initialization (`StoreState`, `SshTunnelManager`, `PoolManager`, `QueryManager`), legacy data-dir migration, crash-log redaction, and registration of all 58 Tauri commands |
| `model.rs` | Core serde models (`DbKind`, `SshConfig`, `ConnectionConfig`, `SyncConfig`, `SqlHistoryEntry`, etc.) |
| `store.rs` | Local SQLite persistence (`connections.db`), `ring` AES-256-GCM encryption with DPAPI/`0600` random master key (legacy v2/v1 migration), connection/sync/audit CRUD |
| `security.rs` | Credential redaction for audit logs/diagnostics/crashes, read-only guards, path safety, TLS/secret helpers |
| `groups.rs` | Connection group CRUD (`connection_groups` table) updating encrypted records safely in transactions |
| `db_connect.rs` | Unified connection layer + `PoolManager` (warm pool & SSH tunnel cache with idle eviction) + `QueryManager` (query cancellation) |
| `drivers_ext.rs` | Extended database drivers: SQL Server (`tiberius`), MongoDB (`mongodb`), ClickHouse (`reqwest`), and DuckDB (local CLI bridge) |
| `error_diag.rs` | Unified 10-stage error classification for SSH and database connectivity failures |
| `ssh.rs` | Pure-Rust `russh` SSH tunneling (password/private key auth, ephemeral local forwarding, TOFU `ssh_known_hosts.json`) |
| `conn.rs` | `conn_test` and `conn_ssh_test` connectivity verification with staged diagnostics |
| `schema.rs` | Database listing, tables/views/Redis keys, table info/DDL, paginated row queries, general SQL/Redis execution, CSV export |
| `structure.rs` | Controlled `ALTER TABLE` execution (atomic transactions for PG/SQLite; sequential for MySQL) |
| `sqlcheck.rs` | Offline SQL syntax validation via `sqlparser` |
| `export.rs` | Single-table and full-DB `.sql` export (DDL + batched `INSERT`) |
| `import.rs` | RFC-4180 CSV transactional batch import (`db_import_csv`) and quote/comment/`$$`-aware `.sql` script import (`db_import_sql_file`) |
| `navicat.rs` | Pure-Rust Navicat `.ncx` XML parser and password decryptor (Navicat 11 Blowfish CBC & 12+ AES-128-CBC) |
| `sync.rs` + `sync/` | Cross-DB schema & data sync engine (parallel preview, FK ordering, SHA-256 staleness verification, read-only target blocking, cancellation, history, unit tests) |
| `scheduler.rs` | Background 10 s polling scheduler for recurring/one-shot sync tasks with frontend event updates |

## 4. Tauri IPC Contract Overview

### 4.1 Command Groups (58 commands registered in `src-tauri/src/lib.rs`)

| Category | Commands | Summary |
| --- | --- | --- |
| Self-check | `greet` | Backend IPC health check |
| Connections | `conn_list`, `conn_get`, `conn_upsert`, `conn_duplicate`, `conn_delete`, `conn_disconnect`, `conn_export_json`, `conn_import_json`, `navicat_import` | Connection CRUD (masked passwords to frontend; secrets resolved in Rust), pool disconnect, JSON & Navicat `.ncx` import/export |
| Groups | `group_list`, `group_save`, `group_rename`, `group_delete` | Connection group management |
| Diagnostics | `conn_test`, `conn_ssh_test` | Staged DB & SSH connectivity testing |
| Schema & Data | `db_databases`, `db_schema_tables`, `db_schema_er`, `db_table_info`, `db_table_ddl`, `db_table_rows`, `db_apply_row_changes` | Schema exploration, ER graph batch load, DDL, paginated browsing & transactional inline row edits |
| Redis | `redis_key_detail`, `redis_key_update`, `redis_key_delete` | Structured Redis key inspection, mutation, TTL updates & deletion |
| Execution & DDL | `db_execute`, `db_cancel_query`, `db_apply_structure`, `db_exec_ddl`, `db_table_maintenance`, `db_create_database`, `sql_check` | SQL/Redis execution, query cancellation, `ALTER TABLE`, controlled DDL, table maintenance, DB creation & offline syntax check |
| Saved Queries & Audit | `saved_query_list`, `saved_query_upsert`, `saved_query_delete`, `sql_history_list`, `sql_history_add`, `sql_history_clear`, `audit_log_buckets`, `audit_log_export` | Saved templates and per-DB local JSONL audit logs (filter, export & per-DB clear) |
| Import / Export | `db_export_csv`, `db_export_sql`, `db_import_csv`, `db_import_sql_file` | CSV and SQL import/export |
| Cross-DB Sync | `sync_list`, `sync_upsert`, `sync_delete`, `sync_preview`, `sync_run`, `sync_cancel`, `sync_history_list`, `sync_history_clear` | Sync config CRUD, parallel preview with SHA-256 fingerprint, execution, cancellation & history |
| Scheduled Sync | `sync_schedule_list`, `sync_schedule_upsert`, `sync_schedule_toggle`, `sync_schedule_delete`, `sync_schedule_run_now` | Recurring & one-shot sync task management |

### 4.2 Events

- **`sync-preview-progress`**: Emitted by `sync_preview` with `{ done, total, table }` as tables finish previewing.
- **`sync-progress`**: Emitted by `sync_run` (`SyncProgressEvent` with `phase`: `"preflight" | "start" | "table" | "sql" | "table-done" | "done"`, table/SQL indices, truncated SQL, status, and messages).
- **`sync-schedule-updated`**: Emitted by `scheduler.rs` when scheduled sync tasks execute or update state.

## 5. Local Storage, Encryption & Per-DB Audit Logs

- **Storage Location**: Tauri `app_data_dir()/connections.db` (auto-created by `StoreState::open`, with seamless migration from legacy data directories).
- **Credential Encryption & Frontend Masking** (`store.rs` + `security.rs`):
  - Uses `ring` **AES-256-GCM** with a fresh 12-byte random nonce per secret.
  - Protected by a 256-bit random master key stored via native **Windows DPAPI** (current-user bound) on Windows or `0600` user-only permissions on macOS/Linux, with backward-compatible migration for v2/v1 ciphertexts.
  - Frontend IPC responses return `"********"` placeholders only; Rust resolves actual credentials internally by connection ID and preserves existing ciphertexts when `"********"` is submitted on update.
- **Per-Database Audit Logs**: Persisted to SQLite and `<app_data_dir>/audit/<conn_id>/<database>.jsonl` (Unix `0600`), with automatic secret redaction before disk write.
- **Tauri Capabilities** (`src-tauri/capabilities/default.json`): Grants `main` window only `core:default`, `opener:default`, `dialog:default`, and `fs:default`.
