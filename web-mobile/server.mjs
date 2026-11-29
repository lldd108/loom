import http from 'node:http';
import https from 'node:https';
import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { execSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { herdr, resolveSocketPath, subscribeEvents } from './herdr-client.mjs';
import { attachWebSocketServer } from './ws.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const PUBLIC_DIR = path.join(__dirname, 'public');

const PORT = Number(process.env.LOOM_PORT || process.env.TERMDECK_PORT || 7681);
const HOST = (process.env.LOOM_HOST || process.env.TERMDECK_HOST || '127.0.0.1').trim();
const ALLOWED_ORIGINS = new Set(
  (process.env.LOOM_ALLOWED_ORIGINS || '')
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean)
);

function loadAuthToken() {
  const envToken = (process.env.LOOM_TOKEN || process.env.TERMDECK_TOKEN || '').trim();
  if (envToken) return envToken;
  const tokenFile =
    process.env.LOOM_TOKEN_FILE || path.join(os.homedir(), '.config', 'loom', 'web-token');
  try {
    if (fs.existsSync(tokenFile)) {
      return fs.readFileSync(tokenFile, 'utf8').trim();
    }
  } catch {
    // ignore unreadable token file
  }
  return '';
}

const AUTH_TOKEN = loadAuthToken();

function isLoopbackHost(host) {
  const h = (host || '').toLowerCase();
  return h === '127.0.0.1' || h === '::1' || h === 'localhost';
}

if (!isLoopbackHost(HOST) && !AUTH_TOKEN) {
  console.error(
    `[loom-web] Refusing to bind non-loopback host "${HOST}" without LOOM_TOKEN. ` +
      `Set LOOM_TOKEN (or ~/.config/loom/web-token), or bind LOOM_HOST=127.0.0.1.`
  );
  process.exit(1);
}

const startedAt = Date.now();
const sseClients = new Set();
const wsClients = new Set();

function loadPeers() {
  const peersPath = process.env.LOOM_PEERS_FILE || path.join(os.homedir(), '.config', 'loom', 'peers.json');
  try {
    if (fs.existsSync(peersPath)) {
      const parsed = JSON.parse(fs.readFileSync(peersPath, 'utf8'));
      if (Array.isArray(parsed)) return parsed.filter((p) => p && p.id && p.url);
    }
  } catch {
    // ignore malformed peers.json
  }
  return [];
}

function isSelfPeer(peer) {
  if (!peer?.url) return false;
  if (tailscaleInfo.ip && peer.url.includes(tailscaleInfo.ip)) return true;
  if (tailscaleInfo.dns && peer.url.includes(tailscaleInfo.dns)) return true;
  return false;
}

function proxyToPeer(req, res, url, peer) {
  const targetUrl = new URL(peer.url);
  if (targetUrl.protocol !== 'http:' && targetUrl.protocol !== 'https:') {
    return sendJson(res, 400, { ok: false, error: 'Unsupported peer protocol' });
  }
  const fwdUrl = new URL(url.pathname + url.search, targetUrl);
  fwdUrl.searchParams.delete('node');
  fwdUrl.searchParams.delete('token');

  const headers = {
    accept: req.headers.accept || 'application/json',
    'content-type': req.headers['content-type'] || 'application/json',
    host: targetUrl.host,
  };
  if (peer.token) {
    headers.authorization = `Bearer ${peer.token}`;
  }

  const transport = targetUrl.protocol === 'https:' ? https : http;
  const proxyReq = transport.request(
    {
      hostname: targetUrl.hostname,
      port: targetUrl.port || (targetUrl.protocol === 'https:' ? 443 : 80),
      path: fwdUrl.pathname + fwdUrl.search,
      method: req.method,
      headers,
      timeout: url.pathname === '/api/stream' ? 0 : 6000,
    },
    (proxyRes) => {
      res.writeHead(proxyRes.statusCode || 502, proxyRes.headers);
      proxyRes.pipe(res);
    }
  );

  proxyReq.on('timeout', () => {
    proxyReq.destroy(new Error(`连接 ${peer.name || peer.id} 超时（机器可能已休眠）`));
  });

  proxyReq.on('error', (err) => {
    if (!res.headersSent) {
      if (url.pathname === '/api/stream') {
        res.writeHead(200, {
          'Content-Type': 'text/event-stream; charset=utf-8',
          'Cache-Control': 'no-cache',
        });
        res.write(`event: status\ndata: ${JSON.stringify({ herdr_online: false, error: err.message })}\n\n`);
        res.end();
      } else {
        sendJson(res, 502, { ok: false, herdr_online: false, error: `${peer.name || peer.id} 当前离线或不可达: ${err.message}` });
      }
    } else {
      res.end();
    }
  });

  res.on('close', () => {
    if (!res.writableEnded) proxyReq.destroy();
  });

  if (req.method === 'GET' || req.method === 'HEAD') {
    proxyReq.end();
  } else {
    req.pipe(proxyReq);
  }
}

