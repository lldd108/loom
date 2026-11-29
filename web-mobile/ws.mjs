import crypto from 'node:crypto';

const WS_GUID = '258EAFA5-E914-47DA-95CA-C5AB0DC85B11';
const MAX_PAYLOAD_BYTES = 4 * 1024 * 1024;

function encodeFrame(opcode, payloadBuf = Buffer.alloc(0)) {
  const len = payloadBuf.length;
  let header;
  if (len < 126) {
    header = Buffer.alloc(2);
    header[0] = 0x80 | (opcode & 0x0f);
    header[1] = len;
  } else if (len < 65536) {
    header = Buffer.alloc(4);
    header[0] = 0x80 | (opcode & 0x0f);
    header[1] = 126;
    header.writeUInt16BE(len, 2);
  } else {
    header = Buffer.alloc(10);
    header[0] = 0x80 | (opcode & 0x0f);
    header[1] = 127;
    header.writeBigUInt64BE(BigInt(len), 2);
  }
  return len > 0 ? Buffer.concat([header, payloadBuf]) : header;
}

class WsConnection {
  constructor(socket, req, url, head) {
    this.socket = socket;
    this.req = req;
    this.url = url;
    this.closed = false;
    this.buffer = head && head.length > 0 ? Buffer.from(head) : Buffer.alloc(0);
    this.fragments = [];
    this.fragmentOpcode = 0;
    this.handlers = { message: [], close: [], error: [] };

    socket.setNoDelay(true);
    socket.on('data', (chunk) => this._onData(chunk));
    socket.on('error', (err) => {
      for (const fn of this.handlers.error) {
        try {
          fn(err);
        } catch {
          // ignore listener error
        }
      }
      this._emitClose();
    });
    socket.on('close', () => this._emitClose());
    socket.on('end', () => this._emitClose());

    if (this.buffer.length > 0) {
      queueMicrotask(() => this._drainFrames());
    }
  }

  on(event, fn) {
    if (this.handlers[event]) this.handlers[event].push(fn);
    return this;
  }

  sendText(text) {
    if (this.closed || this.socket.destroyed) return false;
    try {
      const buf = Buffer.from(String(text), 'utf8');
      this.socket.write(encodeFrame(0x1, buf));
      return true;
    } catch {
      return false;
    }
  }

  sendJson(obj) {
    return this.sendText(JSON.stringify(obj));
  }

  ping(payload = '') {
    if (this.closed || this.socket.destroyed) return false;
    try {
      this.socket.write(encodeFrame(0x9, Buffer.from(payload, 'utf8')));
      return true;
    } catch {
      return false;
    }
  }

  close(code = 1000, reason = '') {
    if (this.closed) return;
    this.closed = true;
    try {
      const reasonBuf = Buffer.from(reason, 'utf8');
      const payload = Buffer.alloc(2 + reasonBuf.length);
      payload.writeUInt16BE(code, 0);
      reasonBuf.copy(payload, 2);
      if (!this.socket.destroyed) {
        this.socket.end(encodeFrame(0x8, payload));
      }
    } catch {
      try {
        this.socket.destroy();
      } catch {
        // ignore
      }
    }
    this._emitClose();
  }

  _emitClose() {
    if (this._closeEmitted) return;
    this._closeEmitted = true;
    this.closed = true;
    for (const fn of this.handlers.close) {
      try {
        fn();
      } catch {
        // ignore
      }
    }
  }

  _onData(chunk) {
    if (this.closed) return;
    this.buffer = this.buffer.length > 0 ? Buffer.concat([this.buffer, chunk]) : Buffer.from(chunk);
    this._drainFrames();
  }

