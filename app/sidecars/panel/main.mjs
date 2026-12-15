import { watchFile } from 'node:fs';
import { SidecarApp } from 'sidecar_sdk';
import { resolveActivity, resolveBubble } from './lib/activity.mjs';
import { getDesktopStatus, startDesktopPet } from './lib/desktop.mjs';
import { normalizeLang } from './lib/i18n.mjs';
import { getIpcStatus, pushSnapshotOverIpc } from './lib/ipc-client.mjs';
import {
  DEFAULT_SETTINGS,
  HOOK_STATE_PATH,
  SETTINGS_PATH,
  SNAPSHOT_PATH,
  readJsonSafe,
  writeJsonAtomic,
} from './lib/paths.mjs';
import { enrichQuotaForView, fetchQuota, unavailableQuota } from './lib/quota.mjs';
import { collectTelemetry } from './lib/telemetry.mjs';

const SNAPSHOT_MAX_STALE_MS = 10_000;

let settings = { ...DEFAULT_SETTINGS, ...(readJsonSafe(SETTINGS_PATH, {}) || {}) };
settings.language = normalizeLang(settings.language);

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

  return {
    now,
    pet: { id: settings.petId, displayName: settings.petId },
    petKind: 'spine',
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

const app = new SidecarApp();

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
    publishSnapshot(true);
  }
});

void refreshQuota(true);
publishSnapshot(true, true);
setInterval(() => void refreshQuota(false), 60_000).unref();
setInterval(() => publishSnapshot(false), 2_500).unref();