function detectTailscaleIpFromInterfaces() {
  const ifaces = os.networkInterfaces();
  for (const entries of Object.values(ifaces)) {
    for (const addr of entries || []) {
      if (addr.family === 'IPv4' && !addr.internal) {
        const parts = addr.address.split('.').map(Number);
        if (parts[0] === 100 && parts[1] >= 64 && parts[1] <= 127) {
          return addr.address;
        }
      }
    }
  }
  return '';
}

function detectTailscale() {
  let ip = '';
  let dns = '';
  const tsCmd =
    'for b in /usr/local/bin/tailscale /opt/homebrew/bin/tailscale /Applications/Tailscale.app/Contents/MacOS/Tailscale "$(command -v tailscale 2>/dev/null)"; do [ -x "$b" ] && echo "$b" && break; done';
  try {
    const bin = execSync(tsCmd, { encoding: 'utf8', timeout: 1500 }).trim();
    if (bin) {
      ip = execSync(`"${bin}" ip -4 2>/dev/null`, { encoding: 'utf8', timeout: 2500 }).trim().split('\n')[0] || '';
      try {
        const st = JSON.parse(execSync(`"${bin}" status --json 2>/dev/null`, { encoding: 'utf8', timeout: 2500 }));
        dns = (st?.Self?.DNSName || '').replace(/\.$/, '');
      } catch {
        // ignore
      }
    }
  } catch {
    // ignore
  }
  if (!ip) ip = detectTailscaleIpFromInterfaces();
  return { ip, dns };
}

const tailscaleInfo = detectTailscale();

function isLoopbackAddress(rawIp) {
  if (!rawIp) return false;
  const ip = rawIp.replace(/^::ffff:/, '');
  return ip === '127.0.0.1' || ip === '::1' || ip === 'localhost';
}

function getTrustedHosts() {
  const hosts = new Set([`127.0.0.1:${PORT}`, `localhost:${PORT}`, `[::1]:${PORT}`]);
  if (HOST && HOST !== '0.0.0.0' && HOST !== '::') {
    const formatted = HOST.includes(':') ? `[${HOST}]` : HOST;
    hosts.add(`${formatted.toLowerCase()}:${PORT}`);
  }
  if (tailscaleInfo.ip) hosts.add(`${tailscaleInfo.ip.toLowerCase()}:${PORT}`);
  if (tailscaleInfo.dns) hosts.add(`${tailscaleInfo.dns.toLowerCase()}:${PORT}`);
  return hosts;
}

function isAllowedOrigin(req) {
  const origin = req.headers.origin;
  if (!origin) return true;
  if (ALLOWED_ORIGINS.has(origin)) return true;
  try {
    const parsed = new URL(origin);
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return false;
    const reqHost = (req.headers.host || '').toLowerCase();
    const originHost = parsed.host.toLowerCase();
    const trustedHosts = getTrustedHosts();
    if (reqHost && originHost === reqHost && trustedHosts.has(originHost)) {
      return true;
    }
  } catch {
    return false;
  }
  return false;
}

