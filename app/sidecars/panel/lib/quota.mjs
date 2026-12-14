import { execFile } from 'node:child_process';
import { accessSync, constants, statSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, isAbsolute, join, parse } from 'node:path';

const CHILD_ENV_KEYS = new Set([
  'HOME', 'USER', 'LOGNAME', 'USERPROFILE', 'USERNAME', 'HOMEDRIVE', 'HOMEPATH',
  'APPDATA', 'LOCALAPPDATA', 'SYSTEMROOT', 'WINDIR', 'PROGRAMDATA',
  'TMPDIR', 'TMP', 'TEMP',
  'XDG_CONFIG_HOME', 'XDG_DATA_HOME', 'XDG_CACHE_HOME', 'XDG_STATE_HOME',
  'LANG', 'LANGUAGE', 'LC_ALL', 'TZ',
  'HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'NO_PROXY',
  'http_proxy', 'https_proxy', 'all_proxy', 'no_proxy', 'SSL_CERT_FILE', 'SSL_CERT_DIR',
]);

function isAbsPath(p) {
  return typeof p === 'string' && isAbsolute(p) && (process.platform !== 'win32' || parse(p).root.length > 1);
}

function splitAbsPath(raw, sep) {
  return String(raw || '')
    .split(sep)
    .map((d) => d.trim().replace(/^"+|"+$/g, ''))
    .filter(isAbsPath);
}

function resolveAgyExecutable() {
  const win = process.platform === 'win32';
  const binName = win ? 'agy.exe' : 'agy';
  const sep = win ? ';' : ':';
  const home = homedir();
  const defaults = win
    ? [
        isAbsPath(process.env.LOCALAPPDATA) && join(process.env.LOCALAPPDATA, 'agy', 'bin'),
        isAbsPath(home) && join(home, 'AppData', 'Local', 'agy', 'bin'),
      ].filter(Boolean)
    : [join(home, '.local', 'bin'), '/opt/homebrew/bin', '/usr/local/bin'];
  const pathDirs = splitAbsPath(process.env.PATH ?? process.env.Path ?? '', sep);

  for (const dir of new Set([...defaults, ...pathDirs])) {
    const candidate = join(dir, binName);
    try {
      if (statSync(candidate).isFile()) {
        accessSync(candidate, win ? constants.F_OK : constants.X_OK);
        return candidate;
      }
    } catch {
      // Try next location
    }
  }
  return '';
}

function execWithDeadline(command, args, { env, timeout = 15_000, maxBuffer = 512 * 1024 } = {}) {
  return new Promise((resolve, reject) => {
    let expired = false;
    let forceTimer;
    const child = execFile(command, args, { env, maxBuffer, windowsHide: true }, (err, stdout, stderr) => {
      clearTimeout(timer);
      clearTimeout(forceTimer);
      if (expired) reject(new Error('agy usage timed out'));
      else if (err) reject(Object.assign(err, { stderr }));
      else resolve({ stdout: String(stdout || '') });
    });
    const timer = setTimeout(() => {
      expired = true;
      try { child.kill('SIGTERM'); } catch { /* Process may have exited before SIGTERM */ }
      forceTimer = setTimeout(() => {
        try { child.kill('SIGKILL'); } catch { /* Process already terminated */ }
        reject(new Error('agy usage timed out'));
      }, 300);
    }, timeout);
  });
}

function formatCountdown(isoTime, now = Date.now(), lang = 'vi') {
  if (!isoTime) return '';
  const ts = Date.parse(isoTime);
  if (!Number.isFinite(ts)) return '';
  const diffMs = ts - now;
  if (diffMs <= 0) return lang === 'zh' ? '即将重置' : lang === 'vi' ? 'sắp reset' : 'soon';
  const totalMin = Math.floor(diffMs / 60_000);
  const days = Math.floor(totalMin / 1440);
  const hours = Math.floor((totalMin % 1440) / 60);
  const mins = totalMin % 60;
  if (days > 0) return `${days}d ${hours}h`;
  if (hours > 0) return `${hours}h ${mins}m`;
  return `${Math.max(1, mins)}m`;
}

