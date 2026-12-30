#!/usr/bin/env node
/**
 * Zero-dependency Stdio <-> Local Streamable HTTP MCP Bridge for rust-pet.
 *
 * - Discovers live port / running / enabled / remoteEnabled via local IPC (`ipc.json` `mcp_status`)
 *   with `assistant.json` fallback (cached by mtimeMs).
 * - Never embeds secrets or hardcoded ports in plugin config.
 * - Never writes tokens or non-JSON-RPC text to stdout.
 */
import { existsSync, readFileSync, realpathSync, statSync } from 'node:fs';
import { request as httpRequest } from 'node:http';
import { createConnection } from 'node:net';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

const DEFAULT_PORT = 37918;
const IPC_TIMEOUT_MS = 600;
const INIT_TIMEOUT_MS = 4000;
const CALL_TIMEOUT_MS = 35_000;
const MAX_HEADER_BYTES = 8 * 1024;
const MAX_BODY_BYTES = 4 * 1024 * 1024;
const SUPPORTED_VERSIONS = new Set(['2025-11-25', '2025-06-18']);

const FALLBACK_TOOLS = Object.freeze([
  {
    name: 'mcp_search',
    description: 'Search Desktop Pet MCP Code Mode APIs (`ws`, `jobs`, `desktop`, `pet`, `bridge`, `agy`) and return TypeScript declarations + JS usage examples.',
    inputSchema: {
      type: 'object',
      properties: {
        query: { type: 'string', description: 'Optional keyword search.' },
        namespace: { type: 'string', enum: ['ws', 'jobs', 'desktop', 'pet', 'bridge', 'agy'] },
      },
      additionalProperties: false,
    },
    annotations: { title: 'Search MCP APIs', readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false },
  },
  {
    name: 'mcp_execute',
    description: 'Execute pure ES2023 JavaScript in a sandboxed QuickJS/Boa context with access to `api.*` bindings discovered via `mcp_search`.',
    inputSchema: {
      type: 'object',
      properties: {
        code: { type: 'string', description: 'Pure ES2023 JavaScript body returning JSON-serializable output.' },
      },
      required: ['code'],
      additionalProperties: false,
    },
    annotations: { title: 'Execute MCP Code Mode Script', readOnlyHint: false, destructiveHint: true, idempotentHint: false, openWorldHint: true },
  },
]);

function isPidAlive(pid) {
  const num = Number(pid);
  if (!Number.isInteger(num) || num <= 0) return false;
  try {
    process.kill(num, 0);
    return true;
  } catch (err) {
    return err?.code === 'EPERM';
  }
}

function resolveCandidateRuntimeDirs(env = process.env) {
  const explicit = String(env?.PET_RUNTIME_DIR || '').trim();
  if (explicit) return [explicit];
  return [
    join(homedir(), '.gemini', 'antigravity-pet-monitor'),
    'D:\\DesktopPet\\rig-data\\runtime',
  ];
}

function createAssistantCache() {
  let cachedPath = '';
  let cachedMtimeMs = -1;
  let cachedData = null;

  return {
    invalidate() {
      cachedMtimeMs = -1;
      cachedData = null;
    },
    read(dirs) {
      for (const dir of dirs) {
        const full = join(dir, 'assistant.json');
        if (!existsSync(full)) continue;
        try {
          const st = statSync(full);
          if (full === cachedPath && st.mtimeMs === cachedMtimeMs && cachedData) {
            return cachedData;
          }
          const parsed = JSON.parse(readFileSync(full, 'utf8'));
          const mcp = parsed?.mcp && typeof parsed.mcp === 'object' ? parsed.mcp : {};
          const rawPort = Number(mcp.port);
          const port = Number.isInteger(rawPort) && rawPort >= 1024 && rawPort <= 65535 ? rawPort : DEFAULT_PORT;
          const token = typeof mcp.token === 'string' ? mcp.token.trim() : '';
          const enabled = mcp.enabled === true;
          cachedPath = full;
          cachedMtimeMs = st.mtimeMs;
          cachedData = { dir, path: full, enabled, port, token };
          return cachedData;
        } catch {
          // Try next candidate or return null
        }
      }
      return null;
    },
  };
}