function safeDecodeURIComponent(value) {
  try {
    return decodeURIComponent(value);
  } catch {
    return '';
  }
}

function checkAuth(req, url) {
  if (!isAllowedOrigin(req)) {
    return { ok: false, status: 403, message: 'Forbidden: cross-origin request rejected' };
  }
  const remoteIp = req.socket?.remoteAddress || '';
  if (!AUTH_TOKEN) {
    if (isLoopbackAddress(remoteIp)) {
      return { ok: true };
    }
    return {
      ok: false,
      status: 403,
      message: `Forbidden: loopback only without LOOM_TOKEN (source ${remoteIp})`,
    };
  }
  const authHeader = req.headers.authorization || '';
  const bearer = authHeader.startsWith('Bearer ') ? authHeader.slice(7).trim() : '';
  const queryToken = url.searchParams.get('token') || '';
  const cookieHeader = req.headers.cookie || '';
  const cookieMatch = cookieHeader.match(/(?:^|;\s*)termdeck_token=([^;]+)/);
  const cookieToken = cookieMatch ? safeDecodeURIComponent(cookieMatch[1]) : '';
  if (bearer === AUTH_TOKEN || queryToken === AUTH_TOKEN || cookieToken === AUTH_TOKEN) {
    return { ok: true };
  }
  return { ok: false, status: 401, message: 'Unauthorized: invalid or missing LOOM_TOKEN' };
}

function setCorsHeaders(req, res) {
  const origin = req?.headers?.origin;
  if (origin && isAllowedOrigin(req)) {
    res.setHeader('Access-Control-Allow-Origin', origin);
    res.setHeader('Vary', 'Origin');
    res.setHeader('Access-Control-Allow-Methods', 'GET, POST, OPTIONS');
    res.setHeader('Access-Control-Allow-Headers', 'Content-Type, Authorization');
  }
}

function sendJson(res, status, data, req = null) {
  const body = JSON.stringify(data);
  if (req) setCorsHeaders(req, res);
  res.writeHead(status, {
    'Content-Type': 'application/json; charset=utf-8',
    'Cache-Control': 'no-store',
  });
  res.end(body);
}

function readJsonBody(req) {
  return new Promise((resolve, reject) => {
    let body = '';
    req.on('data', (chunk) => {
      body += chunk.toString('utf8');
      if (body.length > 512 * 1024) {
        reject(new Error('Request body too large'));
        req.destroy();
      }
    });
    req.on('end', () => {
      if (!body.trim()) return resolve({});
      try {
        resolve(JSON.parse(body));
      } catch (err) {
        reject(err);
      }
    });
    req.on('error', reject);
  });
}

async function getEnrichedSnapshot() {
  const res = await herdr.snapshot();
  const snap = res?.snapshot || res;
  // Attach short preview for blocked panes so the Overview card can show what the agent is asking
  const blockedPanes = (snap.panes || []).filter((p) => p.agent_status === 'blocked');
  const previews = {};
  await Promise.all(
    blockedPanes.slice(0, 6).map(async (p) => {
      try {
        const rd = await herdr.readPane(p.pane_id, {
          source: 'recent',
          lines: 14,
          format: 'text',
          strip_ansi: true,
        });
        const text = (rd?.read?.text || '').trim();
        const nonEmpty = text
          .split(/\r?\n/)
          .map((l) => l.trim())
          .filter(Boolean);
        previews[p.pane_id] = nonEmpty.slice(-4).join('\n');
      } catch {
        // ignore
      }
    })
  );
  return { ...snap, blocked_previews: previews };
}

