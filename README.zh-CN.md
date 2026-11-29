# Loom

[English](README.md) | [简体中文](README.zh-CN.md)

**Loom** 是一款面向多 AI 编程 Agent（Claude Code、Codex、Antigravity、Pi 等）并行协作的终端工作区管理器。

Loom 基于开源项目 [herdrdev/herdr](https://github.com/herdrdev/herdr)（Apache-2.0）演进，在此基础上新增了多 Agent 任务邮箱、侧边栏与总览任务视图、内嵌在单一二进制里的 macOS 原生暖纸 Markdown 阅读器，以及一体化的后台服务管理命令。

## 核心特性

- **多 Agent 协作与任务控制中心（`loom msg` & `Ctrl+B t`）**
  - 服务端内置轻量点对点邮箱（`loom msg send / reply / inbox / read / status / history`），支持闲时自动唤醒与消息合并，适合 Leader + 多 Worker 跨标签页派活与验收；
  - 左侧 Agent 列表在有任务或未读时自动展示单行摘要（`●N ↳ 任务标题`），无任务时不占空间；
  - **任务总览浮层**（`Ctrl+B t` 或点击侧边栏 **任务**）：一眼看清各 Workspace 的 Agent 状态与汇报，回车直跳标签页，按 `Space`/`v` 阅读完整任务书；
  - 内置多 Agent 协作规范 Skill：[skills/loom/SKILL.md](skills/loom/SKILL.md)。
- **单一二进制内置 macOS 原生暖纸 Markdown 阅读器（`Ctrl+B m` / `Ctrl+点击 .md` / `loom preview`）**
  - 通过 `build.rs` 将 AppKit + WKWebView 原生窗口与前端渲染器静态编译进 `loom` 同一个二进制，**零 Chrome/Electron 依赖，不占 Dock 图标**；
  - Obsidian 风格 **暖米白纸感阅读风**（`#F7F3EB`），右上角一键切换 **暖纸 ↔ 暗色**（`Cmd+Shift+D`），支持无衬线/衬线切换、YAML 文档属性卡、Obsidian Callout、`[[双链]]` 跳转、代码高亮与一键复制、左侧项目 `.md` 列表（`Cmd+\`）、右侧滚动联动大纲（`Cmd+Shift+O`）及文件保存自动热刷新；
  - 内置严格安全沙箱（仅允许读取授权工作区内的图片与 `.md` 文档，启用 CSP），SSH 远程连接或非 macOS 平台自动回退到终端内预览。
- **持久化会话与一体化服务管理（`loom start / stop / restart / logs`）**
  - 按 `Ctrl+B q` 脱离或关闭终端窗口，后台 Agent 继续运行，重新输入 `loom` 秒回现场；
  - macOS 下通过 `loom service install` / `loom start` / `loom stop` / `loom restart` / `loom status` / `loom logs` 一站式管理后台常驻服务。
- **可选轻量 Web 伴侣（`web-mobile/`）**
  - 零 npm 依赖的 Node.js 轻量 Web 端，支持浏览器及手机 PWA 实时查看终端与 Agent 状态；
  - 默认仅监听本机回环地址 `127.0.0.1:7681`；如需对外网/Tailscale 开放，必须配置强口令 `LOOM_TOKEN`。

## 从源码构建与安装

### 环境要求

- **macOS**（Apple Silicon / Intel，需安装 Xcode Command Line Tools 以提供 `clang` 与 AppKit/WebKit）或 **Linux**
- **Rust** 工具链（`cargo`、`rustc`）
- **Zig 0.16.0**（内置 `libghostty-vt` 编译依赖）
- **Node.js 20+**（仅使用可选的 `web-mobile/` 时需要）

### 编译安装

```bash
git clone https://github.com/lldd108/loom.git
cd loom
cargo build --release --bin loom
```

将二进制软链到 `PATH`：

```bash
mkdir -p ~/.local/bin
ln -sf "$PWD/target/release/loom" ~/.local/bin/loom
```

在终端（Ghostty、iTerm2、Kitty、Alacritty 等）中直接运行：

```bash
loom
```

## 常用快捷键与命令

| 场景 | 快捷键 / 命令 |
| --- | --- |
| 启动或重连 Loom | `loom` |
| 脱离会话（后台 Agent 不中断） | `Ctrl+B q` |
| 打开任务总览浮层 | `Ctrl+B t` |
| 搜索并预览项目 `.md` | `Ctrl+B m`（按 `Ctrl+t` 可用终端内速览） |
| 终端内直接预览 `.md` 路径 | 按住 `Ctrl+左键` 点击路径 |
| 任意命令行打开阅读窗 | `loom preview README.md` |
| 查看全部 Workspace Agent 与任务 | `loom msg status --all` |
| 派发任务书给子 Agent | `loom msg send worker --file task.md --kind task` |
| 管理 macOS 后台常驻服务 | `loom service install` / `loom start` / `loom stop` / `loom restart` |

## 可选 Web 伴侣（`web-mobile`）

默认仅监听 `127.0.0.1:7681`。如需通过 Tailscale 或私网访问，请显式指定绑定地址与强 Token：

```bash
LOOM_HOST=0.0.0.0 LOOM_TOKEN="$(openssl rand -hex 24)" node web-mobile/server.mjs
```

也可以把 Token 保存在权限为 `600` 的 `~/.config/loom/web-token` 文件中，服务端会自动读取。

## 上游致谢与开源协议

本项目采用 **Apache License 2.0** 协议开源，详见 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。

本项目基于 [herdrdev/herdr](https://github.com/herdrdev/herdr)（Apache-2.0）演进，并保留上游内置的 `libghostty-vt` 与 `portable-pty` 及其原始许可证。