export function unavailableQuota(error = null, updatedAt = 0) {
  return {
    available: false,
    error,
    updatedAt,
    groups: [],
    pools: {},
    lowestActiveFraction: null,
    lowQuota: false,
  };
}

function parseAgyUsageJson(raw, now = Date.now()) {
  const groupsRaw = raw?.command?.data?.groups;
  if (!Array.isArray(groupsRaw) || groupsRaw.length === 0) {
    return unavailableQuota(
      raw?.status === 'SUCCESS' ? 'No quota groups returned' : String(raw?.error || 'Unavailable'),
      now
    );
  }

  const pools = {};
  let lowestActiveFraction = null;

  const groups = groupsRaw.map((group) => {
    const groupName = String(group.name || 'Models');
    const groupDesc = String(group.description || '');
    const buckets = (Array.isArray(group.buckets) ? group.buckets : []).map((b) => {
      const id = String(b.id || `${groupName}-${b.window || 'pool'}`).toLowerCase();
      const disabled = Boolean(b.disabled);
      const frac = typeof b.remaining_fraction === 'number' && Number.isFinite(b.remaining_fraction)
        ? Math.max(0, Math.min(1, b.remaining_fraction))
        : null;
      const percent = disabled ? null : frac !== null ? Math.round(frac * 100) : null;
      const windowLabel = b.window === '5h' ? '5h' : b.window === 'weekly' ? '7d' : String(b.window || '');
      const item = {
        id,
        groupName,
        name: String(b.name || windowLabel),
        window: windowLabel,
        description: String(b.description || ''),
        disabled,
        fraction: disabled ? null : frac,
        percent,
        resetTime: b.reset_time || null,
      };
      pools[id] = item;
      if (!disabled && frac !== null) {
        if (lowestActiveFraction === null || frac < lowestActiveFraction) {
          lowestActiveFraction = frac;
        }
      }
      return item;
    });

    return {
      name: groupName,
      description: groupDesc,
      buckets,
    };
  });

  return {
    available: true,
    error: null,
    updatedAt: now,
    groups,
    pools,
    lowestActiveFraction,
    lowQuota: lowestActiveFraction !== null && lowestActiveFraction < 0.25,
  };
}

export async function fetchQuota() {
  const now = Date.now();
  const exe = resolveAgyExecutable();
  if (!exe) return unavailableQuota('agy CLI not found', now);

  const win = process.platform === 'win32';
  const sep = win ? ';' : ':';
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([k]) => CHILD_ENV_KEYS.has(win ? k.toUpperCase() : k))
  );
  const pathDirs = splitAbsPath(process.env.PATH ?? process.env.Path ?? '', sep);
  const exeDir = dirname(exe);
  if (!pathDirs.includes(exeDir)) pathDirs.unshift(exeDir);
  env.PATH = pathDirs.join(sep);

  try {
    const { stdout } = await execWithDeadline(exe, ['usage', '--json'], { env, timeout: 15_000 });
    return parseAgyUsageJson(JSON.parse(stdout), Date.now());
  } catch (err) {
    return unavailableQuota(String(err?.message || 'Failed to run agy usage --json'), Date.now());
  }
}

export function enrichQuotaForView(quota, now = Date.now(), lang = 'vi') {
  if (!quota || !quota.available) {
    return unavailableQuota(quota?.error || null, quota?.updatedAt || 0);
  }
  const pools = {};
  const groups = quota.groups.map((g) => ({
    ...g,
    buckets: g.buckets.map((b) => {
      const enriched = {
        ...b,
        countdown: formatCountdown(b.resetTime, now, lang),
      };
      pools[b.id] = enriched;
      return enriched;
    }),
  }));
  return {
    ...quota,
    groups,
    pools,
  };
}