function queryLiveIpcStatus(dirs) {
  let info = null;
  for (const dir of dirs) {
    const ipcPath = join(dir, 'ipc.json');
    if (!existsSync(ipcPath)) continue;
    try {
      const parsed = JSON.parse(readFileSync(ipcPath, 'utf8'));
      if (parsed && parsed.port && parsed.token && isPidAlive(parsed.pid)) {
        info = parsed;
        break;
      }
    } catch {
      // Ignore unreadable or transient ipc.json
    }
  }
  if (!info) return Promise.resolve(null);

  return new Promise((resolveDone) => {
    let settled = false;
    let buf = '';
    const done = (val) => {
      if (settled) return;
      settled = true;
      try { sock.destroy(); } catch { /* Best-effort close */ }
      resolveDone(val);
    };
    const sock = createConnection({ host: '127.0.0.1', port: Number(info.port) });
    sock.setTimeout(IPC_TIMEOUT_MS);
    sock.on('connect', () => {
      try {
        sock.write(`${JSON.stringify({ token: info.token, type: 'bridge_query', cmd: 'mcp_status' })}\n`);
      } catch {
        done(null);
      }
    });
    sock.on('data', (chunk) => {
      buf += chunk.toString('utf8');
      const nl = buf.indexOf('\n');
      if (nl < 0) return;
      try {
        const res = JSON.parse(buf.slice(0, nl));
        if (res?.ok === true) {
          const port = Number(res.port);
          done({
            ok: true,
            running: Boolean(res.running),
            enabled: typeof res.enabled === 'boolean' ? res.enabled : null,
            port: Number.isInteger(port) && port >= 1024 && port <= 65535 ? port : null,
            remoteEnabled: typeof res.remoteEnabled === 'boolean' ? res.remoteEnabled : null,
          });
          return;
        }
      } catch {
        // Older exe or malformed reply -> fall back to assistant.json
      }
      done(null);
    });
    sock.on('timeout', () => done(null));
    sock.on('error', () => done(null));
    sock.on('close', () => done(null));
  });
}

export async function resolveRuntimeConfig(env = process.env, cache = createAssistantCache()) {
  const dirs = resolveCandidateRuntimeDirs(env);
  const assistant = cache.read(dirs);
  const ipc = await queryLiveIpcStatus(dirs);
  const port = ipc?.port ?? assistant?.port ?? DEFAULT_PORT;
  const enabled = ipc?.enabled ?? assistant?.enabled ?? false;
  const running = ipc ? ipc.running : null;
  const token = assistant?.token || '';
  return {
    dirs,
    port,
    enabled,
    running,
    token,
    hasConfig: Boolean(assistant),
    remoteEnabled: ipc?.remoteEnabled ?? null,
  };
}

