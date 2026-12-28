# Core Features & Security Boundaries

**English** | [简体中文](features.md)

This document summarizes the implemented features, database dialect differences, and security boundaries of **LazyDBA (懒人DBA)**.

---

## 1. Multi-Database Connections, Security & Grouping

- **Supported Engines (11 total)**:
  - **MySQL-compatible**: MySQL (default 3306), MariaDB (default 3306), TiDB (default 4000), OceanBase (default 2881)
  - **Other Relational**: PostgreSQL (default 5432), SQLite (local file path or `:memory:`), SQL Server / MSSQL (default 1433)
  - **NoSQL / Analytical**: Redis (default 6379), MongoDB (default 27017), ClickHouse (default 8123 HTTP), DuckDB (via local `duckdb` CLI bridge)
- **Local-First Security & Credentials**:
  - Passwords and SSH passphrases are encrypted locally using `ring` (AES-256-GCM) with a 256-bit random master key (protected via **Windows DPAPI** on Windows and `0600` user-only permissions on macOS/Linux). Plaintext secrets are **never** returned to frontend WebView JS state and are resolved server-side in Rust by connection ID.
  - Granular 5-level SSL/TLS verification modes (`disable`, `prefer`, `require`, `verify-ca`, `verify-full`), custom CA root & client mTLS PEM certificates (MySQL-compatible, PostgreSQL, ClickHouse, MongoDB), Redis `rediss://` TLS, and one-click connection URI parsing.
- **Connection Grouping**: Create empty groups, batch-assign connections, rename groups (with duplicate validation), and delete groups (members return to ungrouped). Reserved names `__ungrouped__` / `未分组` cannot be used as custom group names.
- **JSON Export / Import**: Exports include `schema: 1` and mask database/SSH passwords as `********`; imports merge by `id` and ignore placeholder masks.
- **Navicat `.ncx` Import**: Parses Navicat XML exports and decrypts Navicat 12+ (AES-128-CBC) and Navicat 11 (Blowfish CBC) database & SSH passwords using pure Rust (`aes` / `blowfish` / `cbc` — zero system OpenSSL dependency).

---

## 2. SSH Tunneling & Staged Connection Diagnostics

- **Implementation**: Pure-Rust SSH port forwarding via `russh`. Binds a local `127.0.0.1:<ephemeral_port>` listener and forwards traffic through an SSH `direct-tcpip` channel to the private database host. Supports IP/DNS resolution, password, private-key, and cross-platform local `ssh-agent` auth (`SSH_AUTH_SOCK` on macOS/Linux; `\\.\pipe\openssh-ssh-agent` on Windows), plus **TOFU host key fingerprint verification** (`ssh_known_hosts.json`) to detect MITM attacks. (Not applicable to local SQLite / DuckDB.)
- **Staged Error Diagnostics (`error_diag.rs` + `conn.rs` + `db_connect.rs`)**: Both connection testing and workbench sessions classify failures into 10 actionable stages with bilingual EN/ZH root-cause summary, troubleshooting tips, and collapsible raw error details:

| `errorStage` | Meaning | Typical Causes |
| --- | --- | --- |
| `ssh_net` | SSH network unreachable | SSH host DNS failure, TCP timeout, connection refused, VPN disconnected |
| `ssh_protocol` | SSH handshake failed | Target port is not SSH, negotiation timeout, incompatible algorithms |
| `ssh_auth` | SSH authentication failed | Wrong SSH password, missing/invalid private key, wrong passphrase, unauthorized key |
| `ssh_tunnel` | SSH forwarding failed | Bastion cannot reach target DB, or server disabled `AllowTcpForwarding` |
| `db_net` | Database network unreachable | DNS failure, port refused, timeout, or firewall drop (direct or over tunnel) |
| `db_tls` | SSL / TLS handshake failed | Server does not support or requires SSL, certificate verification failed |
| `db_auth` | Invalid DB credentials | MySQL `1045`/`1698`/`1251`, PG `28P01`/missing role, Redis `WRONGPASS`/`NOAUTH` |
| `db_permission` | Access denied / allowlist | MySQL `1044`/`1130`, PG `42501`/`pg_hba.conf`, Redis `NOPERM`, SQLite file permissions |
| `db_not_found` | Database or file not found | MySQL `1049`, PG `3D000`, missing SQLite file |
| `database` | Other database error | Raw error code preserved for inspection |

---

## 3. Multi-Tab Workbench & Database Selection

