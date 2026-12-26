# Contributing to LazyDBA (懒人DBA) / 参与贡献

欢迎提交 Issue、建议新功能或发起 Pull Request！

## 本地开发环境

### 前置依赖

- **Node.js** >= 20
- **Rust** >= 1.75（通过 [rustup](https://rustup.rs/) 安装）
- **平台系统依赖**：
  - **Windows**：Visual Studio Build Tools（MSVC）+ WebView2（Windows 10/11 通常已自带）；无需单独安装 OpenSSL
  - **macOS**：Xcode Command Line Tools
  - **Linux (Ubuntu/Debian)**：
    ```bash
    sudo apt-get update
    sudo apt-get install -y libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf
    ```

### 启动开发

```bash
# 安装前端依赖
npm ci

# 启动桌面端热更新开发模式
npm run tauri dev
```

### 运行检查与测试

```bash
# 前端类型检查与构建
npm run build

# Rust 单元测试（macOS / Linux）
cd src-tauri && cargo test --lib
```

> **Windows 提示**：因桌面弹窗组件依赖 Windows Common Controls v6 Manifest，若本机执行 `cargo test --lib` 遇到 `STATUS_ENTRYPOINT_NOT_FOUND`，可使用以下方式运行库单元测试：
> ```powershell
> cd src-tauri
> cargo rustc --lib --profile test -- -C "link-arg=/MANIFEST:EMBED" -C "link-arg=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
> ```

### 打包发布版本

```bash
npm run tauri build
```

## 提交 Pull Request 规范

1. 尽量保持单个 PR 聚焦一个问题或功能，便于评审。
2. 涉及数据库写操作、SQL 生成、导入/导出或同步逻辑的改动，**必须补充对应的单元测试**。
3. 提交前请确保 `npm run build` 与 `cargo test --lib` 全部通过。
4. 切勿在代码中提交任何真实数据库地址、密码、私钥或 `.ncx` / `.db` 测试文件。
