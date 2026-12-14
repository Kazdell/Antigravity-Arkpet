/**
 * Lightweight Event-Driven IPC client for Node.js Sidecar -> Standalone Pet Companion.
 * Zero external dependencies (`node:net` only); fails fast (<120ms) if Companion is not running.
 */
import { existsSync, readFileSync, statSync } from 'node:fs';
import { createConnection } from 'node:net';
import { join } from 'node:path';
import { DATA_DIR } from './paths.mjs';

const IPC_INFO_PATH = join(DATA_DIR, 'ipc.json');

let cachedInfo = null;
let cachedMtime = 0;
let deadMtime = 0;

function isPidAlive(pid) {
  if (!pid || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

export function readIpcInfo() {
  try {
    if (!existsSync(IPC_INFO_PATH)) {
      cachedInfo = null;
      cachedMtime = 0;
      deadMtime = 0;
      return null;
    }
    const mtime = statSync(IPC_INFO_PATH).mtimeMs;
    if (mtime === deadMtime) return null;
    if (cachedInfo && mtime === cachedMtime) {
      if (isPidAlive(cachedInfo.pid)) return cachedInfo;
      cachedInfo = null;
      deadMtime = mtime;
      return null;
    }
    const parsed = JSON.parse(readFileSync(IPC_INFO_PATH, 'utf8'));
    if (!parsed || !parsed.port || !parsed.token || !isPidAlive(parsed.pid)) {
      cachedInfo = null;
      cachedMtime = 0;
      deadMtime = mtime;
      return null;
    }
    cachedInfo = parsed;
    cachedMtime = mtime;
    deadMtime = 0;
    return parsed;
  } catch {
    return null;
  }
}

function sendIpcMessage(payload, timeoutMs = 150) {
  return new Promise((resolve) => {
    const info = readIpcInfo();
    if (!info) {
      resolve(null);
      return;
    }

    let settled = false;
    const done = (val) => {
      if (settled) return;
      settled = true;
      try {
        sock.destroy();
      } catch {
        // Ignore teardown race
      }
      resolve(val);
    };

    const sock = createConnection({ host: '127.0.0.1', port: Number(info.port) });
    sock.setTimeout(timeoutMs);

    let buf = '';
    sock.on('connect', () => {
      try {
        sock.write(`${JSON.stringify({ ...payload, token: info.token })}\n`);
      } catch {
        done(null);
      }
    });
    sock.on('data', (chunk) => {
      buf += chunk.toString('utf8');
      const nl = buf.indexOf('\n');
      if (nl >= 0) {
        try {
          done(JSON.parse(buf.slice(0, nl)));
        } catch {
          done(null);
        }
      }
    });
    sock.on('timeout', () => done(null));
    sock.on('error', () => done(null));
    sock.on('close', () => done(null));
  });
}

export function pushSnapshotOverIpc(snapshot) {
  if (!snapshot) return;
  void sendIpcMessage({ type: 'snapshot_push', snapshot }, 180);
}

export async function sendCompanionCommand(action) {
  const res = await sendIpcMessage({ type: 'command', action }, 250);
  return Boolean(res?.ok);
}

export function getIpcStatus() {
  const info = readIpcInfo();
  if (!info) return { connected: false, port: null, pid: null };
  return { connected: true, port: Number(info.port), pid: Number(info.pid) };
}
