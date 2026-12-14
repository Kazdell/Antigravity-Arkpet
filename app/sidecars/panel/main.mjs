import { execFile } from 'node:child_process';
import { existsSync, readFileSync, statSync, watchFile } from 'node:fs';
import { basename, extname, join, resolve, sep } from 'node:path';
import { Response, SidecarApp } from 'sidecar_sdk';
import { ACTION_TO_WEBM, resolveActivity, resolveBubble, resolveClickReaction } from './lib/activity.mjs';
import {
  ARK_BAKED_DIR,
  ARK_CACHE_DIR,
  ensureArkAssetsDownloaded,
  getArkThumbPath,
  importCustomSpineFolder,
  loadArkModelsCatalog,
  safeArkKey,
  saveArkThumb,
  toPublicArkGroup,
  toPublicArkPet,
  triggerArkDesktopBake,
} from './lib/ark-models.mjs';
import { getPetLocalizedName, loadPetCatalog, toPublicPet } from './lib/catalog.mjs';
import { getDesktopStatus, startDesktopPet, stopDesktopPet } from './lib/desktop.mjs';
import { I18N_KEYS, getAllLocales, normalizeLang, t } from './lib/i18n.mjs';
import { getIpcStatus, pushSnapshotOverIpc, sendCompanionCommand } from './lib/ipc-client.mjs';
import {
  DEFAULT_SETTINGS,
  GEMINI_CHAN_DIR,
  HOOK_STATE_PATH,
  PLUGIN_ROOT,
  SETTINGS_PATH,
  SNAPSHOT_PATH,
  readJsonSafe,
  resolvePetsDir,
  writeJsonAtomic,
} from './lib/paths.mjs';
import { enrichQuotaForView, fetchQuota, unavailableQuota } from './lib/quota.mjs';
import { collectTelemetry } from './lib/telemetry.mjs';

const MIME = Object.freeze({
  '.html': 'text/html; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.js': 'application/javascript; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.webp': 'image/webp',
  '.webm': 'video/webm',
});
const NO_STORE = Object.freeze({ 'Cache-Control': 'no-store, no-cache, must-revalidate' });
const IMMUTABLE_ASSET = Object.freeze({ 'Cache-Control': 'public, max-age=3600' });
const SNAPSHOT_MAX_STALE_MS = 10_000;

let settings = { ...DEFAULT_SETTINGS, ...(readJsonSafe(SETTINGS_PATH, {}) || {}) };
settings.language = normalizeLang(settings.language);
const catalog = loadPetCatalog(resolvePetsDir(settings.petsDir), GEMINI_CHAN_DIR);
let arkCatalog = loadArkModelsCatalog();

function pickFolderDialogWindows() {
  if (process.platform !== 'win32') return Promise.resolve('');
  const psScript = [
    'Add-Type -AssemblyName System.Windows.Forms',
    '$f = New-Object System.Windows.Forms.FolderBrowserDialog',
    '$f.Description = "Select a Spine 3.8 model folder (.atlas + .skel/.json + .png)"',
    '$f.ShowNewFolderButton = $false',
    'if ($f.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { Write-Output $f.SelectedPath }',
  ].join('; ');
  return new Promise((res) => {
    execFile(
      'powershell.exe',
      ['-NoProfile', '-STA', '-Command', psScript],
      { windowsHide: true, timeout: 120_000 },
      (err, stdout) => {
        if (err) return res('');
        res(String(stdout || '').trim());
      }
    );
  });
}

function findAnyPet(petId) {
  return catalog.byId.get(petId) || arkCatalog.byId.get(petId) || null;
}

function toPublicAnyPet(pet, lang) {
  if (!pet) return null;
  return pet.kind === 'spine' ? toPublicArkPet(pet, lang) : toPublicPet(pet, lang);
}

if (!findAnyPet(settings.petId) && catalog.items.length > 0) {
  settings.petId = catalog.items[0].id;
}