- **Per-Tab Isolation**: Each open connection maintains an independent `TabState` (databases, tables, selected table, paginated rows, multiple SQL subtabs, and result sets).
- **Database Selection**:
  - Connecting to MySQL-compatible or PostgreSQL engines fetches accessible databases via `db_databases` (filtering MySQL system schemas unless no user schemas exist) and automatically selects the configured default database when present.
  - If only one database is accessible, it opens automatically; otherwise select a database in the sidebar before loading tables or running queries.
  - Switching databases clears the active table/results and isolates table structure drafts per `(connection, database, table)`.
  - SQLite, DuckDB, and Redis open directly.

---

## 4. CodeMirror 6 SQL Editor, Multi-Result Sets & Per-Database Audit Logs

- **CodeMirror 6 SQL Workbench**: Light/dark SQL syntax highlighting, multi-table `FROM`/`JOIN` alias column autocomplete, live inline syntax error underlines via `sqlparser`, and sequential multi-statement execution returning per-statement result tabs.
- **Server-Side Cancel & Row-Cap Protection**: Streaming result reads enforce a configurable row cap (default 5,000) with truncation banners to prevent OOM; canceling or timing out issues real server-side cancellation (`KILL QUERY` on MySQL, `pg_cancel_backend` on PostgreSQL, `InterruptHandle` on SQLite).
- **Live Server Activity Monitor (`ProcessListModal` + `activity.rs`)**: Real-time `SHOW FULL PROCESSLIST` / `pg_stat_activity` inspection with auto-refresh, slow-query highlighting, filtering, and read-only guarded + audit-logged cancel-query / terminate-session actions.
- **Per-Database Local Audit Logs**: Every query, write, DDL, import, export, and sync operation is persisted per `(connection, database)` in SQLite and `<app_data_dir>/audit/<conn_id>/<database>.jsonl` (Unix `0600`), with automatic redaction of credentials (`IDENTIFIED BY`, `PASSWORD`, `AUTH`, and `://user:pass@host` URLs), action filtering, JSONL/CSV export, and per-database cleanup.

---

## 5. Visual Table Structure Editor (`TableStructureEditor` + `structure.rs`)

- **Workflow**: Edit draft (add/drop/rename columns, change defaults, undo draft) → **Preview & Save** → inspect generated `ALTER TABLE` SQL and confirm risk → execute and refresh schema & data preview.
- **Backend Guardrail**: `db_apply_structure` rejects empty input and verifies that every statement begins with `ALTER TABLE `.
- **Dialect Differences**:

| Database | Supported Operations | Transaction Guarantee | Limitations |
| --- | --- | --- | --- |
| **PostgreSQL** | Add/drop/rename columns, change type, nullability, default | Atomic transaction (rollback on failure) | Incompatible type casts or constraints rejected by server |
| **MySQL-compatible** | Add/drop/rename columns, change default | Sequential DDL (implicit commits possible); forces refresh on error | Existing column types & nullability are read-only to preserve comments/collations/generated columns |
| **SQLite** | Add/drop/rename columns | Atomic transaction with `PRAGMA foreign_keys = ON` | Existing column types, nullability, and defaults are read-only; drop subject to constraint dependencies |
| **Redis / Views** | Read-only | — | Structure editing not supported |

- Common rules: Primary key columns cannot be dropped; default values must be valid SQL expressions (e.g. `0`, `'text'`, `CURRENT_TIMESTAMP`; blank removes the default).

---

## 6. Data Export (CSV / SQL)

- **CSV Export (`db_export_csv`)**: Exports single-table data to a local CSV file.
- **SQL Export (`db_export_sql`)**:
  - Supports single-table or full-database export (FK topological ordering, views, and deferred PG foreign keys; unsupported on Redis).
  - Options: `includeStructure` (DDL + indexes + views), `includeData` (streaming 2,000 rows/page `INSERT` export with no 100k truncation; PostgreSQL uses text protocol to support arrays, enums, and `bytea` losslessly), `includeDrop` (`DROP TABLE/VIEW IF EXISTS`).
  - DDL sources: `SHOW CREATE TABLE` (MySQL), `sqlite_master` (SQLite), and `pg_catalog` reconstruction (PostgreSQL, including PK/unique constraints, indexes, identity columns, and deferred foreign keys).

---

## 7. Cross-Database Sync: Safety Boundaries & Limits (`sync.rs`)

Designed as a **controlled maintenance-window schema & data migration/alignment tool** (across MySQL-compatible / PostgreSQL / SQLite; not Redis), rather than continuous online CDC or physical full-cluster backup/restore.

### 7.1 Implemented Safety Protections

