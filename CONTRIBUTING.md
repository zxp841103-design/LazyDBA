# Contributing to LazyDBA (懒人DBA) / 参与贡献

[English](#english) | [简体中文](#简体中文)

---

## English

Thank you for your interest in contributing to **LazyDBA**! Bug reports, feature requests, documentation improvements, and pull requests are all welcome.

### Local Development Environment

#### Prerequisites
- **Node.js** >= 22 (recommended for native `node --test`) or >= 20
- **Rust** >= 1.75 (installed via [rustup](https://rustup.rs/))
- **Platform dependencies**:
  - **Windows**: Visual Studio Build Tools (MSVC) + WebView2 (pre-installed on Windows 10/11). No system OpenSSL is required (all crypto is pure Rust).
  - **macOS**: Xcode Command Line Tools (`xcode-select --install`)
  - **Linux (Ubuntu / Debian)**:
    ```bash
    sudo apt-get update
    sudo apt-get install -y libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf pkg-config
    ```

#### Start Development Mode

```bash
# Install frontend dependencies
npm ci

# Launch desktop dev mode (Vite HMR + Rust backend)
npm run tauri dev
```

#### Run Checks & Tests

```bash
# Frontend tests & type-checked production build
npm test
npm run build

# Rust unit tests (macOS / Linux)
cd src-tauri && cargo test --lib
```

> **Windows Note**: Because desktop dialog components depend on the Windows Common Controls v6 manifest, if `cargo test --lib` hits `STATUS_ENTRYPOINT_NOT_FOUND` locally, run library unit tests with:
> ```powershell
> cd src-tauri
> cargo rustc --lib --profile test -- -C "link-arg=/MANIFEST:EMBED" -C "link-arg=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
> ```

#### Build Release Installer

```bash
npm run tauri build
```

### Pull Request Guidelines

1. Keep each PR focused on a single bug fix, feature, or documentation improvement for easier review.
2. Any change touching database write operations, SQL generation/quoting, import/export, credential encryption, or cross-DB sync **must include unit tests**.
3. Ensure `npm test`, `npm run build`, and `cargo test --lib` all pass before opening a PR.
4. Never commit real database hosts, passwords, SSH private keys, `.ncx` exports, or `.db` test files.

---

## 简体中文

欢迎为 **LazyDBA（懒人DBA）** 提交 Issue、建议新功能、完善文档或发起 Pull Request！

### 本地开发环境

#### 前置依赖
- **Node.js** >= 22（推荐，支持原生 `node --test`）或 >= 20
- **Rust** >= 1.75（通过 [rustup](https://rustup.rs/) 安装）
- **平台系统依赖**：
  - **Windows**：Visual Studio Build Tools（MSVC）+ WebView2（Windows 10/11 通常已自带）；纯 Rust 密码学，无需单独安装 OpenSSL
  - **macOS**：Xcode Command Line Tools（`xcode-select --install`）
  - **Linux (Ubuntu / Debian)**：
    ```bash
    sudo apt-get update
    sudo apt-get install -y libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf pkg-config
    ```

#### 启动开发模式

```bash
# 安装前端依赖
npm ci

# 启动桌面端热更新开发模式（Vite HMR + Rust 后端）
npm run tauri dev
```

#### 运行检查与测试

```bash
# 前端单元测试、类型检查与构建
npm test
npm run build

# Rust 单元测试（macOS / Linux）
cd src-tauri && cargo test --lib
```

> **Windows 提示**：因桌面弹窗组件依赖 Windows Common Controls v6 Manifest，若本机执行 `cargo test --lib` 遇到 `STATUS_ENTRYPOINT_NOT_FOUND`，可使用以下方式运行库单元测试：
> ```powershell
> cd src-tauri
> cargo rustc --lib --profile test -- -C "link-arg=/MANIFEST:EMBED" -C "link-arg=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
> ```

#### 打包发布版本

```bash
npm run tauri build
```

### 提交 Pull Request 规范

1. 尽量保持单个 PR 聚焦一个问题、功能或文档改进，便于评审。
2. 涉及数据库写操作、SQL 生成/转义、导入/导出、凭据加密或跨库同步逻辑的改动，**必须补充对应的单元测试**。
3. 提交前请确保 `npm test`、`npm run build` 与 `cargo test --lib` 全部通过。
4. 切勿在代码中提交任何真实数据库地址、密码、私钥、`.ncx` 或 `.db` 测试文件。
