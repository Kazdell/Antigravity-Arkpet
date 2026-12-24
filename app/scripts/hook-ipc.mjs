/**
 * Zero-dependency IPC, atomic file storage, and process-lifecycle helpers for hook-bridge.mjs.
 */
import { spawn } from 'node:child_process';
import {
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  renameSync,
  statSync,
  unlinkSync,
  writeFileSync,
} from 'node:fs';
import { createConnection } from 'node:net';
import { homedir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const THIS_DIR = dirname(fileURLToPath(import.meta.url));
export const PLUGIN_ROOT = resolve(THIS_DIR, '..');
export const DATA_DIR = join(homedir(), '.gemini', 'antigravity-pet-monitor');
export const APPROVALS_DIR = join(DATA_DIR, 'approvals');
export const APPROVAL_READY_PATH = join(APPROVALS_DIR, '.ready');
export const IPC_INFO_PATH = join(DATA_DIR, 'ipc.json');
export const STATE_PATH = join(DATA_DIR, 'hook-state.json');
export const SETTINGS_PATH = join(DATA_DIR, 'settings.json');
export const ALWAYS_ALLOW_PATH = join(DATA_DIR, 'always-allow.json');
export const DESKTOP_PID_PATH = join(DATA_DIR, 'desktop-pet.pid');

export const APPROVAL_WAIT_MS = 55_000;
export const APPROVAL_POLL_MS = 80;

export function readJsonSafe(filePath) {
  try {
    return JSON.parse(readFileSync(filePath, 'utf8'));
  } catch {
    return {};
  }
}

export function sleepSync(ms) {
  try {
    Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
  } catch {
    const end = Date.now() + ms;
    while (Date.now() < end) { /* busy fallback */ }
  }
}

export function writeAtomic(filePath, data) {
  const payload = JSON.stringify(data);
  const tmp = `${filePath}.${process.pid}.${Date.now()}.tmp`;
  try {
    mkdirSync(dirname(filePath), { recursive: true });
    writeFileSync(tmp, payload, 'utf8');
    for (let attempt = 0; attempt < 5; attempt++) {
      try {
        renameSync(tmp, filePath);
        return true;
      } catch (err) {
        if (attempt === 4) throw err;
        sleepSync(12 + attempt * 5);
      }
    }
    return true;
  } catch {
    unlinkSafe(tmp);
    // Never let storage IO break an agent hook
    return false;
  }
}

export function unlinkSafe(filePath) {
  try {
    if (existsSync(filePath)) unlinkSync(filePath);
  } catch {
    // Best-effort cleanup
  }
}

export function isPidAlive(pid) {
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
    if (!existsSync(IPC_INFO_PATH)) return null;
    const parsed = JSON.parse(readFileSync(IPC_INFO_PATH, 'utf8'));
    if (!parsed || !parsed.port || !parsed.token || !isPidAlive(parsed.pid)) return null;
    return parsed;
  } catch {
    return null;
  }
}

export function pushHookEventOverIpc(hookState) {
  return new Promise((resolveDone) => {
    const info = readIpcInfo();
    if (!info) {
      resolveDone(false);
      return;
    }
    let settled = false;
    const done = (ok) => {
      if (settled) return;
      settled = true;
      try { sock.destroy(); } catch { /* Best-effort close */ }
      resolveDone(ok);
    };
    const sock = createConnection({ host: '127.0.0.1', port: Number(info.port) });
    sock.setTimeout(60);
    sock.on('connect', () => {
      try {
        sock.write(`${JSON.stringify({ token: info.token, type: 'hook_event', hook: hookState })}\n`);
      } catch {
        done(false);
      }
    });
    sock.on('data', () => done(true));
    sock.on('timeout', () => done(false));
    sock.on('error', () => done(false));
    sock.on('close', () => done(false));
  });
}

export function getApprovalReadyPid() {
  const ipc = readIpcInfo();
  if (ipc?.pid) return Number(ipc.pid);
  try {
    if (!existsSync(APPROVAL_READY_PATH)) return 0;
    const pid = Number(readFileSync(APPROVAL_READY_PATH, 'utf8').trim());
    return Number.isInteger(pid) && isPidAlive(pid) ? pid : 0;
  } catch {
    return 0;
  }
}

export function resolveRustPetExe() {
  if (process.platform !== 'win32') return null;
  const candidates = [
    process.env.RUST_PET_EXE,
    join(PLUGIN_ROOT, '..', 'rust-pet', 'target', 'release', 'rust-pet.exe'),
    'D:\\DesktopPet\\rust-pet\\target\\release\\rust-pet.exe',
  ].filter(Boolean);
  for (const c of candidates) {
    if (existsSync(c)) return c;
  }
  return null;
}

export function getAliveDesktopPid() {
  try {
    if (existsSync(DESKTOP_PID_PATH)) {
      const pid = Number(readFileSync(DESKTOP_PID_PATH, 'utf8').trim());
      if (Number.isInteger(pid) && isPidAlive(pid)) return pid;
    }
  } catch {
    // Ignore stale pid
  }
  const ipc = readJsonSafe(IPC_INFO_PATH);
  const ipcPid = Number(ipc?.pid);
  return Number.isInteger(ipcPid) && isPidAlive(ipcPid) ? ipcPid : 0;
}