let quotaState = unavailableQuota();
let quotaInFlight = null;
let manualBubble = null;
let oneShotAction = null;
let lastStopId = readJsonSafe(HOOK_STATE_PATH, {})?.lastStopId || '';
let lastSnapshotSignature = '';
let lastSnapshotWriteAt = 0;

function saveSettings(patch) {
  settings = { ...settings, ...patch };
  if (patch.language) settings.language = normalizeLang(settings.language);
  writeJsonAtomic(SETTINGS_PATH, settings);
}

async function refreshQuota(force = false) {
  const now = Date.now();
  if (quotaInFlight) return quotaInFlight;
  if (!force && quotaState.available && now - quotaState.updatedAt < 45_000) {
    return quotaState;
  }
  quotaInFlight = fetchQuota()
    .then((next) => {
      if (next.available || !quotaState.available) {
        quotaState = next;
      } else {
        quotaState = { ...quotaState, error: next.error };
      }
      return quotaState;
    })
    .finally(() => {
      quotaInFlight = null;
      publishSnapshot(true);
    });
  return quotaInFlight;
}

function buildSnapshot(now = Date.now(), forceTelemetry = false) {
  const hook = readJsonSafe(HOOK_STATE_PATH, {}) || {};
  const lang = normalizeLang(settings.language);
  const quota = enrichQuotaForView(quotaState, now, lang);
  const telemetry = collectTelemetry(hook, now, forceTelemetry, settings.pinnedConversationId || '');
  const activePet = findAnyPet(settings.petId) || catalog.items[0] || null;
  const desktop = getDesktopStatus();

  const pinnedPool =
    quota.pools?.[settings.pinnedQuotaId] ||
    quota.pools?.['gemini-5h'] ||
    quota.pools?.['gemini-weekly'] ||
    Object.values(quota.pools || {})[0] ||
    null;

  // Only treat quota as low based on the actively tracked/pinned pool, never an unused 3rd-party pool at 0%
  const pinnedLowQuota = Boolean(
    pinnedPool &&
      !pinnedPool.disabled &&
      typeof pinnedPool.fraction === 'number' &&
      pinnedPool.fraction < 0.25
  );
  const scopedQuota = { ...quota, lowQuota: pinnedLowQuota };

  const activity = resolveActivity({ hook, quota: scopedQuota, telemetry, settings, oneShotAction, now });
  const bubble = resolveBubble({ manualBubble, settings, activity, hook, quota: scopedQuota, telemetry, now });

  const activeBakedDir =
    activePet?.kind === 'spine' && existsSync(join(activePet.bakedDir, 'idle.webp'))
      ? activePet.bakedDir
      : activePet?.desktopWebpDir || '';

  return {
    now,
    pet: toPublicAnyPet(activePet, lang),
    petKind: activePet?.kind || 'spritesheet',
    petSpritePath: activePet?.spritePath || '',
    petDesktopWebpDir: activeBakedDir,
    totalPets: catalog.items.length + arkCatalog.operatorGroups.length + arkCatalog.bossGroups.length,
    classicCount: catalog.items.length,
    arkOperatorGroupsCount: arkCatalog.operatorGroups.length,
    arkBossGroupsCount: arkCatalog.bossGroups.length,
    activity,
    bubble,
    petCount: settings.petCount || 0,
    quota: scopedQuota,
    pinnedQuota: pinnedPool,
    context: telemetry.context,
    speed: telemetry.speed,
    usage: telemetry.usage,
    activeConversationId: telemetry.activeConversationId,
    activeConversationTitle: telemetry.activeConversationTitle || '',
    lastAssistantPreview: telemetry.lastAssistantPreview || '',
    recentMessages: telemetry.recentMessages || [],
    recentConversations: telemetry.recentConversations || [],
    activeAgents: telemetry.activeAgents || [],
    analytics: telemetry.analytics || null,
    cwd: hook.cwd || '',
    hook: {
      event: hook.event || null,
      tool: hook.tool || '',
      target: hook.target || '',
      phase: hook.phase || '',
      updatedAt: hook.updatedAt || 0,
      hasError: Boolean(hook.hasError),
    },
    desktop,
    ipc: getIpcStatus(),
    settings: {
      petId: settings.petId,
      language: lang,
      autoMode: settings.autoMode,
      pinnedAction: settings.pinnedAction,
      pinnedQuotaId: settings.pinnedQuotaId,
      pinnedConversationId: settings.pinnedConversationId || '',
      showBubble: settings.showBubble,
      staticIdle: settings.staticIdle,
      desktopEnabled: desktop.running,
      autoStartDesktop: settings.autoStartDesktop !== false,
      windowsStartup: Boolean(settings.windowsStartup),
      wakeAntigravityOnChat: settings.wakeAntigravityOnChat !== false,
      globalHotkey: String(settings.globalHotkey || 'Alt+Space'),
      autoHideFullscreen: settings.autoHideFullscreen !== false,
      ghostMode: Boolean(settings.ghostMode),
      snapToTaskbar: Boolean(settings.snapToTaskbar),
      freeRoam: settings.freeRoam !== false,
      windowPhysics: settings.windowPhysics !== false,
      multiMonitor: settings.multiMonitor !== false,
      autoDim: Boolean(settings.autoDim),
      showShadow: settings.showShadow !== false,
      showStatusGlow: settings.showStatusGlow !== false,
      swarmCompanions: settings.swarmCompanions !== false,
      companionPets: Array.isArray(settings.companionPets) ? settings.companionPets : [],
      hideMetricsOffline: settings.hideMetricsOffline !== false,
      soundAlert: settings.soundAlert !== false,
      showHoverDock: settings.showHoverDock !== false,
      showSwarmRadar: settings.showSwarmRadar !== false,
      alwaysOnTop: settings.alwaysOnTop !== false,
      livingIdle: settings.livingIdle !== false,
      petApprovalMode: ['auto', 'risky', 'all', 'off'].includes(settings.petApprovalMode)
        ? settings.petApprovalMode
        : settings.petApprovalEnabled === false
          ? 'off'
          : 'auto',
      petWaitingAlert: settings.petWaitingAlert !== false,
      showDesktopQuotaRing: settings.showDesktopQuotaRing,
      showDesktopCtxRing: settings.showDesktopCtxRing,
      showDesktopCacheRing: settings.showDesktopCacheRing,
      showDesktopHudBar: settings.showDesktopHudBar,
      desktopSize: settings.desktopSize,
      currency: settings.currency,
      favoritePets: Array.isArray(settings.favoritePets) ? settings.favoritePets : [],
    },
  };
}

