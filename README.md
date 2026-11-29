# Loom

[English](README.md) | [简体中文](README.zh-CN.md)

**Loom** is a terminal workspace manager built for running and coordinating multiple AI coding agents (Claude Code, Codex, Antigravity, Pi, and more) in parallel.

Loom is a derivative work based on [herdrdev/herdr](https://github.com/herdrdev/herdr) (Apache-2.0), extending it with a multi-agent mailbox, live task visibility, an embedded native macOS Markdown reader, and unified background service management.

## Highlights

- **Multi-Agent Control Center (`loom msg` & `Ctrl+B t`)**
  - Server-owned point-to-point mailbox (`loom msg send / reply / inbox / read / status / history`) with idle-safe auto-wake for hub-and-spoke Leader/Worker handoffs.
  - Compact single-line task summaries directly beneath active agents in the sidebar (`●N ↳ Task Title`).
  - Interactive **Task Overview** overlay (`Ctrl+B t` or click **任务** in the Agent sidebar) to inspect active work across workspaces and jump straight to any agent tab.
  - Bundled multi-agent handoff skill at [skills/loom/SKILL.md](skills/loom/SKILL.md).
- **Embedded Native macOS Markdown Reader (`Ctrl+B m` / `Ctrl+Click .md` / `loom preview`)**
  - Statically compiled into the single `loom` binary (AppKit + WKWebView, zero Chrome/Electron, no extra Dock icon).
  - Obsidian-inspired warm cream paper theme (`#F7F3EB`) with one-click toggle to Obsidian Dark (`Cmd+Shift+D`), serif/sans switch, YAML frontmatter properties, Obsidian Callouts, `[[wikilinks]]`, syntax-highlighted code blocks with copy, collapsible file list (`Cmd+\`), live scroll-spy Outline TOC (`Cmd+Shift+O`), and automatic live reload on file save.
  - Strict local-file sandboxing (images and links constrained to authorized workspace roots, CSP enabled) and automatic TUI preview fallback over SSH or non-macOS hosts.
- **Persistent Sessions & Unified Service CLI (`loom start/stop/restart/logs`)**
  - Detach (`Ctrl+B q`) or close your terminal window while background agents stay alive.
  - Manage macOS `launchd` background services directly with `loom start`, `loom stop`, `loom restart`, `loom status`, and `loom logs`.
- **Optional Local Web Companion (`web-mobile/`)**
  - Zero-dependency Node.js web UI for viewing terminals and agent status in a browser or mobile PWA.
  - Loopback-only (`127.0.0.1:7681`) by default; requires an explicit `LOOM_TOKEN` when binding to a network interface.

## Build & Install from Source

### Prerequisites

- **macOS** (Apple Silicon or Intel, with Xcode Command Line Tools for `clang` / AppKit / WebKit) or **Linux**
- **Rust** toolchain (`cargo`, `rustc`)
- **Zig 0.16.0** (required by vendored `libghostty-vt`)
- **Node.js 20+** (only needed if you use the optional `web-mobile/` companion)

### Build

```bash
git clone https://github.com/lldd108/loom.git
cd loom
cargo build --release --bin loom
```

Symlink the compiled binary into your `PATH`:

```bash
mkdir -p ~/.local/bin
ln -sf "$PWD/target/release/loom" ~/.local/bin/loom
```

Then launch Loom inside your terminal (Ghostty, iTerm2, Kitty, Alacritty, etc.):

```bash
loom
```

## Quick Reference

| Action | Shortcut / Command |
| --- | --- |
| Attach / start Loom TUI | `loom` |
| Detach (keep agents running) | `Ctrl+B q` |
| Task Overview overlay | `Ctrl+B t` |
| Browse & preview project `.md` files | `Ctrl+B m` (`Ctrl+t` for inline TUI fallback) |
| Preview `.md` path in terminal | `Ctrl+Click` on any `.md` path |
| Preview `.md` from any shell | `loom preview README.md` |
| Multi-agent status overview | `loom msg status --all` |
| Send task brief to an agent | `loom msg send worker --file task.md --kind task` |
| Manage macOS background services | `loom service install` / `loom start` / `loom stop` / `loom restart` |

## Optional Web Companion (`web-mobile`)

By default, `web-mobile/server.mjs` listens only on `127.0.0.1:7681`.
To expose it over Tailscale or a private network, provide a strong token:

```bash
LOOM_HOST=0.0.0.0 LOOM_TOKEN="$(openssl rand -hex 24)" node web-mobile/server.mjs
```

You can also store the token in `~/.config/loom/web-token` (`chmod 600`).

## Attribution & License

Loom is licensed under the **Apache License 2.0** — see [LICENSE](LICENSE) and [NOTICE](NOTICE).

Built on top of [herdrdev/herdr](https://github.com/herdrdev/herdr) (Apache-2.0) and vendored `libghostty-vt` / `portable-pty`.
