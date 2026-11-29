---
name: loom
description: "Lightweight hub-and-spoke multi-agent task handoff inside Loom workspaces using `loom msg` and `loom agent`. Requires HERDR_ENV=1."
---

# Loom — Lightweight Multi-Agent Task Handoff

Loom organizes terminals into project **workspaces**, tabs, and panes, tracks live agent states (`idle`, `working`, `blocked`, `done`), and provides a lightweight server-owned point-to-point mailbox (`loom msg`).

Verify you are inside a Loom-managed pane before running commands:

```bash
test "${HERDR_ENV:-}" = 1
```

## Core Discipline (Read First)

- **Strict hub-and-spoke**: only the **Leader** coordinates. Workers work independently in isolation and do not message each other.
- **No idle chatter**: never send "got it / thanks / ok / working on it" acknowledgments.
- **Detailed briefs up front**: when delegating, the Leader writes a complete, self-contained task brief (preferably a Markdown file passed via `--file`), so the Worker can finish without back-and-forth.
- **Report once when done (or ask only when truly blocked)**: a Worker sends 1 final `--kind report` upon completion, or 1 `--kind question` only when blocked on an ambiguity requiring Leader's decision.
- **Close finished workers promptly**: once the Leader receives and accepts a Worker's final report (with no follow-up task), close its tab immediately with `loom tab close <tab-id>` so finished sub-agents do not pile up.

## Workspace-Scoped Agent Names

Agent names are unique **within each workspace**, so every parallel project can have its own `leader`, `fe`, `be`, `test`, or `reviewer`:

```bash
loom agent list
loom agent rename "$HERDR_PANE_ID" leader
```

Spawn every new worker in a **new tab** (not a split pane) without stealing focus, so each agent keeps full terminal width and its tab is labeled by role:

```bash
# 1. Create a background tab in the current workspace and read result.root_pane.pane_id
loom tab create --workspace "$HERDR_WORKSPACE_ID" --cwd "$PWD" --label worker-fe --no-focus
# 2. Start the agent in that new tab's root pane
loom agent start worker-fe --kind claude --pane <returned-root-pane-id>
```

Do **not** use `loom pane split` to spawn new agents unless the user explicitly asks for side-by-side panes.

Addressing:
- Same workspace: bare name (`leader`, `worker-fe`)
- Cross-workspace: `<workspace>/<agent>` (e.g. `saas-web/leader`)
- Direct pane handle: `w1:p2`

## Messaging Commands (`loom msg`)

Wake-on-need rules:
- `task`, `report`, `question`, `reply`: **idle-safe auto-wake** (never interrupts `working` or `blocked`; queues safely and wakes once when the target becomes `idle`, coalescing multiple messages into 1 wake-up).
- `info`: **no wake by default** (quiet note in mailbox; add `--wake` only if explicitly needed).
- Long/multi-line briefs are never pasted into the terminal; the target receives a 1-line wake prompt pointing to `loom msg read <id>`.

### Leader

```bash
# Delegate a detailed task brief from a Markdown file
loom msg send worker-fe --file .local/tasks/auth-fe.md --kind task

# Or delegate a short task directly
loom msg send worker-be "Add rate limiting to POST /api/login and run tests." --kind task

# Read unread worker reports/questions (marks read; add --peek to keep unread)
loom msg inbox

# Read a long report in full
loom msg read m12

# Answer a worker's blocking question
loom msg reply m14 "Use HttpOnly cookies, not localStorage JWT."

# Control-center overview of all agents, tasks, and statuses
loom msg status
loom msg status --all

# Close a finished worker's tab once its report is accepted
loom tab close <tab-id>
```

### Worker

```bash
# Read full task brief referenced in a wake prompt
loom msg read m1

# Ask the leader only if genuinely blocked on a decision (waits for reply)
loom msg send leader "Should auth use JWT or HttpOnly cookies?" --kind question --wait-reply --timeout 300000

# Send 1 concise completion report (or --file / --stdin for a detailed summary)
loom msg send leader "Login form validation complete; all 12 tests pass." --kind report
```

## Direct Pane Inspection (Fallback)

```bash
loom agent get worker-fe
loom agent read worker-fe --source recent-unwrapped --lines 120
```