function snapshotSignature(snap) {
  return JSON.stringify([
    snap.pet?.id,
    snap.pet?.displayName,
    snap.activity?.action,
    snap.activity?.webmClip,
    snap.activity?.arkClip,
    snap.activity?.label,
    snap.bubble,
    snap.petCount,
    snap.pinnedQuota?.percent,
    snap.pinnedQuota?.countdown,
    snap.context?.used,
    snap.context?.cacheHitRate,
    snap.speed?.tokPerSec,
    snap.usage?.session?.turns,
    snap.activeConversationId,
    snap.lastAssistantPreview,
    snap.recentMessages,
    snap.desktop?.running,
    snap.settings,
  ]);
}

function publishSnapshot(forceWrite = false, forceTelemetry = false) {
  try {
    const now = Date.now();
    const snap = buildSnapshot(now, forceTelemetry);
    const sig = snapshotSignature(snap);
    if (forceWrite || sig !== lastSnapshotSignature || now - lastSnapshotWriteAt >= SNAPSHOT_MAX_STALE_MS) {
      writeJsonAtomic(SNAPSHOT_PATH, snap);
      pushSnapshotOverIpc(snap);
      lastSnapshotSignature = sig;
      lastSnapshotWriteAt = now;
    }
    return snap;
  } catch {
    return null;
  }
}

