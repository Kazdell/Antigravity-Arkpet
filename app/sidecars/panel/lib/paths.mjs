import { existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const THIS_DIR = dirname(fileURLToPath(import.meta.url));
const PANEL_DIR = resolve(THIS_DIR, '..');
export const PLUGIN_ROOT = resolve(PANEL_DIR, '..', '..');
export const GEMINI_CHAN_DIR = join(PLUGIN_ROOT, 'assets', 'gemini-chan');

export const DATA_DIR = join(homedir(), '.gemini', 'antigravity-pet-monitor');
export const SETTINGS_PATH = join(DATA_DIR, 'settings.json');
export const HOOK_STATE_PATH = join(DATA_DIR, 'hook-state.json');
export const SNAPSHOT_PATH = join(DATA_DIR, 'snapshot.json');
export const DESKTOP_PID_PATH = join(DATA_DIR, 'desktop-pet.pid');
export const BRAIN_DIR = join(homedir(), '.gemini', 'antigravity', 'brain');

export const DEFAULT_SETTINGS = Object.freeze({
  petId: 'gemini-chan',
  language: 'vi',
  autoMode: true,
  pinnedAction: null,
  pinnedQuotaId: 'gemini-5h',
  pinnedConversationId: '',
  showBubble: true,
  staticIdle: false,
  desktopEnabled: true,
  autoStartDesktop: true,
  windowsStartup: false,
  wakeAntigravityOnChat: true,
  globalHotkey: 'Alt+Space',
  autoHideFullscreen: true,
  ghostMode: false,
  snapToTaskbar: false,
  freeRoam: true,
  windowPhysics: true,
  multiMonitor: true,
  autoDim: false,
  showShadow: true,
  showStatusGlow: true,
  swarmCompanions: true,
  companionPets: [],
  hideMetricsOffline: true,
  soundAlert: true,
  showHoverDock: true,
  showSwarmRadar: true,
  alwaysOnTop: true,
  livingIdle: true,
  petApprovalMode: 'auto',
  petWaitingAlert: true,
  showDesktopQuotaRing: true,
  showDesktopCtxRing: true,
  showDesktopCacheRing: true,
  showDesktopHudBar: true,
  desktopSize: 160,
  petCount: 0,
  favoritePets: ['gemini-chan'],
  petsDir: '',
  currency: 'USD',
});

export function resolvePetsDir(customDir = '') {
  const candidates = [
    customDir,
    process.env.ANTIGRAVITY_PETS_DIR || '',
    join(PLUGIN_ROOT, 'pets'),
    join(homedir(), 'Downloads', 'awesome-antigravity-pet', 'pets'),
    join(homedir(), 'awesome-antigravity-pet', 'pets'),
  ].filter(Boolean);

  for (const dir of candidates) {
    try {
      if (existsSync(dir)) return resolve(dir);
    } catch {
      // Skip inaccessible candidate
    }
  }
  return candidates[candidates.length - 1] || join(homedir(), 'Downloads', 'awesome-antigravity-pet', 'pets');
}

export function resolvePricingCatalogPath() {
  const candidates = [
    join(PLUGIN_ROOT, 'pricing-catalog.json'),
    join(homedir(), '.gemini', 'config', 'plugins', 'usage-monitor', 'pricing-catalog.json'),
  ];
  for (const candidate of candidates) {
    if (existsSync(candidate)) return candidate;
  }
  return '';
}

export function readJsonSafe(filePath, fallback = null) {
  try {
    if (!existsSync(filePath)) return fallback;
    return JSON.parse(readFileSync(filePath, 'utf8'));
  } catch {
    return fallback;
  }
}

export function writeJsonAtomic(filePath, data) {
  const tmp = `${filePath}.${process.pid}.${Date.now()}.tmp`;
  try {
    mkdirSync(dirname(filePath), { recursive: true });
    writeFileSync(tmp, JSON.stringify(data, null, 2), 'utf8');
    renameSync(tmp, filePath);
    return true;
  } catch {
    try {
      rmSync(tmp, { force: true });
    } catch {}
    return false;
  }
}