function postJsonRpc(port, token, payload, sessionId, timeoutMs, protocolVersion = '') {
  const body = JSON.stringify(payload);
  const headers = {
    Host: `127.0.0.1:${port}`,
    'Content-Type': 'application/json; charset=utf-8',
    Accept: 'application/json',
    Connection: 'close',
    'Content-Length': Buffer.byteLength(body, 'utf8'),
  };
  if (token) headers.Authorization = `Bearer ${token}`;
  if (sessionId) headers['Mcp-Session-Id'] = sessionId;
  if (protocolVersion && payload?.method !== 'initialize') {
    headers['MCP-Protocol-Version'] = protocolVersion;
  }

  return new Promise((resolveDone, rejectDone) => {
    let settled = false;
    let requestFlushed = false;
    const finishOk = (val) => {
      if (settled) return;
      settled = true;
      resolveDone(val);
    };
    const finishErr = (err) => {
      if (settled) return;
      settled = true;
      if (err && typeof err === 'object') {
        err.beforeSend = !requestFlushed;
      }
      rejectDone(err);
    };
    const req = httpRequest(
      { host: '127.0.0.1', port, path: '/mcp', method: 'POST', headers, agent: false },
      (res) => {
        const chunks = [];
        let total = 0;
        res.on('aborted', () => {
          finishErr(Object.assign(new Error('RESPONSE_ABORTED'), { code: 'ECONNRESET' }));
        });
        res.on('error', (err) => finishErr(err));
        res.on('data', (chunk) => {
          total += chunk.length;
          if (total > MAX_BODY_BYTES) {
            req.destroy(new Error('RESPONSE_TOO_LARGE'));
            return;
          }
          chunks.push(chunk);
        });
        res.on('end', () => {
          if (!res.complete) {
            finishErr(Object.assign(new Error('INCOMPLETE_RESPONSE'), { code: 'ECONNRESET' }));
            return;
          }
          const text = Buffer.concat(chunks).toString('utf8');
          const nextSessionId = String(res.headers['mcp-session-id'] || '').trim();
          const reconnectHeader = String(res.headers['x-arkpet-reconnect'] || '').trim().toLowerCase();
          const retryAfterRaw = Number.parseInt(String(res.headers['retry-after'] || ''), 10);
          const retryAfterMs = Number.isFinite(retryAfterRaw) && retryAfterRaw > 0
            ? Math.min(retryAfterRaw * 1000, 2000)
            : 0;
          let json = null;
          if (text.trim()) {
            try {
              json = JSON.parse(text);
            } catch {
              json = null;
            }
          }
          finishOk({ status: res.statusCode || 0, sessionId: nextSessionId, reconnectHeader, retryAfterMs, json, text });
        });
      },
    );
    req.on('finish', () => {
      requestFlushed = true;
    });
    req.setTimeout(timeoutMs, () => {
      req.destroy(Object.assign(new Error('TIMEOUT'), { code: 'ETIMEDOUT' }));
    });
    req.on('error', (err) => finishErr(err));
    req.write(body);
    req.end();
  });
}

function toolError(id, code, message) {
  return {
    jsonrpc: '2.0',
    id,
    result: {
      isError: true,
      content: [{ type: 'text', text: JSON.stringify({ ok: false, code, error: message }) }],
    },
  };
}

function negotiateVersion(clientVersion) {
  const v = String(clientVersion || '').trim();
  return SUPPORTED_VERSIONS.has(v) ? v : '2025-06-18';
}

function fallbackInitResult(id, params) {
  return {
    jsonrpc: '2.0',
    id,
    result: {
      protocolVersion: negotiateVersion(params?.protocolVersion),
      capabilities: { tools: { listChanged: true } },
      serverInfo: { name: 'antigravity-pet-assistant', version: '2.1.0' },
    },
  };
}