function staticRoute(relPath) {
  return () => {
    try {
      const fileUrl = new URL(relPath, import.meta.url);
      const ext = extname(relPath).toLowerCase();
      return new Response(readFileSync(fileUrl), {
        contentType: MIME[ext] || 'application/octet-stream',
        headers: NO_STORE,
      });
    } catch {
      return new Response('Not found', { status: 404, headers: NO_STORE });
    }
  };
}

function fileAssetRoute(filePath, contentType) {
  return () => {
    try {
      return new Response(readFileSync(filePath), {
        contentType,
        headers: IMMUTABLE_ASSET,
      });
    } catch {
      return new Response('Not found', { status: 404, headers: NO_STORE });
    }
  };
}

const app = new SidecarApp();

app.page('/', staticRoute('./index.html'));
app.api('/styles.css', staticRoute('./styles.css'), 'GET');
app.api('/app.js', staticRoute('./app.js'), 'GET');
app.api('/assets/spine/spine-webgl.js', fileAssetRoute(join(PLUGIN_ROOT, 'assets', 'spine', 'spine-webgl.js'), MIME['.js']), 'GET');

function serveArkDirFile(baseDir, data, req) {
  const url = new URL(req?.url || 'http://localhost/', 'http://localhost');
  const skey = safeArkKey(data?.key || url.searchParams.get('key') || '');
  const fname = basename(String(data?.file || url.searchParams.get('file') || ''));
  if (!skey || !fname || fname === '.' || fname === '..') {
    return new Response('Bad request', { status: 400, headers: NO_STORE });
  }
  const target = resolve(join(baseDir, skey, fname));
  const root = resolve(baseDir);
  if (!target.startsWith(root + sep) || !existsSync(target) || !statSync(target).isFile()) {
    return new Response('Not found', { status: 404, headers: NO_STORE });
  }
  const ext = extname(fname).toLowerCase();
  return new Response(readFileSync(target), {
    contentType: MIME[ext] || (ext === '.atlas' ? 'text/plain; charset=utf-8' : 'application/octet-stream'),
    headers: IMMUTABLE_ASSET,
  });
}

function findArkPetByKey(rawKey) {
  const k = String(rawKey || '').trim();
  if (!k) return null;
  const direct = arkCatalog.byId.get(k.startsWith('ark:') ? k : `ark:${k}`);
  if (direct) return direct;
  const sk = safeArkKey(k);
  for (const candidate of arkCatalog.byId.values()) {
    if (candidate.safeKey === sk) return candidate;
  }
  return null;
}

app.api('/api/ark/asset', (data, req) => serveArkDirFile(ARK_CACHE_DIR, data, req), 'GET');
app.api('/api/ark/baked', (data, req) => serveArkDirFile(ARK_BAKED_DIR, data, req), 'GET');
app.api(
  '/api/ark/thumb',
  (data, req) => {
    const url = new URL(req?.url || 'http://localhost/', 'http://localhost');
    const pet = findArkPetByKey(data?.key || url.searchParams.get('key') || '');
    const p = pet ? getArkThumbPath(pet) : '';
    if (!p || !existsSync(p)) {
      return new Response('Not found', { status: 404, headers: NO_STORE });
    }
    return new Response(readFileSync(p), {
      contentType: MIME['.png'],
      headers: IMMUTABLE_ASSET,
    });
  },
  'GET'
);
app.api(
  '/api/ark/prepare',
  async (data) => {
    const pet = findArkPetByKey(data?.petId || data?.key || '');
    if (!pet) {
      return new Response(JSON.stringify({ error: 'Unknown Ark pet' }), {
        status: 404,
        contentType: MIME['.json'],
        headers: NO_STORE,
      });
    }
    const dl = await ensureArkAssetsDownloaded(pet);
    if (!dl.ok) {
      return new Response(JSON.stringify({ error: dl.error || 'Download failed' }), {
        status: 502,
        contentType: MIME['.json'],
        headers: NO_STORE,
      });
    }
    return {
      ok: true,
      id: pet.id,
      arkKey: pet.arkKey,
      spineBaseUrl: pet.spineBaseUrl,
      atlasFile: pet.atlasFile,
      skelFile: pet.skelFile,
      pngFiles: pet.pngFiles,
    };
  },
  'POST'
);
app.api(
  '/api/ark/thumb',
  (data) => {
    const pet = findArkPetByKey(data?.key || data?.petId || '');
    const dataUrl = String(data?.dataUrl || '');
    const prefix = 'data:image/png;base64,';
    if (!pet || !dataUrl.startsWith(prefix) || dataUrl.length > 350_000) {
      return new Response(JSON.stringify({ error: 'Invalid thumbnail payload' }), {
        status: 400,
        contentType: MIME['.json'],
        headers: NO_STORE,
      });
    }
    const buf = Buffer.from(dataUrl.slice(prefix.length), 'base64');
    const saved = saveArkThumb(pet, buf);
    return { ok: saved };
  },
  'POST'
);

