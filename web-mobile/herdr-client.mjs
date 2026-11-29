import net from 'node:net';
import os from 'node:os';
import path from 'node:path';

let reqSeq = 0;

export function resolveSocketPath() {
  if (process.env.LOOM_SOCKET) return process.env.LOOM_SOCKET;
  if (process.env.HERDR_SOCKET) return process.env.HERDR_SOCKET;
  const session = process.env.LOOM_SESSION || process.env.HERDR_SESSION;
  const baseDir = path.join(os.homedir(), '.config', 'loom');
  if (session && session !== 'default') {
    return path.join(baseDir, 'sessions', session, 'herdr.sock');
  }
  return path.join(baseDir, 'herdr.sock');
}

export function rpc(method, params = {}, { socketPath = resolveSocketPath(), timeoutMs = 4000 } = {}) {
  return new Promise((resolve, reject) => {
    const id = `td-${++reqSeq}`;
    const socket = net.createConnection(socketPath);
    let buffer = '';
    let settled = false;

    const timer = setTimeout(() => {
      if (!settled) {
        settled = true;
        socket.destroy();
        reject(new Error(`herdr.sock timeout (${method})`));
      }
    }, timeoutMs);

    const finish = (err, val) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      socket.end();
      if (err) reject(err);
      else resolve(val);
    };

    socket.on('connect', () => {
      try {
        socket.write(JSON.stringify({ id, method, params }) + '\n');
      } catch (err) {
        finish(err);
      }
    });

    socket.on('data', (chunk) => {
      buffer += chunk.toString('utf8');
      const nl = buffer.indexOf('\n');
      if (nl !== -1) {
        const line = buffer.slice(0, nl).trim();
        try {
          const parsed = JSON.parse(line);
          if (parsed.error) {
            finish(new Error(parsed.error.message || JSON.stringify(parsed.error)));
          } else {
            finish(null, parsed.result);
          }
        } catch (err) {
          finish(err);
        }
      }
    });

    socket.on('error', (err) => finish(err));
    socket.on('close', () => {
      if (!settled) finish(new Error(`herdr.sock closed before response (${method})`));
    });
  });
}

export function subscribeEvents(onEvent, onError, { socketPath = resolveSocketPath() } = {}) {
  const socket = net.createConnection(socketPath);
  let buffer = '';
  let closed = false;

  const subscriptions = [
    { type: 'workspace.created' },
    { type: 'workspace.updated' },
    { type: 'workspace.renamed' },
    { type: 'workspace.moved' },
    { type: 'workspace.closed' },
    { type: 'workspace.focused' },
    { type: 'tab.created' },
    { type: 'tab.closed' },
    { type: 'tab.focused' },
    { type: 'tab.renamed' },
    { type: 'tab.moved' },
    { type: 'pane.created' },
    { type: 'pane.closed' },
    { type: 'pane.updated' },
    { type: 'pane.focused' },
    { type: 'pane.moved' },
    { type: 'pane.exited' },
    { type: 'pane.agent_detected' },
    { type: 'layout.updated' },
  ];

  socket.on('connect', () => {
    const req = {
      id: `td-sub-${++reqSeq}`,
      method: 'events.subscribe',
      params: { subscriptions },
    };
    socket.write(JSON.stringify(req) + '\n');
  });

  socket.on('data', (chunk) => {
    buffer += chunk.toString('utf8');
    let nl;
    while ((nl = buffer.indexOf('\n')) !== -1) {
      const line = buffer.slice(0, nl).trim();
      buffer = buffer.slice(nl + 1);
      if (!line) continue;
      try {
        const msg = JSON.parse(line);
        onEvent(msg);
      } catch {
        // ignore malformed line
      }
    }
  });

  socket.on('error', (err) => {
    if (!closed && onError) onError(err);
  });

  socket.on('close', () => {
    if (!closed && onError) onError(new Error('event subscription closed'));
  });

  return () => {
    closed = true;
    socket.destroy();
  };
}

export const herdr = {
  ping: () => rpc('ping'),
  snapshot: () => rpc('session.snapshot'),
  readPane: (paneId, { source = 'recent', lines = 220, format = 'ansi', strip_ansi = false } = {}) =>
    rpc('pane.read', { pane_id: paneId, source, lines, format, strip_ansi }),
  sendInput: (paneId, text = '', keys = ['enter']) =>
    rpc('pane.send_input', { pane_id: paneId, text, keys }),
  sendText: (paneId, text) => rpc('pane.send_text', { pane_id: paneId, text }),
  sendKeys: (paneId, keys) => rpc('pane.send_keys', { pane_id: paneId, keys }),
  focusWorkspace: (workspaceId) => rpc('workspace.focus', { workspace_id: workspaceId }),
  focusTab: (tabId) => rpc('tab.focus', { tab_id: tabId }),
  focusPane: (paneId) => rpc('pane.focus', { pane_id: paneId }),
  createWorkspace: ({ label, cwd, focus = true } = {}) => {
    const params = { focus };
    if (label) params.label = label;
    if (cwd) params.cwd = cwd;
    return rpc('workspace.create', params);
  },
  renameWorkspace: (workspaceId, label) => rpc('workspace.rename', { workspace_id: workspaceId, label }),
  closeWorkspace: (workspaceId) => rpc('workspace.close', { workspace_id: workspaceId }),
  createTab: ({ workspaceId, label, cwd, focus = true } = {}) => {
    const params = { focus };
    if (workspaceId) params.workspace_id = workspaceId;
    if (label) params.label = label;
    if (cwd) params.cwd = cwd;
    return rpc('tab.create', params);
  },
  renameTab: (tabId, label) => rpc('tab.rename', { tab_id: tabId, label }),
  closeTab: (tabId) => rpc('tab.close', { tab_id: tabId }),
  splitPane: (paneId, direction = 'right', focus = true) =>
    rpc('pane.split', { target_pane_id: paneId, direction, focus }),
  closePane: (paneId) => rpc('pane.close', { pane_id: paneId }),
  clearPane: (paneId) => rpc('pane.clear', { pane_id: paneId }),
  scrollPane: (paneId, offsetFromBottom) =>
    rpc('pane.scroll', { pane_id: paneId, offset_from_bottom: offsetFromBottom }),
};