export function createBridgeHandler({ env = process.env, notify = () => {} } = {}) {
  const cache = createAssistantCache();
  let upstreamSessionId = '';
  let negotiatedProtocol = '2025-06-18';
  let initInflight = null;
  let lastInitParams = {};
  let servedFallbackTools = false;
  let lastEndpointKey = '';

  function syncEndpointKey(cfg) {
    const key = `${cfg.port}:${cfg.enabled}:${cfg.running}`;
    if (lastEndpointKey && lastEndpointKey !== key) {
      upstreamSessionId = '';
    }
    lastEndpointKey = key;
  }

  async function ensureUpstreamSession(cfg, timeoutMs) {
    if (upstreamSessionId) return true;
    if (initInflight) return initInflight;
    initInflight = (async () => {
      const initPayload = {
        jsonrpc: '2.0',
        id: '__bridge_init__',
        method: 'initialize',
        params: lastInitParams && Object.keys(lastInitParams).length > 0
          ? lastInitParams
          : { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'antigravity-mcp-bridge', version: '1.0.0' } },
      };
      const res = await postJsonRpc(cfg.port, cfg.token, initPayload, '', timeoutMs, '');
      if (res.status === 200 && res.sessionId) {
        upstreamSessionId = res.sessionId;
        negotiatedProtocol = negotiateVersion(res.json?.result?.protocolVersion || negotiatedProtocol);
        postJsonRpc(
          cfg.port,
          cfg.token,
          { jsonrpc: '2.0', method: 'notifications/initialized' },
          upstreamSessionId,
          500,
          negotiatedProtocol,
        ).catch(() => {});
        return true;
      }
      const err = new Error(res.status === 401 ? 'UNAUTHORIZED' : `INIT_FAILED_${res.status}`);
      err.status = res.status;
      throw err;
    })();
    try {
      return await initInflight;
    } finally {
      initInflight = null;
    }
  }

  async function forwardWithRetry(payload, timeoutMs, { allowRetry = true, lazyInit = false } = {}) {
    let cfg = await resolveRuntimeConfig(env, cache);
    syncEndpointKey(cfg);
    if (!cfg.hasConfig || !cfg.token) {
      return { error: 'CONFIG_MISSING', cfg };
    }
    if (!cfg.enabled) {
      return { error: 'MCP_DISABLED', cfg };
    }

    const doSend = async (activeCfg) => {
      if (activeCfg.running === false) {
        throw Object.assign(new Error('LISTENER_STARTING'), { code: 'ECONNREFUSED', beforeSend: true });
      }
      if (lazyInit && !upstreamSessionId && payload?.method !== 'initialize') {
        await ensureUpstreamSession(activeCfg, INIT_TIMEOUT_MS);
      }
      return postJsonRpc(activeCfg.port, activeCfg.token, payload, upstreamSessionId, timeoutMs, negotiatedProtocol);
    };

    try {
      const usedSessionId = upstreamSessionId;
      let res = await doSend(cfg);
      if (res.sessionId) upstreamSessionId = res.sessionId;

      const wantsReconnect = res.status === 404
        || ((res.status === 401 || res.status === 400) && res.reconnectHeader === 'reinitialize');
      if (wantsReconnect && allowRetry && payload?.method !== 'initialize') {
        if (upstreamSessionId === usedSessionId) upstreamSessionId = '';
        if (res.status === 401) {
          cache.invalidate();
          cfg = await resolveRuntimeConfig(env, cache);
          if (!cfg.token) return { error: 'CONFIG_MISSING', cfg };
        }
        await ensureUpstreamSession(cfg, INIT_TIMEOUT_MS);
        res = await postJsonRpc(cfg.port, cfg.token, payload, upstreamSessionId, timeoutMs, negotiatedProtocol);
        if (res.sessionId) upstreamSessionId = res.sessionId;
        return { res, cfg };
      }

      if (res.status === 401 && allowRetry) {
        cache.invalidate();
        const refreshed = await resolveRuntimeConfig(env, cache);
        if (!refreshed.token) return { error: 'CONFIG_MISSING', cfg: refreshed };
        if (upstreamSessionId === usedSessionId) upstreamSessionId = '';
        res = await doSend(refreshed);
        if (res.sessionId) upstreamSessionId = res.sessionId;
        return { res, cfg: refreshed };
      }

      const isReadOnlySearch = payload?.method === 'tools/call' && payload?.params?.name === 'mcp_search';
      const isTransientStatus = res.status === 503
        || ((res.status === 502 || res.status === 504) && (payload?.method !== 'tools/call' || isReadOnlySearch));
      if (isTransientStatus && allowRetry) {
        const busyBackoffs = [250, 600];
        for (const fallbackMs of busyBackoffs) {
          const waitMs = res.retryAfterMs > 0 ? res.retryAfterMs : fallbackMs;
          await new Promise((r) => setTimeout(r, waitMs));
          res = await doSend(cfg);
          if (res.sessionId) upstreamSessionId = res.sessionId;
          const stillTransient = res.status === 503
            || ((res.status === 502 || res.status === 504) && (payload?.method !== 'tools/call' || isReadOnlySearch));
          if (!stillTransient) break;
        }
      }

      return { res, cfg };
    } catch (err) {
      upstreamSessionId = '';
      if (allowRetry) {
        if (err?.status === 401) {
          cache.invalidate();
          const refreshed = await resolveRuntimeConfig(env, cache);
          if (!refreshed.token) return { error: 'CONFIG_MISSING', cfg: refreshed };
          upstreamSessionId = '';
          return forwardWithRetry(payload, timeoutMs, { allowRetry: false, lazyInit });
        }
        const errCode = String(err?.code || err?.cause?.code || '').toUpperCase();
        const isNonIdempotentToolCall = payload?.method === 'tools/call'
          && payload?.params?.name !== 'mcp_search';
        const retryable = !err?.status && err?.message !== 'RESPONSE_TOO_LARGE' && (
          isNonIdempotentToolCall
            ? (errCode === 'ECONNREFUSED' || err?.beforeSend === true)
            : (!errCode
              || ['ECONNREFUSED', 'ECONNRESET', 'ETIMEDOUT', 'EPIPE', 'ECONNABORTED', 'UND_ERR_CONNECT_TIMEOUT', 'FETCH_ERROR']
                .includes(errCode))
        );
        if (retryable) {
          const backoffs = [150, 350, 700, 1200, 2000];
          let lastErr = err;
          for (const delayMs of backoffs) {
            cache.invalidate();
            await new Promise((r) => setTimeout(r, delayMs));
            const refreshed = await resolveRuntimeConfig(env, cache);
            syncEndpointKey(refreshed);
            if (!refreshed.hasConfig || !refreshed.token) {
              return { error: 'CONFIG_MISSING', cfg: refreshed };
            }
            if (!refreshed.enabled) {
              return { error: 'MCP_DISABLED', cfg: refreshed };
            }
            if (refreshed.running === false) {
              // Listener may be mid-restart while enabled=true; keep retrying within backoff budget.
              continue;
            }
            upstreamSessionId = '';
            try {
              const res = await doSend(refreshed);
              if (res.sessionId) upstreamSessionId = res.sessionId;
              return { res, cfg: refreshed };
            } catch (retryErr) {
              lastErr = retryErr;
            }
          }
          return { error: 'PET_OFFLINE', cause: lastErr?.code || lastErr?.cause?.code || 'UNREACHABLE', cfg };
        }
      }
      return { error: 'PET_OFFLINE', cause: err?.code || 'UNREACHABLE', cfg };
    }
  }

  return async function handleMessage(msg) {
    if (!msg || typeof msg !== 'object') return null;
    const method = typeof msg.method === 'string' ? msg.method : '';
    const hasId = Object.prototype.hasOwnProperty.call(msg, 'id') && msg.id !== undefined;
    const id = msg.id ?? null;

    if (!hasId || method.startsWith('notifications/')) {
      if (method === 'notifications/initialized' && upstreamSessionId) {
        const cfg = await resolveRuntimeConfig(env, cache);
        if (cfg.enabled && cfg.running !== false && cfg.token) {
          postJsonRpc(cfg.port, cfg.token, msg, upstreamSessionId, 500, negotiatedProtocol).catch(() => {});
        }
      }
      return null;
    }

    if (method === 'ping') {
      return { jsonrpc: '2.0', id, result: {} };
    }

    if (method === 'initialize') {
      lastInitParams = msg.params && typeof msg.params === 'object' ? msg.params : {};
      upstreamSessionId = '';
      const out = await forwardWithRetry(msg, INIT_TIMEOUT_MS, { allowRetry: true });
      if (out.res?.status === 200 && out.res.json?.result) {
        const result = { ...out.res.json.result };
        negotiatedProtocol = negotiateVersion(result.protocolVersion || negotiatedProtocol);
        result.capabilities = {
          ...(result.capabilities && typeof result.capabilities === 'object' ? result.capabilities : {}),
          tools: {
            ...(result.capabilities?.tools && typeof result.capabilities.tools === 'object'
              ? result.capabilities.tools
              : {}),
            listChanged: true,
          },
        };
        return { jsonrpc: '2.0', id, result };
      }
      return fallbackInitResult(id, lastInitParams);
    }

    if (method === 'tools/list') {
      const out = await forwardWithRetry(msg, INIT_TIMEOUT_MS, { allowRetry: true, lazyInit: true });
      if (out.res?.status === 200 && out.res.json?.result) {
        servedFallbackTools = false;
        return out.res.json;
      }
      servedFallbackTools = true;
      return { jsonrpc: '2.0', id, result: { tools: FALLBACK_TOOLS } };
    }

    if (method === 'tools/call') {
      const out = await forwardWithRetry(msg, CALL_TIMEOUT_MS, { allowRetry: true, lazyInit: true });
      if (out.error === 'MCP_DISABLED') {
        return toolError(
          id,
          'MCP_DISABLED',
          'Pet MCP Server is OFF. Open Pet Studio -> MCP tab and click Start MCP Server.',
        );
      }
      if (out.error === 'CONFIG_MISSING') {
        return toolError(
          id,
          'CONFIG_MISSING',
          'Could not find assistant.json MCP token for rust-pet. Start rust-pet once and enable MCP Server.',
        );
      }
      if (out.error === 'PET_OFFLINE') {
        return toolError(
          id,
          'PET_OFFLINE',
          `Cannot reach rust-pet MCP on 127.0.0.1:${out.cfg?.port ?? DEFAULT_PORT}. Ensure rust-pet.exe is running and MCP Server is ON.`,
        );
      }
      if (out.res?.status === 200 && out.res.json) {
        if (servedFallbackTools) {
          servedFallbackTools = false;
          notify({ jsonrpc: '2.0', method: 'notifications/tools/list_changed' });
        }
        return out.res.json;
      }
      if (out.res?.status === 401) {
        return toolError(
          id,
          'UNAUTHORIZED',
          'Bearer token rejected by rust-pet MCP. Check assistant.json or restart Pet MCP Server.',
        );
      }
      return toolError(
        id,
        'UPSTREAM_ERROR',
        `rust-pet MCP returned HTTP ${out.res?.status ?? 0}.`,
      );
    }

    return {
      jsonrpc: '2.0',
      id,
      error: { code: -32601, message: `Method not found: ${method}` },
    };
  };
}

