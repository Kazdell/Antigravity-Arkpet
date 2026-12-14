import { spawn } from 'node:child_process';
import { existsSync, readFileSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { readIpcInfo, sendCompanionCommand } from './ipc-client.mjs';
import { DESKTOP_PID_PATH, PLUGIN_ROOT } from './paths.mjs';

function readSavedPid() {
  try {
    if (!existsSync(DESKTOP_PID_PATH)) return null;
    const n = Number(readFileSync(DESKTOP_PID_PATH, 'utf8').trim());
    return Number.isInteger(n) && n > 0 ? n : null;
  } catch {
    return null;
  }
}

function isProcessAlive(pid) {
  if (!pid || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

export function getDesktopStatus() {
  const savedPid = readSavedPid();
  const savedAlive = isProcessAlive(savedPid);
  if (!savedAlive && savedPid) {
    try { rmSync(DESKTOP_PID_PATH, { force: true }); } catch { /* Ignore cleanup failure if already removed */ }
  }
  if (savedAlive) {
    return { running: true, pid: savedPid };
  }
  const ipc = readIpcInfo();
  if (ipc?.pid && isProcessAlive(Number(ipc.pid))) {
    return { running: true, pid: Number(ipc.pid) };
  }
  return { running: false, pid: null };
}

function resolveRustPetExe() {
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

export function startDesktopPet() {
  const status = getDesktopStatus();
  if (status.running) {
    void sendCompanionCommand('show');
    return { ok: true, running: true, pid: status.pid };
  }

  const rustExe = resolveRustPetExe();
  if (!rustExe) {
    return { ok: false, running: false, error: 'rust-pet.exe not found (build D:\\DesktopPet\\rust-pet first)' };
  }
  try {
    const child = spawn(rustExe, [], {
      cwd: 'D:\\DesktopPet\\rust-pet',
      detached: true,
      stdio: 'ignore',
      windowsHide: true,
    });
    child.unref();
    return { ok: true, running: true, pid: child.pid || null, engine: 'rust' };
  } catch (err) {
    return { ok: false, running: false, error: String(err?.message || 'Failed to launch rust-pet.exe') };
  }
}

export async function stopDesktopPet() {
  const pid = readSavedPid() || (readIpcInfo()?.pid ? Number(readIpcInfo().pid) : null);
  if (pid && isProcessAlive(pid)) {
    const graceOk = await sendCompanionCommand('quit');
    if (graceOk) {
      await new Promise((r) => setTimeout(r, 140));
    }
    if (isProcessAlive(pid)) {
      try {
        process.kill(pid);
      } catch {
        // Ignore already exited
      }
    }
  }
  try { rmSync(DESKTOP_PID_PATH, { force: true }); } catch { /* Ignore cleanup failure if already removed */ }
  return { ok: true, running: false, pid: null };
}