// Broadcast snapshot changes to all SSE & WebSocket clients (debounced)
let snapshotBroadcastTimer = null;
function scheduleSnapshotBroadcast() {
  if (snapshotBroadcastTimer || (sseClients.size === 0 && wsClients.size === 0)) return;
  snapshotBroadcastTimer = setTimeout(async () => {
    snapshotBroadcastTimer = null;
    if (sseClients.size === 0 && wsClients.size === 0) return;
    try {
      const snap = await getEnrichedSnapshot();
      const ssePayload = `event: snapshot\ndata: ${JSON.stringify(snap)}\n\n`;
      for (const client of sseClients) {
        try {
          client.res.write(ssePayload);
        } catch {
          // cleaned up on close
        }
      }
      const wsPayload = JSON.stringify({ type: 'snapshot', data: snap });
      for (const client of wsClients) {
        try {
          client.sendText(wsPayload);
        } catch {
          // cleaned up on close
        }
      }
    } catch {
      // herdr might be restarting
    }
  }, 55);
}

// Maintain a resilient event subscription to herdr.sock
let unsubEvents = null;
function ensureEventSubscription() {
  if (unsubEvents) return;
  try {
    unsubEvents = subscribeEvents(
      () => scheduleSnapshotBroadcast(),
      () => {
        unsubEvents = null;
        setTimeout(ensureEventSubscription, 2500);
      }
    );
  } catch {
    unsubEvents = null;
    setTimeout(ensureEventSubscription, 2500);
  }
}
ensureEventSubscription();

async function handleAction(body) {
  const { action } = body || {};
  switch (action) {
    case 'focus_workspace':
      return herdr.focusWorkspace(body.workspace_id);
    case 'focus_tab':
      return herdr.focusTab(body.tab_id);
    case 'focus_pane':
      return herdr.focusPane(body.pane_id);
    case 'send_input':
      return herdr.sendInput(body.pane_id, body.text || '', Array.isArray(body.keys) ? body.keys : ['enter']);
    case 'send_text':
      return herdr.sendText(body.pane_id, body.text || '');
    case 'send_keys':
      return herdr.sendKeys(body.pane_id, Array.isArray(body.keys) ? body.keys : []);
    case 'create_workspace':
      return herdr.createWorkspace({ label: body.label, cwd: body.cwd, focus: body.focus !== false });
    case 'rename_workspace':
      return herdr.renameWorkspace(body.workspace_id, body.label);
    case 'close_workspace':
      return herdr.closeWorkspace(body.workspace_id);
    case 'create_tab':
      return herdr.createTab({
        workspaceId: body.workspace_id,
        label: body.label,
        cwd: body.cwd,
        focus: body.focus !== false,
      });
    case 'rename_tab':
      return herdr.renameTab(body.tab_id, body.label);
    case 'close_tab':
      return herdr.closeTab(body.tab_id);
    case 'split_pane':
      return herdr.splitPane(body.pane_id, body.direction || 'right', body.focus !== false);
    case 'close_pane':
      return herdr.closePane(body.pane_id);
    case 'clear_pane':
      return herdr.clearPane(body.pane_id);
    case 'scroll_pane':
      return herdr.scrollPane(body.pane_id, Number(body.offset_from_bottom || 0));
    default:
      throw new Error(`Unknown action: ${action}`);
  }
}

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'application/javascript; charset=utf-8',
  '.mjs': 'application/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.webmanifest': 'application/manifest+json; charset=utf-8',
  '.png': 'image/png',
  '.json': 'application/json; charset=utf-8',
};

