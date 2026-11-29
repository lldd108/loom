# Loom — Local & Remote Terminal Workspace Guide

Loom is a terminal workspace manager for AI coding agents derived from [herdrdev/herdr](https://github.com/herdrdev/herdr) (Apache-2.0), with built-in multi-agent task handoff (`loom msg`), a native macOS Markdown reader (`loom preview`), and an optional local Web companion (`web-mobile`).

- **Binary**: `loom` (recommended symlink: `~/.local/bin/loom`)
- **State directory**: `~/.config/loom/` (config, session state, sockets, and logs)

## Desktop Usage

- **Local terminal (Ghostty / iTerm2 / Kitty / Alacritty)**: run `loom`.
- **Over SSH**: run `ssh -t <your-host> loom`.
- Press `Ctrl+B q` to detach without stopping background agents.

## Native Markdown Preview (macOS)

- Inside Loom: press `Ctrl+B m` to browse and preview `.md` files, or `Ctrl+Click` any `.md` path in a terminal pane.
- From any shell: run `loom preview README.md`.
- Press `Esc` or `Cmd+W` to hide the reader window and return focus to your terminal.

## Optional Web Companion (`web-mobile`)

By default, `web-mobile/server.mjs` listens **only on `127.0.0.1:7681`**.
To expose it over Tailscale or a private network, set an explicit bind address and a strong token:

```bash
LOOM_HOST=0.0.0.0 LOOM_TOKEN="$(openssl rand -hex 24)" node web-mobile/server.mjs
```

Then open `http://<your-host-or-tailscale-ip>:7681/?token=<your-token>` (or send `Authorization: Bearer <your-token>`).

## macOS Background Service Management

```bash
loom status              # Show client, server, and launchd service status
loom start               # Start background service(s)
loom stop                # Stop background service(s) and close reader
loom restart             # Restart background service(s)
loom restart --server    # Restart terminal server only
loom restart --web       # Restart web companion only
loom logs [-f]           # View or follow service logs
loom service install     # Generate and install launchd LaunchAgents
loom service uninstall   # Stop and remove launchd LaunchAgents
```