export function ensureDesktopPetStarted() {
  try {
    const cfg = readJsonSafe(SETTINGS_PATH);
    if (cfg.autoStartDesktop === false || cfg.desktopEnabled === false) return;
    if (getAliveDesktopPid()) return;
    const rustExe = resolveRustPetExe();
    if (!rustExe) return;
    const child = spawn(rustExe, [], {
      cwd: dirname(rustExe),
      detached: true,
      stdio: 'ignore',
      windowsHide: true,
    });
    child.unref();
  } catch {
    // Never block hooks if desktop launch fails
  }
}

export function pruneStaleApprovalFiles(now) {
  try {
    if (!existsSync(APPROVALS_DIR)) return;
    for (const name of readdirSync(APPROVALS_DIR)) {
      if (!name.endsWith('.json')) continue;
      const full = join(APPROVALS_DIR, name);
      try {
        const st = statSync(full);
        if (now - st.mtimeMs > 180_000) unlinkSafe(full);
      } catch {
        // Ignore race
      }
    }
  } catch {
    // Ignore cleanup errors
  }
}

export function waitForPetApprovalIpc(reqPayload, info) {
  return new Promise((resolveDecision) => {
    let settled = false;
    let connected = false;
    let buf = '';

    const finish = (obj) => {
      if (settled) return;
      settled = true;
      try { sock.destroy(); } catch { /* Ignore socket teardown race */ }
      resolveDecision(obj);
    };

    const sock = createConnection({ host: '127.0.0.1', port: Number(info.port) });
    sock.setTimeout(APPROVAL_WAIT_MS);

    sock.on('connect', () => {
      connected = true;
      try {
        sock.write(`${JSON.stringify({ token: info.token, type: 'approval_request', req: reqPayload })}\n`);
      } catch {
        finish(null);
      }
    });

    sock.on('data', (chunk) => {
      buf += chunk.toString('utf8');
      const nl = buf.indexOf('\n');
      if (nl < 0) return;
      try {
        const res = JSON.parse(buf.slice(0, nl));
        const dec = String(res?.decision || '').toLowerCase();
        if (dec === 'allow' || dec === 'allow_always' || dec === 'deny' || dec === 'ask') {
          finish({
            decision: dec === 'allow_always' ? 'allow' : dec,
            persistAlwaysAllow: dec === 'allow_always',
            reason: res?.reason ? String(res.reason) : '',
            deferredToApp: dec === 'ask',
          });
          return;
        }
      } catch {
        // Malformed reply -> fall back safely
      }
      finish({ decision: 'ask', reason: 'Invalid IPC response.', deferredToApp: true });
    });

    sock.on('timeout', () => {
      finish({ decision: 'ask', reason: 'Timed out waiting for Desktop Pet approval.', deferredToApp: true });
    });

    sock.on('error', () => {
      // If we never connected, return null so caller falls back cleanly to file IPC
      finish(connected ? { decision: 'ask', reason: 'Desktop Pet closed before decision.', deferredToApp: true } : null);
    });

    sock.on('close', () => {
      finish(connected ? { decision: 'ask', reason: 'Desktop Pet closed before decision.', deferredToApp: true } : null);
    });
  });
}

export async function waitForPetApproval(reqPayload, desktopPid) {
  const ipc = readIpcInfo();
  if (ipc) {
    const ipcRes = await waitForPetApprovalIpc(reqPayload, ipc);
    if (ipcRes) return ipcRes;
  }
  return waitForPetApprovalFile(reqPayload, desktopPid);
}

export function waitForPetApprovalFile(reqPayload, desktopPid) {
  return new Promise((resolveDecision) => {
    const reqPath = join(APPROVALS_DIR, `req-${reqPayload.id}.json`);
    const resPath = join(APPROVALS_DIR, `res-${reqPayload.id}.json`);
    if (!writeAtomic(reqPath, reqPayload)) {
      resolveDecision({ decision: 'ask', reason: 'Failed to persist approval request.', deferredToApp: true });
      return;
    }

    const deadline = Date.now() + APPROVAL_WAIT_MS;
    let ticks = 0;

    const finish = (decisionObj) => {
      unlinkSafe(reqPath);
      unlinkSafe(resPath);
      resolveDecision(decisionObj);
    };

    const poll = () => {
      ticks += 1;
      if (existsSync(resPath)) {
        const res = readJsonSafe(resPath);
        const dec = String(res?.decision || '').toLowerCase();
        if (dec === 'allow' || dec === 'allow_always' || dec === 'deny' || dec === 'ask') {
          finish({
            decision: dec === 'allow_always' ? 'allow' : dec,
            persistAlwaysAllow: dec === 'allow_always',
            reason: res?.reason ? String(res.reason) : '',
            deferredToApp: dec === 'ask',
          });
          return;
        }
      }

      if (Date.now() >= deadline) {
        finish({
          decision: 'ask',
          reason: 'Timed out waiting for Desktop Pet approval.',
          deferredToApp: true,
        });
        return;
      }

      // Check Desktop Pet liveness every ~800ms so we never hang if user closes Pet
      if (ticks % 10 === 0 && !isPidAlive(desktopPid)) {
        finish({
          decision: 'ask',
          reason: 'Desktop Pet closed before decision.',
          deferredToApp: true,
        });
        return;
      }

      setTimeout(poll, APPROVAL_POLL_MS);
    };

    setTimeout(poll, APPROVAL_POLL_MS);
  });
}