const server = http.createServer(async (req, res) => {
  if (req.method === 'OPTIONS') {
    if (!isAllowedOrigin(req)) {
      res.writeHead(403);
      return res.end();
    }
    setCorsHeaders(req, res);
    res.writeHead(204);
    return res.end();
  }
  let url;
  try {
    url = new URL(req.url || '/', `http://${req.headers.host || 'localhost'}`);
  } catch {
    return sendJson(res, 400, { error: 'Malformed request URL' }, req);
  }
  const auth = checkAuth(req, url);
  if (!auth.ok) {
    return sendJson(res, auth.status, { error: auth.message }, req);
  }

  // If query token was provided and valid, drop an HttpOnly cookie for smooth PWA reload
  if (AUTH_TOKEN && url.searchParams.get('token') === AUTH_TOKEN) {
    res.setHeader('Set-Cookie', `termdeck_token=${encodeURIComponent(AUTH_TOKEN)}; Path=/; HttpOnly; SameSite=Lax`);
  }

  try {
    // Nodes list (always handled by the entry host)
    if (req.method === 'GET' && url.pathname === '/api/nodes') {
      const peers = loadPeers();
      if (peers.length === 0) {
        return sendJson(res, 200, {
          nodes: [
            {
              id: 'local',
              name: os.hostname().replace(/\.local$/, ''),
              self: true,
              url: tailscaleInfo.ip ? `http://${tailscaleInfo.ip}:${PORT}` : `http://127.0.0.1:${PORT}`,
            },
          ],
        });
      }
      return sendJson(res, 200, {
        nodes: peers.map((p) => ({
          id: p.id,
          name: p.name || p.id,
          self: isSelfPeer(p),
          url: p.url,
        })),
      });
    }

    // Transparent peer proxy for ?node=<peerId>
    const nodeId = url.searchParams.get('node');
    if (nodeId && url.pathname.startsWith('/api/')) {
      const peers = loadPeers();
      const peer = peers.find((p) => p.id === nodeId);
      if (peer && !isSelfPeer(peer)) {
        return proxyToPeer(req, res, url, peer);
      }
    }

    // Health / Service Info
    if (req.method === 'GET' && url.pathname === '/api/info') {
      let pong = null;
      let herdrOnline = false;
      try {
        pong = await herdr.ping();
        herdrOnline = true;
      } catch {
        herdrOnline = false;
      }
      const memMb = Math.round((process.memoryUsage().rss / 1024 / 1024) * 10) / 10;
      return sendJson(res, 200, {
        ok: true,
        herdr_online: herdrOnline,
        herdr: pong,
        port: PORT,
        uptime_sec: Math.floor((Date.now() - startedAt) / 1000),
        memory_mb: memMb,
        sse_clients: sseClients.size,
        ws_clients: wsClients.size,
        auth_mode: AUTH_TOKEN ? 'token' : 'loopback-only',
      });
    }

    // Full snapshot
    if (req.method === 'GET' && url.pathname === '/api/snapshot') {
      const snap = await getEnrichedSnapshot();
      return sendJson(res, 200, snap);
    }

    // Pane read
    const readMatch = req.method === 'GET' && url.pathname.match(/^\/api\/pane\/([^/]+)\/read$/);
    if (readMatch) {
      const paneId = decodeURIComponent(readMatch[1]);
      const lines = Math.min(800, Math.max(20, Number(url.searchParams.get('lines') || 220)));
      const source = url.searchParams.get('source') || 'recent';
      const format = url.searchParams.get('format') || 'ansi';
      const data = await herdr.readPane(paneId, {
        source,
        lines,
        format,
        strip_ansi: format === 'text',
      });
      return sendJson(res, 200, data?.read || data);
    }

    // Live SSE Stream (snapshot + active pane output push)
    if (req.method === 'GET' && url.pathname === '/api/stream') {
      let watchedPaneId = url.searchParams.get('pane_id') || '';
      const lines = Math.min(500, Math.max(40, Number(url.searchParams.get('lines') || 220)));

      res.writeHead(200, {
        'Content-Type': 'text/event-stream; charset=utf-8',
        'Cache-Control': 'no-cache, no-transform',
        Connection: 'keep-alive',
        'X-Accel-Buffering': 'no',
      });

      const client = { res, paneId: watchedPaneId };
      sseClients.add(client);

      let lastPaneHash = '';
      let lastSnapHash = '';
      let alive = true;

      const sendEvent = (event, data) => {
        if (!alive) return;
        try {
          res.write(`event: ${event}\ndata: ${JSON.stringify(data)}\n\n`);
        } catch {
          alive = false;
        }
      };

      const pushNow = async (force = false) => {
        if (!alive) return;
        try {
          const snap = await getEnrichedSnapshot();
          const snapKey = JSON.stringify([
            snap.focused_workspace_id,
            snap.focused_tab_id,
            snap.focused_pane_id,
            snap.workspaces,
            snap.tabs,
            snap.panes?.map((p) => [p.pane_id, p.agent_status, p.label, p.title, p.terminal_title, p.focused, p.revision]),
            snap.blocked_previews,
          ]);
          if (force || snapKey !== lastSnapHash) {
            lastSnapHash = snapKey;
            sendEvent('snapshot', snap);
          }

          const targetPane = watchedPaneId || snap.focused_pane_id || snap.panes?.[0]?.pane_id;
          if (targetPane) {
            const rd = await herdr.readPane(targetPane, {
              source: 'recent',
              lines,
              format: 'ansi',
              strip_ansi: false,
            });
            const readObj = rd?.read || rd;
            const paneKey = `${readObj.pane_id}:${readObj.revision}:${(readObj.text || '').length}:${(readObj.text || '').slice(-120)}`;
            if (force || paneKey !== lastPaneHash) {
              lastPaneHash = paneKey;
              sendEvent('pane', readObj);
            }
          }
        } catch (err) {
          sendEvent('status', { herdr_online: false, error: err.message });
        }
      };

      await pushNow(true);
      const pollTimer = setInterval(() => pushNow(false), 450);
      const hbTimer = setInterval(() => {
        if (alive) {
          try {
            res.write(': ping\n\n');
          } catch {
            alive = false;
          }
        }
      }, 15000);

      req.on('close', () => {
        alive = false;
        clearInterval(pollTimer);
        clearInterval(hbTimer);
        sseClients.delete(client);
      });
      return;
    }

    // Unified Action endpoint
    if (req.method === 'POST' && url.pathname === '/api/action') {
      const body = await readJsonBody(req);
      const result = await handleAction(body);
      scheduleSnapshotBroadcast();
      return sendJson(res, 200, { ok: true, result });
    }

    // Static assets
    if (req.method === 'GET' || req.method === 'HEAD') {
      const rel = url.pathname === '/' ? 'index.html' : url.pathname.replace(/^\/+/, '');
      const fullPath = path.resolve(PUBLIC_DIR, rel);
      if (!fullPath.startsWith(PUBLIC_DIR) || !fs.existsSync(fullPath) || fs.statSync(fullPath).isDirectory()) {
        res.writeHead(404);
        return res.end('Not Found');
      }
      const ext = path.extname(fullPath);
      res.writeHead(200, {
        'Content-Type': MIME[ext] || 'application/octet-stream',
        'Cache-Control': ext === '.html' ? 'no-cache' : 'public, max-age=3600',
      });
      if (req.method === 'HEAD') return res.end();
      return fs.createReadStream(fullPath).pipe(res);
    }

    res.writeHead(405);
    res.end('Method Not Allowed');
  } catch (err) {
    return sendJson(res, 500, { ok: false, error: err?.message || String(err) });
  }
});