app.api(
  '/api/ark/import',
  async (data) => {
    let folderPath = String(data?.folderPath || '').trim();
    if (!folderPath) {
      folderPath = await pickFolderDialogWindows();
      if (!folderPath) {
        return { ok: false, cancelled: true };
      }
    }
    const res = importCustomSpineFolder(folderPath, String(data?.name || ''));
    if (!res.ok) {
      return new Response(JSON.stringify(res), {
        status: 400,
        contentType: MIME['.json'],
        headers: NO_STORE,
      });
    }
    arkCatalog = loadArkModelsCatalog();
    const pet = arkCatalog.byId.get(res.petId);
    if (pet) {
      triggerArkDesktopBake(pet, () => publishSnapshot(true));
      saveSettings({ petId: pet.id });
    }
    const lang = normalizeLang(settings.language);
    return {
      ok: true,
      petId: res.petId,
      name: res.name,
      catalog: {
        available: arkCatalog.available,
        totalOperators: arkCatalog.totalOperators,
        totalBosses: arkCatalog.totalBosses,
        operatorGroups: arkCatalog.operatorGroups.map((g) => toPublicArkGroup(g, lang)),
        bossGroups: arkCatalog.bossGroups.map((g) => toPublicArkGroup(g, lang)),
      },
      state: publishSnapshot(true),
    };
  },
  'POST'
);

app.api(
  '/api/ark/catalog',
  () => {
    const lang = normalizeLang(settings.language);
    return {
      available: arkCatalog.available,
      totalOperators: arkCatalog.totalOperators,
      totalBosses: arkCatalog.totalBosses,
      operatorGroups: arkCatalog.operatorGroups.map((g) => toPublicArkGroup(g, lang)),
      bossGroups: arkCatalog.bossGroups.map((g) => toPublicArkGroup(g, lang)),
    };
  },
  'GET'
);

// Shared i18n keys & 3-language bundles (vi / en / zh)
app.api(
  '/api/i18n',
  () => ({
    keys: I18N_KEYS,
    locales: getAllLocales(),
  }),
  'GET'
);

// Register exact asset routes for all discovered characters (spritesheets + Gemini-chan WebM clips)
for (const pet of catalog.items) {
  if (pet.spriteUrl && pet.spritePath) {
    app.api(pet.spriteUrl, fileAssetRoute(pet.spritePath, MIME[pet.spriteExt] || 'image/webp'), 'GET');
  }
  if (pet.kind === 'webm' && pet.videoFiles) {
    for (const [routeUrl, filePath] of Object.entries(pet.videoFiles)) {
      app.api(routeUrl, fileAssetRoute(filePath, MIME['.webm']), 'GET');
    }
  }
}

