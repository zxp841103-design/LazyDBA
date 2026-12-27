# LazyDBA (懒人DBA)

**English** | [简体中文](README.zh-CN.md)

A lightweight, fast, cross-platform open-source desktop database client built with **Tauri 2 + Rust + React + TypeScript**. Supports **MySQL, MariaDB, TiDB, OceanBase, PostgreSQL, SQLite, Redis, SQL Server (MSSQL), MongoDB, ClickHouse, and DuckDB** with built-in SSH tunneling, visual schema editing, per-database audit logging, SQL workbench, and safe cross-database synchronization.

[![CI](https://github.com/zxp841103-design/LazyDBA/actions/workflows/ci.yml/badge.svg)](https://github.com/zxp841103-design/LazyDBA/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/zxp841103-design/LazyDBA?display_name=tag)](https://github.com/zxp841103-design/LazyDBA/releases)
![License: MIT](https://img.shields.io/badge/License-MIT-0f6e56.svg)
![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-blue.svg)
![Tauri](https://img.shields.io/badge/Tauri-2.x-24C8DB.svg)
![Rust](https://img.shields.io/badge/Rust-1.82%2B-orange.svg)

---

## Features

### Multi-Database & Connection Management
- **Engines (11 total)**: MySQL, MariaDB, TiDB, OceanBase, PostgreSQL, SQLite, Redis, SQL Server (MSSQL), MongoDB, ClickHouse, and DuckDB (via local `duckdb` CLI).
- **Built-in SSH Tunnel**: Pure Rust SSH port forwarding (`russh`) with password and private-key auth, plus **TOFU host key fingerprint verification** (`ssh_known_hosts.json`) to guard against MITM attacks.
- **Local-First Security**:
  - Credentials are encrypted locally with AES-256-GCM (`ring`) using a 256-bit random master key (protected via **Windows DPAPI** on Windows and `0600` user-only permissions on macOS/Linux) and **never returned in plaintext to WebView JS state** (secrets are resolved server-side in Rust).
  - Granular SSL/TLS modes (`disable`, `prefer`, `require`, `verify-ca`, `verify-full`).
  - Automatic credential redaction across audit logs, connection diagnostics, and crash logs (`IDENTIFIED BY`, `PASSWORD`, `AUTH`, and `://user:pass@host` URLs).
  - Connection grouping, duplication, environment badges (`PROD` / `TEST` / `DEV`), and read-only mode.
  - Staged connection diagnostics (network, SSH, auth, TLS, permissions, missing database) with actionable tips.
  - JSON connection export/import (passwords masked by default) and **Navicat `.ncx` import** (including SSH password/key/passphrase) using pure Rust crypto (zero system OpenSSL dependency).

### Visual Workbench
- **Multi-Tab & Resizable Layout**: Auto-selects the configured default database on connect; draggable sidebar and SQL editor dividers with persistent sizing; cohesive light & dark modes; English / Chinese switcher.
- **SQL Editor**: Multi-query subtabs, table/column autocomplete, SQL formatter, local syntax check, `EXPLAIN` plan, execute selection, cancel running queries, and saved query templates.
- **Data & Schema**: Paginated grid, filter wizard, sorting, inline row edits in transactions, cell viewer, visual table structure editor, table creation wizard, interactive ER diagram, SQL/CSV import & export, and Redis key tree inspector.
- **Command Palette & Per-Database Audit Logs**: `Ctrl / Cmd + K` quick jump plus per-database local audit logs (`<app_data_dir>/audit/<conn>/<db>.jsonl`) with action classification (`query`, `write`, `ddl`, `sync`, `import`, `export`), automatic secret redaction, JSONL/CSV export, and per-database cleanup.

### Cross-Database Structure & Data Sync
- Supports **Structure only**, **Data only**, and **Structure + Data** sync across MySQL / PostgreSQL / SQLite, with reusable & duplicable sync configs and scheduled tasks.
- **Fast Parallel SQL Preview**: Reuses warm connection pools, batch-loads metadata, fetches source/target rows concurrently across multiple tables, and streams live progress.
- **Safety Boundaries**:
  - Blocks self-sync, read-only targets, duplicate/null primary keys, and implicit appends to non-empty keyless tables.
  - Enforces a 100,000-row safety cap per table without silent truncation.
  - Re-validates full schema + data SHA-256 fingerprints before writing; requires explicit confirmation for destructive actions; runs per-table transactions (PostgreSQL / SQLite; enforces InnoDB for MySQL).

---

## Tech Stack

| Layer | Technology | Purpose |
| --- | --- | --- |
| Desktop Shell | **Tauri 2** | Native window, dialogs, IPC (~6–9 MB installer) |
| Backend | **Rust** + **Tokio** | High-performance async runtime, no JVM / Electron overhead |
| Drivers | **sqlx**, **rusqlite**, **redis**, **tiberius**, **mongodb**, **reqwest** | Pure-Rust drivers for 11 databases (DuckDB via local CLI) |
| Crypto & SSH | **russh**, **ring**, **aes**, **blowfish**, **cbc** | 100% pure Rust crypto — **no OpenSSL required** |
| SQL Parser | **sqlparser** | Local syntax check and high-risk SQL detection |
| Frontend | **React 18 + TypeScript + Vite** | Lightweight custom UI components (`lucide-react`) |

---

## Installation

### CLI Installation (macOS & Ubuntu)

#### One-Line Installer (macOS & Ubuntu / Debian)

```bash
curl -fsSL https://raw.githubusercontent.com/zxp841103-design/LazyDBA/main/scripts/install.sh | bash
```

- Automatically detects OS (`macOS` / `Linux`) and CPU architecture (`arm64` / `x64`), verifies SHA-256 checksums when published, installs the native package (`.dmg` on macOS with quarantine cleanup, `.deb` via `apt-get` on Ubuntu/Debian, or `.AppImage` fallback), and prints the launch command.
- Supported flags (pass via `| bash -s -- <flags>`):
  - `--version vX.Y.Z` — install a specific GitHub Release tag
  - `--appimage` — force `.AppImage` install to `~/.local/bin/lazydba` on Linux
  - `--dry-run` — preview planned actions without modifying your system
  - `--uninstall` — remove LazyDBA

#### macOS (Homebrew Cask)

```bash
brew tap zxp841103-design/lazydba https://github.com/zxp841103-design/LazyDBA
brew install --cask lazydba
```

#### Ubuntu / Debian (`.deb` via `apt`)

Download the `.deb` asset from [GitHub Releases](https://github.com/zxp841103-design/LazyDBA/releases) and install it with `apt-get` so WebKitGTK runtime dependencies are resolved automatically:

```bash
sudo apt-get update
sudo apt-get install -y ./LazyDBA_<version>_amd64.deb
```

---

## Quick Start

### Prerequisites
- **Node.js** >= 22 (for native `node --test` support) or >= 20
- **Rust** >= 1.82 ([rustup](https://rustup.rs/))
- **Platform dependencies**:
  - **Windows**: Visual Studio Build Tools (MSVC) + WebView2 (pre-installed on Win 10/11). No OpenSSL needed.
  - **macOS**: Xcode Command Line Tools
  - **Linux (Ubuntu/Debian)**:
    ```bash
    sudo apt-get update
    sudo apt-get install -y libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf pkg-config
    ```

### Development & Build

```bash
# Install dependencies
npm ci

# Start desktop dev mode (HMR + Rust backend)
npm run tauri dev

# Run frontend tests & build
npm test
npm run build

# Run Rust unit tests
cd src-tauri && cargo test --lib

# Build release installer
npm run tauri build
```

### Unsigned Community Builds (First Launch)
If you install an unsigned binary from GitHub Releases:
- **Windows (SmartScreen)**: Click **More info → Run anyway**.
- **macOS (Gatekeeper)**: Run `xattr -cr "/Applications/LazyDBA.app"` or allow it in **System Settings → Privacy & Security**.

---

## Documentation & Community

- [Features & Security Boundaries](docs/features.en.md)
- [Architecture Overview](docs/architecture.en.md)
- [Development Guide](docs/development.en.md)
- [Roadmap](docs/ROADMAP.md)
- [Contributing Guide](CONTRIBUTING.md)
- [Code of Conduct](CODE_OF_CONDUCT.md)
- [Security Policy](SECURITY.md)
- [Changelog](CHANGELOG.md)

## License

Licensed under the [MIT License](LICENSE).