function getNodesList() {
  const peers = loadPeers();
  if (peers.length === 0) {
    return [
      {
        id: 'local',
        name: os.hostname().replace(/\.local$/, ''),
        self: true,
        url: tailscaleInfo.ip ? `http://${tailscaleInfo.ip}:${PORT}` : `http://127.0.0.1:${PORT}`,
      },
    ];
  }
  return peers.map((p) => ({
    id: p.id,
    name: p.name || p.id,
    self: isSelfPeer(p),
    url: p.url,
  }));
}

function bridgeWebSocketToPeer(conn, url, peer) {
  try {
    const targetUrl = new URL(peer.url);
    const wsProto = targetUrl.protocol === 'https:' ? 'wss:' : 'ws:';
    const fwdUrl = new URL('/ws' + url.search, `${wsProto}//${targetUrl.host}`);
    fwdUrl.searchParams.delete('node');
    fwdUrl.searchParams.delete('token');
    if (peer.token) {
      fwdUrl.searchParams.set('token', peer.token);
    }

    const remote = new WebSocket(fwdUrl.toString());
    const pending = [];
    const MAX_PENDING = 64;

    remote.addEventListener('open', () => {
      while (pending.length > 0) {
        remote.send(pending.shift());
      }
    });
    remote.addEventListener('message', (ev) => {
      if (typeof ev.data === 'string') conn.sendText(ev.data);
    });
    remote.addEventListener('error', () => {
      conn.sendJson({ type: 'status', herdr_online: false, error: `${peer.name || peer.id} 离线或不可达` });
    });
    remote.addEventListener('close', () => {
      conn.close(1000);
    });

    conn.on('message', (text) => {
      if (remote.readyState === WebSocket.OPEN) {
        remote.send(text);
      } else if (remote.readyState === WebSocket.CONNECTING && pending.length < MAX_PENDING) {
        pending.push(text);
      }
    });
    conn.on('close', () => {
      try {
        remote.close();
      } catch {
        // ignore
      }
    });
  } catch (err) {
    conn.sendJson({ type: 'status', herdr_online: false, error: err?.message || String(err) });
    conn.close(1011);
  }
}

