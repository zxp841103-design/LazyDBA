# Development Guide, Engineering Conventions & Lessons Learned

**English** | [简体中文](development.md)

> This document consolidates local development setup, engineering conventions, and historical debugging lessons for **LazyDBA (懒人DBA)**.

---

## 1. Environment & Common Commands

### Prerequisites
- **Node.js** >= 22 (recommended for native `node --test`) or >= 20
- **Rust** >= 1.82 via [rustup](https://rustup.rs/)
- **Tauri 2 platform dependencies**:
  - **Windows**: Visual Studio Build Tools (MSVC) + WebView2 (pre-installed on Windows 10/11). No system OpenSSL is needed (100% pure-Rust crypto).
  - **macOS**: Xcode Command Line Tools (`xcode-select --install`)
  - **Linux (Ubuntu / Debian)**:
    ```bash
    sudo apt-get update
    sudo apt-get install -y libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf pkg-config
    ```

### Everyday Development & Verification Commands

```bash
# Install frontend dependencies
npm ci

# Run frontend tests and TypeScript/Vite build (from repo root)
npm test
npm run build

# Start Tauri desktop dev mode (restart after changing Rust commands)
npm run tauri dev

# Build release installer for current platform
npm run tauri build

# Rust backend type check (run inside src-tauri/)
cd src-tauri && CARGO_BUILD_JOBS=1 cargo check

# Run all Rust unit tests
cd src-tauri && cargo test --lib

# Run cross-DB sync regression tests only (uses temporary SQLite files, no external DB)
cd src-tauri && cargo test --lib sync::tests
```

---

## 2. Key Engineering Conventions

1. **Cargo Working Directory**: There is no root `Cargo.toml`; run all `cargo` commands inside `src-tauri/`. Use `CARGO_BUILD_JOBS=1` on memory-constrained machines.
2. **Adding a New Tauri Command (3 Places to Sync)**:
   - Define `#[tauri::command]` in `src-tauri/src/<module>.rs`;
   - Register it in `tauri::generate_handler![...]` inside `src-tauri/src/lib.rs`;
   - Add a typed wrapper in `src/services/backend.ts` (avoid scattering raw `@tauri-apps/api/core` calls across components).
   - Always restart `npm run tauri dev` after adding or modifying Rust commands.
3. **Unified Connection Entry Point**: Route all MySQL-compatible / PostgreSQL / Redis connections through `src-tauri/src/db_connect.rs` (`open_mysql_pool`, `open_postgres_pool`, `redis_url_for_cfg`, `PoolManager`) instead of duplicating SSH tunnel or URL assembly logic in feature modules. Extended engines live in `src-tauri/src/drivers_ext.rs`.
4. **Serde Naming Contract**: Annotate Rust IPC structs with `#[serde(rename_all = "camelCase")]` to match TypeScript interfaces.
5. **Credential & Security Red Lines**:
   - Never return plaintext passwords to WebView JS; keep `"********"` masking on connection IPC responses and resolve secrets server-side in Rust (`store.rs` + `security.rs`).
   - Sync configs (`sync_configs`) store only `sourceId` / `targetId`, never passwords.
   - Batch metadata mutations (e.g. `groups.rs`) must preserve encrypted password fields verbatim without leaking secrets or overwriting ciphertexts with `"********"`.
   - Always run audit log entries, error diagnostics, and crash logs through secret redaction.

---

## 3. Historical Debugging Notes & Lessons Learned

| Date | Symptom | Root Cause & Lesson | Resolution |
| --- | --- | --- | --- |
| 2026-08-21 | `sync.rs` compile error `E0599` (`col.ordinal()` / `col.name()` not found) | Imported `sqlx::Row` but missed `sqlx::Column` trait | Explicitly import `use sqlx::{Column, Row};` |
| 2026-08-24 | SSH connection failures were hard to diagnose | Previously surfaced a single undifferentiated error string | Added staged prefixes (`[ssh_net]`, `[ssh_protocol]`, `[ssh_auth]`, `[ssh_tunnel]`, `[db_*]`) and structured diagnostics in `error_diag.rs` |
| 2026-08-26 | PostgreSQL connected successfully but failed to list tables | `schema.rs` previously hard-coded the `public` schema | Dynamically query accessible schemas, preferring `public` and falling back to the first available schema |
| 2026-08-27 | **SSH tunnel deadlock (3 s timeout on every connect)** | Background task waited for first `listener.accept()` before sending `ready`, while caller waited for `open_tunnel` before connecting | Return `local_port` immediately after `TcpListener::bind` (the socket is already listening) |
| 2026-08-27 | Partial MySQL/PG failures when SSH tunneling was enabled | Some branches bypassed SSH tunneling or omitted password/`sslmode`/`connect_timeout` on PG tunneled URLs | Centralized all tunnel & URL assembly in `db_connect.rs` |

---

## 4. Technical Debt & Future Engineering Directions

1. **Frontend Modularization**: `src/App.tsx` (~5,200 lines) and `src/styles.css` (~4,800 lines) currently centralize most view and state logic; gradually split into dedicated feature modules (`ConnectionsView`, `WorkbenchView`, `SyncView`, `AuditLogView`).
2. **Backend Modularization & Stricter Linting**: Break down large backend modules (`sync.rs`, `schema.rs`) into focused submodules, prune remaining `#[allow(dead_code)]` items, and tighten CI lint gates (`clippy -D warnings`, ESLint/Prettier).
3. **Release Signing, Auto-Updater & Integration Testing** (see [features.en.md](features.en.md) and [ROADMAP.md](ROADMAP.md)):
   - Large-table Keyset streaming sync, multi-engine custom CA/mTLS, Windows `ssh-agent`, `tauri-plugin-updater`, and bilingual diagnostics are implemented;
   - Configure the following optional GitHub repository Secrets to activate signed auto-updates and native installer signing (unsigned community builds continue working when unset):
     - Tauri Updater Signing: `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, `TAURI_SIGNING_PUBLIC_KEY` (auto-generates `.sig` bundles & `latest.json`)
     - Windows Authenticode Signing: `WINDOWS_CERTIFICATE`, `WINDOWS_CERTIFICATE_PASSWORD`
     - macOS Developer ID Signing & Notarization: `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID`
   - Next: add live integration test matrices against real MySQL / PostgreSQL / Redis instances and split large modules.