| Safeguard | Implementation |
| --- | --- |
| **Config Validation** | Rejects invalid `syncMode`, empty table lists, same-host/same-DB self-sync, same-file SQLite self-sync, and multiple source tables mapped to one target table |
| **Tiered Row Engine & Streaming Sync** | Tables ≤100,000 rows use full in-memory diff and SQL preview; larger tables with single or composite PK automatically switch to **Keyset Streaming Sync** (8 MiB byte-level memory budget); keyless tables >100k rows are safely blocked without silent truncation |
| **Preview & SHA-256 Staleness Check** | Requires `sync_preview` first; `sync_run` reuses warm pools to recompute schema, full-data SHA-256 fingerprints, and SQL before writing, aborting if anything drifted |
| **Destructive Confirmation** | `truncateTarget`, `deleteExtra`, `dropExtraColumns`, and schema changes require explicit `confirmDestructive: true` |
| **Primary Key & Matching Safety** | Composite PKs use type-preserving array serialization; missing, NULL, or duplicate keys are rejected; implicit appends to non-empty keyless target tables are blocked |
| **Full-Replace Semantics** | `truncateTarget` always performs full insert after truncation (regardless of `insertNew=false`) and explicitly warns when source is empty |
| **Transactions & Engine Checks** | Per-table transactions on PostgreSQL & SQLite (with FK checks enabled); MySQL requires InnoDB for existing/new target tables and wraps DML per table |
| **Concurrency & Stop-on-Error** | Process-wide `SYNC_RUNNING` atomic lock blocks concurrent runs; stops on first table failure and reports succeeded/failed/unexecuted/skipped tables without auto-retry |
| **Lossless Type Handling** | Decoding failures never silently fall back to `NULL`; unsupported binary/bit types are rejected explicitly; preserves full column types within same engine and explicit `DECIMAL` precision cross-engine |

### 7.2 Known Design Boundaries

- **Not cross-table atomic**: Previously succeeded tables are not rolled back if a later table fails; MySQL DDL can trigger implicit commits.
- **Not a consistent point-in-time snapshot**: Concurrent writes between preview and execution are detected via fingerprint mismatch; run during maintenance windows.
- **Partial schema fidelity**: Does not fully migrate triggers, generated columns, or custom PostgreSQL schemas (PG target defaults to `public`).
- **Streaming Large-Table Boundary**: Tables exceeding 100,000 rows with a primary key run keyset-paginated streaming diff & chunked commits within an 8 MiB memory budget (preview retains the first 120 sample SQL statements; execution streams all rows with between-chunk cancellation). Keyless tables over 100k rows remain blocked for safety.
- **Full Task Lifecycle**: Supports graceful between-table cancellation (`sync_cancel`), persistent sync history (`sync_history`), one-click retry of failed/unexecuted tables (with fresh preview & fingerprint verification), config duplication, read-only target blocking, and **scheduled sync tasks (`scheduler.rs`)** (interval / daily / weekly / monthly / one-shot schedules polled every 10 s while the app runs).

---

## 8. Workbench & Productivity Highlights

- **Warm Connection Pools & Auto-Eviction**: `PoolManager` caches pools and SSH tunnels by `(id, kind, database)` + config fingerprint with 10-minute idle eviction and immediate cleanup on tab close, edit, delete, or disconnect.
- **Production Guardrails**: `dev` / `test` / `prod` environment badges and backend-enforced `readOnly` mode across SQL execution, structure edits, inline row CRUD, CSV/SQL imports, Redis mutations, and sync targets, plus per-statement high-risk SQL confirmation.
- **Data Grid, Inline CRUD & Imports**: Safe `WHERE` filtering, column sorting, filter wizard, configurable page size (50–1000), cell viewer / JSON formatter, transactional inline row editing, right-click copy as `INSERT SQL` / `JSON` / `CSV`, RFC-4180 CSV transactional import, and local `.sql` script execution.
- **Redis Inspector**: Non-blocking `SCAN` (never `KEYS`), `:` namespace tree view, structured String/Hash/List/Set/ZSet inspection & editing, TTL management, and key deletion.
- **Visual Design & Navigation**: Multi-query subtabs, saved queries, Create Table / Create Database wizards, 4-tab Table Structure view (Columns / Indexes / Foreign Keys / DDL), interactive ER diagram (drag, zoom, relationship highlight, SVG export), resizable sidebar & SQL editor dividers, cohesive light/dark themes, bilingual EN/ZH UI, and `Ctrl/Cmd + K` Command Palette.