attachWebSocketServer(server, {
  path: '/ws',
  authenticate: (req, url) => checkAuth(req, url),
  onConnection: (conn, _req, url) => {
    const nodeId = url.searchParams.get('node');
    if (nodeId) {
      const peers = loadPeers();
      const peer = peers.find((p) => p.id === nodeId);
      if (peer && !isSelfPeer(peer)) {
        return bridgeWebSocketToPeer(conn, url, peer);
      }
    }

    wsClients.add(conn);
    let watchedPaneId = url.searchParams.get('pane_id') || '';
    let watchedLines = Math.min(800, Math.max(40, Number(url.searchParams.get('lines') || 260)));
    let lastPaneKey = '';
    let lastSnapKey = '';
    let alive = true;
    let pollInFlight = false;

    const pushPane = async (force = false) => {
      if (!alive || !watchedPaneId) return;
      try {
        const rd = await herdr.readPane(watchedPaneId, {
          source: 'recent',
          lines: watchedLines,
          format: 'ansi',
          strip_ansi: false,
        });
        const readObj = rd?.read || rd;
        if (!readObj) return;
        const txt = readObj.text || '';
        const key = `${readObj.pane_id}:${readObj.revision}:${txt.length}:${txt.slice(0, 64)}:${txt.slice(-160)}`;
        if (force || key !== lastPaneKey) {
          lastPaneKey = key;
          conn.sendJson({ type: 'pane', data: readObj });
        }
      } catch {
        // pane might have closed or herdr restarting
      }
    };

    const pushSnapshotAndPane = async (force = false) => {
      if (!alive || pollInFlight) return;
      pollInFlight = true;
      try {
        const snap = await getEnrichedSnapshot();
        const snapKey = JSON.stringify([
          snap.focused_workspace_id,
          snap.focused_tab_id,
          snap.focused_pane_id,
          snap.workspaces,
          snap.tabs,
          snap.panes?.map((p) => [p.pane_id, p.agent_status, p.label, p.title, p.terminal_title, p.focused, p.revision]),
          snap.blocked_previews,
        ]);
        if (force || snapKey !== lastSnapKey) {
          lastSnapKey = snapKey;
          conn.sendJson({ type: 'snapshot', data: snap });
        }
        if (!watchedPaneId) {
          watchedPaneId = snap.focused_pane_id || snap.panes?.[0]?.pane_id || '';
        }
        await pushPane(force);
      } catch (err) {
        conn.sendJson({ type: 'status', herdr_online: false, error: err?.message || String(err) });
      } finally {
        pollInFlight = false;
      }
    };

    // Send hello + initial state immediately
    conn.sendJson({
      type: 'hello',
      info: {
        hostname: os.hostname().replace(/\.local$/, ''),
        port: PORT,
        auth_mode: AUTH_TOKEN ? 'token' : 'loopback-only',
        tailscale_ip: tailscaleInfo.ip,
        tailscale_dns: tailscaleInfo.dns,
        nodes: getNodesList(),
      },
    });
    pushSnapshotAndPane(true);

    // Fast pane poll (180ms) + low-frequency snapshot sync (1200ms)
    let tickCount = 0;
    const pollTimer = setInterval(() => {
      if (!alive) return;
      tickCount += 1;
      if (tickCount % 6 === 0) {
        pushSnapshotAndPane(false);
      } else {
        pushPane(false);
      }
    }, 180);

    const pingTimer = setInterval(() => {
      if (alive) conn.ping('loom');
    }, 20000);

    conn.on('message', async (raw) => {
      let msg;
      try {
        msg = JSON.parse(raw);
      } catch {
        return;
      }
      if (!msg || typeof msg !== 'object') return;

      if (msg.type === 'ping') {
        conn.sendJson({ type: 'pong', ts: Date.now() });
        return;
      }

      if (msg.type === 'subscribe') {
        const nextPane = typeof msg.pane_id === 'string' ? msg.pane_id : watchedPaneId;
        const nextLines = msg.lines ? Math.min(800, Math.max(40, Number(msg.lines))) : watchedLines;
        const changed = nextPane !== watchedPaneId || nextLines !== watchedLines;
        watchedPaneId = nextPane;
        watchedLines = nextLines;
        if (changed) lastPaneKey = '';
        await pushPane(true);
        return;
      }

      if (msg.type === 'read_pane') {
        const reqId = msg.req_id;
        try {
          const paneId = msg.pane_id || watchedPaneId;
          const lines = Math.min(800, Math.max(40, Number(msg.lines || 320)));
          const source = msg.source || 'recent';
          const rd = await herdr.readPane(paneId, { source, lines, format: 'ansi', strip_ansi: false });
          conn.sendJson({ type: 'pane', req_id: reqId, data: rd?.read || rd });
        } catch (err) {
          conn.sendJson({ type: 'action_result', req_id: reqId, ok: false, error: err?.message || String(err) });
        }
        return;
      }

      if (msg.type === 'action') {
        const reqId = msg.req_id;
        try {
          const result = await handleAction(msg);
          conn.sendJson({ type: 'action_result', req_id: reqId, ok: true, result });
          scheduleSnapshotBroadcast();
          setTimeout(() => pushPane(false), 45);
          setTimeout(() => pushPane(false), 180);
        } catch (err) {
          conn.sendJson({ type: 'action_result', req_id: reqId, ok: false, error: err?.message || String(err) });
        }
      }
    });

    conn.on('close', () => {
      alive = false;
      clearInterval(pollTimer);
      clearInterval(pingTimer);
      wsClients.delete(conn);
    });
  },
});

server.listen(PORT, HOST, () => {
  const tsUrl = tailscaleInfo.ip ? `http://${tailscaleInfo.ip}:${PORT}` : '(Tailscale 未检测到)';
  const dnsUrl = tailscaleInfo.dns ? `http://${tailscaleInfo.dns}:${PORT}` : '';
  console.log(`[loom-web] listening on ${HOST}:${PORT}`);
  console.log(`[loom-web] socket: ${resolveSocketPath()}`);
  console.log(`[loom-web] auth:   ${AUTH_TOKEN ? 'Bearer/Cookie Token' : 'Loopback only'}`);
  console.log(`[loom-web] local:  http://127.0.0.1:${PORT}`);
  console.log(`[loom-web] mobile: ${tsUrl}${dnsUrl ? `  |  ${dnsUrl}` : ''}`);
  console.log(`[loom-web] ws:     ws://127.0.0.1:${PORT}/ws`);
});