  _drainFrames() {
    while (!this.closed && this.buffer.length >= 2) {
      const b0 = this.buffer[0];
      const b1 = this.buffer[1];
      const fin = (b0 & 0x80) !== 0;
      const opcode = b0 & 0x0f;
      const masked = (b1 & 0x80) !== 0;
      let payloadLen = b1 & 0x7f;
      let offset = 2;

      if (payloadLen === 126) {
        if (this.buffer.length < 4) return;
        payloadLen = this.buffer.readUInt16BE(2);
        offset = 4;
      } else if (payloadLen === 127) {
        if (this.buffer.length < 10) return;
        const bigLen = this.buffer.readBigUInt64BE(2);
        if (bigLen > BigInt(MAX_PAYLOAD_BYTES)) {
          this.close(1009, 'Message too large');
          return;
        }
        payloadLen = Number(bigLen);
        offset = 10;
      }

      if (payloadLen > MAX_PAYLOAD_BYTES) {
        this.close(1009, 'Message too large');
        return;
      }

      const maskOffset = offset;
      if (masked) offset += 4;

      if (this.buffer.length < offset + payloadLen) return;

      const payload = Buffer.allocUnsafe(payloadLen);
      this.buffer.copy(payload, 0, offset, offset + payloadLen);
      if (masked) {
        const mask = this.buffer.subarray(maskOffset, maskOffset + 4);
        for (let i = 0; i < payloadLen; i++) {
          payload[i] ^= mask[i & 3];
        }
      }

      this.buffer = this.buffer.subarray(offset + payloadLen);

      // Control frames
      if (opcode === 0x8) {
        // Close
        this.close(1000);
        return;
      }
      if (opcode === 0x9) {
        // Ping -> Pong
        if (!this.socket.destroyed) {
          this.socket.write(encodeFrame(0xa, payload));
        }
        continue;
      }
      if (opcode === 0xa) {
        // Pong
        continue;
      }

      // Data frames
      if (opcode === 0x1 || opcode === 0x2) {
        if (fin) {
          if (opcode === 0x1) this._emitMessage(payload.toString('utf8'));
        } else {
          this.fragmentOpcode = opcode;
          this.fragments = [payload];
        }
      } else if (opcode === 0x0) {
        if (this.fragments.length === 0) continue;
        this.fragments.push(payload);
        if (fin) {
          const full = Buffer.concat(this.fragments);
          const origOp = this.fragmentOpcode;
          this.fragments = [];
          this.fragmentOpcode = 0;
          if (origOp === 0x1) this._emitMessage(full.toString('utf8'));
        }
      }
    }
  }

  _emitMessage(text) {
    for (const fn of this.handlers.message) {
      try {
        fn(text);
      } catch {
        // ignore
      }
    }
  }
}

function rejectUpgrade(socket, status, message) {
  const body = String(message || '');
  const resp =
    `HTTP/1.1 ${status} Error\r\n` +
    `Content-Type: text/plain; charset=utf-8\r\n` +
    `Content-Length: ${Buffer.byteLength(body)}\r\n` +
    `Connection: close\r\n\r\n` +
    body;
  try {
    socket.end(resp);
  } catch {
    socket.destroy();
  }
}

export function attachWebSocketServer(httpServer, { path: expectedPath = '/ws', authenticate, onConnection }) {
  httpServer.on('upgrade', (req, socket, head) => {
    let url;
    try {
      url = new URL(req.url || '/', `http://${req.headers.host || 'localhost'}`);
    } catch {
      return rejectUpgrade(socket, 400, 'Bad Request');
    }

    if (url.pathname !== expectedPath) {
      return rejectUpgrade(socket, 404, 'Not Found');
    }

    if (authenticate) {
      const auth = authenticate(req, url);
      if (!auth.ok) {
        return rejectUpgrade(socket, auth.status || 401, auth.message || 'Unauthorized');
      }
    }

    const upgrade = String(req.headers.upgrade || '').toLowerCase();
    const key = req.headers['sec-websocket-key'];
    if (upgrade !== 'websocket' || !key) {
      return rejectUpgrade(socket, 400, 'Invalid WebSocket upgrade');
    }

    const accept = crypto.createHash('sha1').update(String(key).trim() + WS_GUID).digest('base64');
    const headers = [
      'HTTP/1.1 101 Switching Protocols',
      'Upgrade: websocket',
      'Connection: Upgrade',
      `Sec-WebSocket-Accept: ${accept}`,
      '\r\n',
    ].join('\r\n');

    socket.write(headers);
    const conn = new WsConnection(socket, req, url, head);
    onConnection(conn, req, url);
  });
}