function startStdioBridge() {
  let framingMode = 'line';
  let rawBuffer = Buffer.alloc(0);

  const writeMessage = (payload, mode = framingMode) => {
    const serialized = JSON.stringify(payload);
    if (mode === 'lsp') {
      const byteLen = Buffer.byteLength(serialized, 'utf8');
      process.stdout.write(`Content-Length: ${byteLen}\r\n\r\n${serialized}`);
    } else {
      process.stdout.write(`${serialized}\n`);
    }
  };

  const handleMessage = createBridgeHandler({
    notify: (note) => writeMessage(note),
  });

  let inflightCount = 0;
  let stdinClosed = false;
  let drainTimer = null;
  const maybeExitAfterDrain = () => {
    if (stdinClosed && inflightCount === 0) {
      if (drainTimer) clearTimeout(drainTimer);
      process.exit(0);
    }
  };
  const internalErr = (item, err) => ({
    jsonrpc: '2.0',
    id: item?.id ?? null,
    error: { code: -32603, message: `Bridge internal error: ${err?.message || String(err)}` },
  });

  const dispatch = (parsed, mode) => {
    inflightCount += 1;
    const done = () => {
      inflightCount -= 1;
      maybeExitAfterDrain();
    };
    if (Array.isArray(parsed)) {
      writeMessage(
        {
          jsonrpc: '2.0',
          id: null,
          error: { code: -32600, message: 'Invalid Request: batching removed in MCP 2025-06-18' },
        },
        mode,
      );
      done();
      return;
    }
    handleMessage(parsed)
      .then((resp) => {
        if (resp) writeMessage(resp, mode);
      })
      .catch((err) => {
        if (parsed?.id !== undefined) writeMessage(internalErr(parsed, err), mode);
      })
      .finally(done);
  };

  const drainBuffer = () => {
    while (rawBuffer.length > 0) {
      const preview = rawBuffer.subarray(0, Math.min(rawBuffer.length, 64)).toString('utf8');
      if (/^Content-Length:/i.test(preview.trimStart())) {
        framingMode = 'lsp';
        const sepIdx = rawBuffer.indexOf('\r\n\r\n');
        const lfIdx = sepIdx < 0 ? rawBuffer.indexOf('\n\n') : -1;
        const headerEnd = sepIdx >= 0 ? sepIdx : lfIdx;
        const sepLen = sepIdx >= 0 ? 4 : 2;
        if (headerEnd < 0) {
          if (rawBuffer.length > MAX_HEADER_BYTES) rawBuffer = Buffer.alloc(0);
          return;
        }
        if (headerEnd > MAX_HEADER_BYTES) {
          rawBuffer = rawBuffer.subarray(headerEnd + sepLen);
          continue;
        }
        const headerStr = rawBuffer.subarray(0, headerEnd).toString('utf8');
        const lenMatch = headerStr.match(/Content-Length:\s*(\d+)/i);
        if (!lenMatch) {
          rawBuffer = rawBuffer.subarray(headerEnd + sepLen);
          continue;
        }
        const contentLen = Number(lenMatch[1]);
        if (!Number.isSafeInteger(contentLen) || contentLen < 0 || contentLen > MAX_BODY_BYTES) {
          rawBuffer = Buffer.alloc(0);
          return;
        }
        const total = headerEnd + sepLen + contentLen;
        if (rawBuffer.length < total) return;
        const bodyStr = rawBuffer.subarray(headerEnd + sepLen, total).toString('utf8');
        rawBuffer = rawBuffer.subarray(total);
        try {
          dispatch(JSON.parse(bodyStr), 'lsp');
        } catch {
          // Ignore malformed frame
        }
        continue;
      }

      const nlIdx = rawBuffer.indexOf(0x0a);
      if (nlIdx < 0) {
        if (rawBuffer.length > MAX_BODY_BYTES) rawBuffer = Buffer.alloc(0);
        return;
      }
      if (nlIdx > MAX_BODY_BYTES) {
        rawBuffer = rawBuffer.subarray(nlIdx + 1);
        continue;
      }
      const lineStr = rawBuffer.subarray(0, nlIdx).toString('utf8').trim();
      rawBuffer = rawBuffer.subarray(nlIdx + 1);
      if (!lineStr) continue;
      try {
        dispatch(JSON.parse(lineStr), framingMode);
      } catch {
        // Ignore non-JSON line
      }
    }
  };

  const exitOnSignal = () => process.exit(0);
  const onStdinClose = () => {
    if (stdinClosed) return;
    stdinClosed = true;
    if (inflightCount === 0) {
      process.exit(0);
      return;
    }
    drainTimer = setTimeout(() => process.exit(0), 5000);
    drainTimer.unref?.();
  };
  process.stdin.on('data', (chunk) => {
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(String(chunk), 'utf8');
    rawBuffer = rawBuffer.length === 0 ? buf : Buffer.concat([rawBuffer, buf]);
    drainBuffer();
  });
  process.stdin.on('end', onStdinClose);
  process.stdin.on('close', onStdinClose);
  process.on('SIGTERM', exitOnSignal);
  process.on('SIGINT', exitOnSignal);
  process.stdin.resume();
}

const isMain = (() => {
  if (!process.argv[1]) return false;
  if (import.meta.url === pathToFileURL(process.argv[1]).href) return true;
  try {
    return import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href;
  } catch {
    return false;
  }
})();
if (isMain) {
  startStdioBridge();
}
