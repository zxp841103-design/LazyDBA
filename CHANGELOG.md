# Changelog

All notable changes to this project will be documented in this file.

## [Unreleased]

### Added
- 跨库数据同步配置支持一键复制（生成独立副本）
- 左侧边栏与 SQL 编辑区支持整条分隔线拖动调节尺寸（持久化记忆，双击复位）
- SQL 预览生成实时进度反馈

### Changed
- 全面优化夜间模式（Dark Mode）配色体系，统一多层级深色界面与文字对比度
- 大幅优化数据同步 SQL 预览性能：复用热连接池、批量预加载表结构、多表与源/目标数据并发拉取、按列类型快速解码
- 连接 MySQL / PostgreSQL 成功后自动选中连接配置中填写的默认数据库
- 使用纯 Rust（`aes` / `blowfish` / `cbc`）替代 `openssl` 实现 Navicat `.ncx` 解密，消除 Windows / 跨平台 OpenSSL 系统依赖
- 桌面端顶部栏移除冗余的 `Tauri 壳` 提示文案

### Fixed
- 修复同步配置编辑页中目标表结构列表在多表场景下被 Flex 压缩折叠不可见及加载竞态问题
- 修复 Windows 平台下 SQLite 导出路径安全校验（`canonicalize` 前缀不一致）问题

## [0.1.0] - 2026-08-21

### Added
- 支持 MySQL / PostgreSQL / SQLite / Redis 连接管理、分组、只读模式与环境标签（`PROD` / `TEST` / `DEV`）
- 本机加密存储连接凭证、JSON 连接导入/导出与 Navicat `.ncx` 导入
- SSH 隧道（密码/私钥认证）直连内网数据库与分阶段连接诊断
- 三栏工作台：多连接 Tab、多 SQL 查询子标签、SQL 格式化/语法检查/执行计划、数据分页与行内编辑、表结构可视化编辑、ER 图与全局命令面板（`Ctrl/Cmd + K`）
- 跨库表结构 + 数据同步（预览确认、SHA-256 防过期校验、按表事务、取消、历史记录与定时同步任务）
- SQL / CSV 导入导出与执行日志记录