// Diff-aware GET: only writes snapshot.json when state actually changed (prevents SSD write storm)
app.api('/api/state', () => publishSnapshot(false) || buildSnapshot(), 'GET');

app.api(
  '/api/pets',
  () => {
    const lang = normalizeLang(settings.language);
    return {
      total: catalog.items.length,
      petsDir: catalog.petsDir,
      pets: catalog.items.map((p) => toPublicPet(p, lang)),
    };
  },
  'GET'
);

app.api(
  '/api/pet/select',
  async (data) => {
    const petId = String(data?.petId || '').trim();
    const pet = findAnyPet(petId);
    if (!petId || !pet) {
      return new Response(JSON.stringify({ error: 'Unknown petId' }), {
        status: 400,
        contentType: MIME['.json'],
        headers: NO_STORE,
      });
    }
    if (pet.kind === 'spine') {
      const dl = await ensureArkAssetsDownloaded(pet);
      if (!dl.ok) {
        return new Response(JSON.stringify({ error: dl.error || 'Failed to download Ark-Models asset' }), {
          status: 502,
          contentType: MIME['.json'],
          headers: NO_STORE,
        });
      }
      triggerArkDesktopBake(pet, () => publishSnapshot(true));
    }
    saveSettings({ petId });
    const lang = normalizeLang(settings.language);
    const petName = pet.kind === 'spine' ? toPublicArkPet(pet, lang).displayName : getPetLocalizedName(pet, lang);
    const now = Date.now();
    oneShotAction = { action: 'WAVING', webmClip: 'wave', label: petName, until: now + 2200 };
    manualBubble = {
      text: t(lang, I18N_KEYS.BUBBLE?.GREET_SELECT || 'bubble.greetSelect', { name: petName }),
      expiresAt: now + 3200,
    };
    return publishSnapshot(true);
  },
  'POST'
);

app.api(
  '/api/pet/favorite',
  (data) => {
    const petId = String(data?.petId || settings.petId || '').trim();
    const pet = findAnyPet(petId);
    if (!petId || !pet) {
      return new Response(JSON.stringify({ error: 'Unknown petId' }), {
        status: 400,
        contentType: MIME['.json'],
        headers: NO_STORE,
      });
    }
    const cur = Array.isArray(settings.favoritePets) ? [...settings.favoritePets] : [];
    const idx = cur.indexOf(petId);
    let added = false;
    if (idx >= 0) {
      cur.splice(idx, 1);
    } else {
      cur.unshift(petId);
      added = true;
    }
    saveSettings({ favoritePets: cur });
    const lang = normalizeLang(settings.language);
    const petName = pet.kind === 'spine' ? toPublicArkPet(pet, lang).displayName : getPetLocalizedName(pet, lang);
    const now = Date.now();
    manualBubble = {
      text: t(
        lang,
        added ? I18N_KEYS.BUBBLE?.FAV_SAVED || 'bubble.favSaved' : I18N_KEYS.BUBBLE?.FAV_REMOVED || 'bubble.favRemoved',
        { name: petName }
      ),
      expiresAt: now + 2400,
    };
    return publishSnapshot(true);
  },
  'POST'
);

app.api(
  '/api/pet/interact',
  (data) => {
    const kind = String(data?.kind || 'pet');
    const now = Date.now();
    if (kind === 'pet') {
      saveSettings({ petCount: (settings.petCount || 0) + 1 });
      const snapBefore = buildSnapshot(now, false);
      const reaction = resolveClickReaction({ activity: snapBefore.activity, settings, now });
      if (reaction.oneShot) oneShotAction = reaction.oneShot;
      if (reaction.bubble) manualBubble = reaction.bubble;
    } else if (kind === 'auto') {
      oneShotAction = null;
      saveSettings({ autoMode: true, pinnedAction: null });
    } else if (Object.prototype.hasOwnProperty.call(ACTION_TO_WEBM, kind)) {
      oneShotAction = null;
      saveSettings({ autoMode: false, pinnedAction: kind });
    } else if (kind === 'pop-bubble') {
      manualBubble = null;
    }
    return publishSnapshot(true);
  },
  'POST'
);

