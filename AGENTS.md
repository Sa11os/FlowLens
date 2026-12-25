# FlowLens Agent 开发与版本管理约束

本文件对所有在本仓库工作的 AI Agent 与开发者生效。

## 1. 语义化版本管理（强制）

遵循 [Semantic Versioning](https://semver.org/lang/zh-CN/)（`MAJOR.MINOR.PATCH`），**严禁在不同功能/修复构建中复用同一个版本号**。

- **版本号唯一真相源**：[Cargo.toml](Cargo.toml) 的 `package.version`。
  - 修改 `Cargo.toml` 版本号后，必须同步更新 `Cargo.lock`（例如运行 `cargo check` / `cargo test`）以及 [packaging/FlowLens.iss](packaging/FlowLens.iss) 中的默认回退版本 `#define AppVersion`。
  - 桌面端诊断页通过 `env!("CARGO_PKG_VERSION")` 展示当前版本，构建脚本 [packaging/Build.ps1](packaging/Build.ps1) 自动读取 `Cargo.toml` 版本生成 `FlowLens-Setup-<version>-x64.exe`。
- **递增规则**：
  - **PATCH（`x.y.Z+1`）**：缺陷修复、UI 细节优化、性能优化、打包脚本修复等不引入新功能的改动。
  - **MINOR（`x.Y+1.0`）**：新增面向用户的功能（例如远端 IP 流量记录、系统托盘后台运行、首页历史视图、EXE 安装包等）。
  - **MAJOR（`X+1.0.0`）**：破坏性变更（协议/数据库不兼容升级或正式 1.0 里程碑）。
- **触发时机**：
  - 仅在准备发布新版本（执行 `tag` 发版流程或用户明确要求本地构建安装包）前，检查自上一个版本标签以来的变更，递增版本号并更新 [CHANGELOG.md](CHANGELOG.md)。
  - **未分配 `tag` 的日常开发/修复提交不需要在本地执行发布构建或生成安装包 `.exe`**；一旦执行 `tag` 分配了版本号与标签（或用户明确要求本地打包测试），**本地也允许并可以执行** `.\packaging\Build.ps1` 构建安装包（产物输出至 `dist/releases/v<version>/` 与 `dist/latest/`），同时推送 `v*` 标签也会触发 GitHub Actions 自动构建发布。
  - 同一需求下的连续本地调试可以共用即将发布的新版本号，但**一旦产出已打标发布的版本，下一轮发布必须递增版本号**。

## 2. 变更日志与 Git 标签

- 每次递增版本必须同步更新根目录 [CHANGELOG.md](CHANGELOG.md)，按日期与版本号记录面向用户的 **新增 / 优化 / 修复** 条目。
- 推送发布版本到远端 `master` 时，必须打上与 `Cargo.toml` 一致的附注标签（如 `v0.4.0`），以触发 `.github/workflows/release.yml` 自动构建并发布 GitHub Release。
- **`tag` 快捷发版指令（强制响应）**：当用户单独发送 `tag`（或要求为本次/上次提交打 tag）时，Agent 必须直接执行以下完整发版流程：
  1. 检查工作区及自上一个 `v*` 标签以来的提交内容（含未提交改动或尚未打 tag 的最近提交）。
  2. 按第 1 节 SemVer 规则自动分配新的版本号（`PATCH` / `MINOR` / `MAJOR`）；若 `Cargo.toml` 尚未递增，则同步更新 `Cargo.toml`、`Cargo.lock`、`packaging/FlowLens.iss` 与 `CHANGELOG.md`。
  3. 运行 `cargo fmt --all -- --check` 与 `cargo test --locked` 校验无误后提交（若有新改动），为目标提交创建附注标签 `git tag -a v<version> -m "FlowLens v<version>"`。
  4. 将 `master` 分支与 `v<version>` 标签一并推送至远端 `origin`，触发 GitHub Actions 自动构建与 Release 发布，并向用户汇报新版本号、提交哈希与发布链接。

## 3. 产物目录与文件管理（强制）

- **`target/` 目录仅存放 Cargo 编译缓存与产物**（`debug/`、`release/` 等）。**严禁**将安装包、临时脚本、自检目录、截图或其他非 Cargo 文件写入 `target/`。
- **所有发布安装包统一由 `.\packaging\Build.ps1` 管理并输出到 `dist/`（已加入 `.gitignore`）**：
  - `dist/releases/v<version>/`：按版本号归档该版本的 `FlowLens-Setup-<version>-x64.exe`、`FlowLens-<version>-win-x64.zip` 与 `SHA256SUMS.txt`。
  - `dist/latest/`：始终仅保留**当前最新版本**的 `FlowLens-Setup-<version>-x64.exe` 与 `SHA256SUMS.txt`，旧版本自动清理不堆积。
- 自检与测试临时目录（如 `--smoke` / `--cycle`）必须写入系统临时目录（`%TEMP%\FlowLens-probe\`）并在退出时自动清理。

## 4. 安全边界与提交前验证

- 禁止破坏 `src/host.rs` 与 `packaging/Common.ps1` 约定的受保护安装目录 ACL 与服务权限隔离。
- 日常提交前必须通过：
  1. `cargo fmt --all -- --check`
  2. `cargo test --locked`
  3. 涉及前端或桌面窗口改动时运行 `cargo run --locked -- --smoke`
- **构建策略**：
  - 未分配 `tag` 的普通提交**不执行** `cargo build --release` 或 `.\packaging\Build.ps1` 构建安装包 `.exe`。
  - **已分配 `tag` 发版时或用户明确要求本地打包时**，本地允许并可以运行 `.\packaging\Build.ps1` 构建安装包（产物输出至 `dist/releases/v<version>/` 与 `dist/latest/`），同时推送 `v*` 标签会触发 GitHub Actions 自动构建并发布 Release。