app.api(
  '/api/quota/refresh',
  async () => {
    await refreshQuota(true);
    return publishSnapshot(true);
  },
  'POST'
);

app.api(
  '/api/desktop/toggle',
  async (data) => {
    const wantOn = typeof data?.enabled === 'boolean' ? data.enabled : !getDesktopStatus().running;
    const result = wantOn ? startDesktopPet() : await stopDesktopPet();
    saveSettings({ desktopEnabled: result.running });
    const snap = publishSnapshot(true);
    return { ...snap, desktopAction: result };
  },
  'POST'
);

const ALLOWED_SETTINGS = Object.freeze([
  'language',
  'pinnedQuotaId',
  'pinnedConversationId',
  'showBubble',
  'staticIdle',
  'autoStartDesktop',
  'windowsStartup',
  'wakeAntigravityOnChat',
  'globalHotkey',
  'autoHideFullscreen',
  'ghostMode',
  'snapToTaskbar',
  'freeRoam',
  'windowPhysics',
  'multiMonitor',
  'autoDim',
  'showShadow',
  'showStatusGlow',
  'swarmCompanions',
  'companionPets',
  'hideMetricsOffline',
  'soundAlert',
  'showHoverDock',
  'showSwarmRadar',
  'alwaysOnTop',
  'livingIdle',
  'petApprovalMode',
  'petWaitingAlert',
  'showDesktopQuotaRing',
  'showDesktopCtxRing',
  'showDesktopCacheRing',
  'showDesktopHudBar',
  'desktopSize',
  'currency',
  'favoritePets',
]);

app.api(
  '/api/settings',
  (data) => {
    const patch = {};
    for (const key of ALLOWED_SETTINGS) {
      if (data && Object.prototype.hasOwnProperty.call(data, key)) {
        patch[key] = data[key];
      }
    }
    if (Object.keys(patch).length > 0) {
      saveSettings(patch);
      if (Object.prototype.hasOwnProperty.call(patch, 'windowsStartup')) {
        void sendCompanionCommand(patch.windowsStartup ? 'startup_on' : 'startup_off');
      }
    }
    return publishSnapshot(true);
  },
  'POST'
);

await app.run();

// Auto-launch Floating Desktop Pet when Antigravity sidecar starts
if (settings.autoStartDesktop !== false && settings.desktopEnabled !== false) {
  const launched = startDesktopPet();
  if (launched.running && !settings.desktopEnabled) {
    saveSettings({ desktopEnabled: true });
  }
}

// Sync hook state changes (300ms) & refresh quota + full telemetry when a turn stops
watchFile(HOOK_STATE_PATH, { interval: 300, persistent: false }, () => {
  const hook = readJsonSafe(HOOK_STATE_PATH, {});
  const isNewStop = Boolean(hook?.lastStopId && hook.lastStopId !== lastStopId);
  publishSnapshot(true, isNewStop);
  if (isNewStop) {
    lastStopId = hook.lastStopId;
    void refreshQuota(true);
  }
});

// Sync external pet/setting changes from the floating desktop pet
watchFile(SETTINGS_PATH, { interval: 800, persistent: false }, () => {
  const fresh = readJsonSafe(SETTINGS_PATH, null);
  if (fresh && typeof fresh === 'object') {
    settings = { ...settings, ...fresh };
    settings.language = normalizeLang(settings.language);
    if (String(settings.petId || '').startsWith('ark:custom_') && !arkCatalog.byId.has(settings.petId)) {
      arkCatalog = loadArkModelsCatalog();
    }
    publishSnapshot(true);
  }
});

void refreshQuota(true);
publishSnapshot(true, true);
setInterval(() => void refreshQuota(false), 60_000).unref();
setInterval(() => publishSnapshot(false), 2_500).unref();
