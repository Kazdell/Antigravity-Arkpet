/**
 * Activity State Machine & Context-Aware Companion Engine (SOLID: SRP + OCP).
 * Uses shared i18n constants (vi / en / zh) for all activity labels, hook bubbles,
 * living-idle states, and context-aware click/combo reactions.
 */
import { I18N_KEYS, pickLocalizedQuote, t } from './i18n.mjs';

const SPRITE_ACTIONS = new Set([
  'IDLE',
  'WAVING',
  'WAITING',
  'REVIEW',
  'RUNNING',
  'RUNNING_LEFT',
  'RUNNING_RIGHT',
  'JUMPING',
  'FAILED',
]);

export const ACTION_TO_ARK_CLIP = Object.freeze({
  IDLE: 'idle',
  WAVING: 'interact',
  WAITING: 'work',
  REVIEW: 'work',
  RUNNING: 'move',
  RUNNING_LEFT: 'move',
  RUNNING_RIGHT: 'move',
  JUMPING: 'special',
  FAILED: 'sleep',
  SLEEPING: 'sleep',
  COFFEE: 'work',
  MUSIC: 'special',
  HOLO_DESK: 'work',
  PROUD: 'special',
});

// Phase-based randomized animation pools so every state utilizes the full character repertoire
// without flickering on poll ticks (memoized per eventId / phase / living slot, avoiding back-to-back repeats)
const PHASE_POOLS = Object.freeze({
  reading: {
    sprite: ['WAITING', 'REVIEW'],
    webm: ['searching', 'holo_desk', 'thinking'],
    ark: ['sit', 'work', 'interact'],
  },
  searching: {
    sprite: ['RUNNING_RIGHT', 'RUNNING_LEFT', 'WAITING'],
    webm: ['searching', 'running', 'holo_desk'],
    ark: ['move', 'interact'],
  },
  thinking: {
    sprite: ['WAITING', 'IDLE'],
    webm: ['thinking', 'holo_desk', 'coffee'],
    ark: ['sit', 'work', 'idle'],
  },
  editing: {
    sprite: ['REVIEW', 'WAITING'],
    webm: ['coding', 'holo_desk'],
    ark: ['work', 'special'],
  },
  running: {
    sprite: ['RUNNING', 'RUNNING_RIGHT', 'RUNNING_LEFT'],
    webm: ['running', 'coding'],
    ark: ['move', 'special'],
  },
  tool_done: {
    sprite: ['WAITING', 'WAVING'],
    webm: ['thinking', 'wave'],
    ark: ['interact', 'sit'],
  },
  done: {
    sprite: ['JUMPING', 'WAVING'],
    webm: ['done', 'proud', 'wave'],
    ark: ['special', 'interact'],
  },
  ready: {
    sprite: ['WAVING', 'JUMPING'],
    webm: ['wave', 'proud'],
    ark: ['interact', 'idle'],
  },
  error: {
    sprite: ['FAILED'],
    webm: ['error', 'sweat'],
    ark: ['sleep', 'interact'],
  },
});

const LIVING_MODES = Object.freeze([
  {
    clip: 'coffee',
    sprite: ['WAITING', 'IDLE'],
    ark: ['sit', 'work', 'interact'],
    labelKey: I18N_KEYS.ACTION?.COFFEE || 'action.coffee',
    bubbleKey: I18N_KEYS.BUBBLE?.LIVING_COFFEE || 'bubble.livingCoffee',
  },
  {
    clip: 'music',
    sprite: ['WAVING', 'RUNNING_RIGHT'],
    ark: ['special', 'interact', 'move'],
    labelKey: I18N_KEYS.ACTION?.MUSIC || 'action.music',
    bubbleKey: I18N_KEYS.BUBBLE?.LIVING_MUSIC || 'bubble.livingMusic',
  },
  {
    clip: 'sleeping',
    sprite: ['IDLE', 'WAITING'],
    ark: ['sleep', 'sit'],
    labelKey: I18N_KEYS.ACTION?.SLEEPING || 'action.sleeping',
    bubbleKey: I18N_KEYS.BUBBLE?.LIVING_SLEEP || 'bubble.livingSleep',
  },
]);

const poolMemo = new Map();
const lastPoolChoice = new Map();

function pickFromPool(bucket, eventTag, pool) {
  if (!Array.isArray(pool) || pool.length === 0) return '';
  if (pool.length === 1) return pool[0];
  const memoKey = `${bucket}:${eventTag}`;
  const cached = poolMemo.get(memoKey);
  if (cached) return cached;

  const prev = lastPoolChoice.get(bucket);
  const candidates = pool.filter((item) => item !== prev);
  const source = candidates.length > 0 ? candidates : pool;
  const chosen = source[Math.floor(Math.random() * source.length)];

  if (poolMemo.size > 64) poolMemo.clear();
  poolMemo.set(memoKey, chosen);
  lastPoolChoice.set(bucket, chosen);
  return chosen;
}

export const ACTION_TO_WEBM = Object.freeze({
  IDLE: 'idle',
  WAVING: 'wave',
  WAITING: 'thinking',
  REVIEW: 'coding',
  RUNNING: 'running',
  JUMPING: 'done',
  FAILED: 'error',
  PETTING: 'petting',
  LOW_QUOTA: 'low_quota',
  SWEAT: 'sweat',
  SLEEPING: 'sleeping',
  COFFEE: 'coffee',
  MUSIC: 'music',
  HOLO_DESK: 'holo_desk',
  PROUD: 'proud',
  SEARCHING: 'searching',
});

const ACTION_LABEL_KEY = Object.freeze({
  IDLE: I18N_KEYS.ACTION?.IDLE || 'action.idle',
  WAVING: I18N_KEYS.ACTION?.READY || 'action.ready',
  WAITING: I18N_KEYS.ACTION?.THINKING || 'action.thinking',
  REVIEW: I18N_KEYS.ACTION?.EDITING || 'action.editing',
  RUNNING: I18N_KEYS.ACTION?.RUNNING || 'action.running',
  JUMPING: I18N_KEYS.ACTION?.DONE || 'action.done',
  FAILED: I18N_KEYS.ACTION?.ERROR || 'action.error',
  COFFEE: I18N_KEYS.ACTION?.COFFEE || 'action.coffee',
  MUSIC: I18N_KEYS.ACTION?.MUSIC || 'action.music',
  SLEEPING: I18N_KEYS.ACTION?.SLEEPING || 'action.sleeping',
  HOLO_DESK: I18N_KEYS.ACTION?.HOLO_DESK || 'action.holoDesk',
  PROUD: I18N_KEYS.ACTION?.PROUD || 'action.proud',
});

const PHASE_LABEL_KEY = Object.freeze({
  ready: I18N_KEYS.ACTION?.READY || 'action.ready',
  thinking: I18N_KEYS.ACTION?.THINKING || 'action.thinking',
  reading: I18N_KEYS.ACTION?.READING || 'action.reading',
  searching: I18N_KEYS.ACTION?.SEARCHING || 'action.searching',
  editing: I18N_KEYS.ACTION?.EDITING || 'action.editing',
  running: I18N_KEYS.ACTION?.RUNNING || 'action.running',
  tool_done: I18N_KEYS.ACTION?.THINKING || 'action.thinking',
  done: I18N_KEYS.ACTION?.DONE || 'action.done',
  error: I18N_KEYS.ACTION?.ERROR || 'action.error',
  idle: I18N_KEYS.ACTION?.IDLE || 'action.idle',
});

function inferHookMedia(hook, action) {
  const phase = String(hook?.phase || '').toLowerCase();
  const tag = String(hook?.eventId || `${phase}:${hook?.target || ''}:${hook?.updatedAt || 0}`);
  const pool = PHASE_POOLS[phase];
  if (pool) {
    return {
      action: pickFromPool(`sprite:${phase}`, tag, pool.sprite) || action,
      webmClip: pickFromPool(`webm:${phase}`, tag, pool.webm) || ACTION_TO_WEBM[action] || 'idle',
      arkClip: pickFromPool(`ark:${phase}`, tag, pool.ark) || ACTION_TO_ARK_CLIP[action] || 'idle',
    };
  }
  return {
    action,
    webmClip: ACTION_TO_WEBM[action] || 'idle',
    arkClip: ACTION_TO_ARK_CLIP[action] || 'idle',
  };
}

export function resolveActivity({ hook, quota, telemetry, settings, oneShotAction, now }) {
  const lang = settings.language || 'vi';

  if (oneShotAction && oneShotAction.until > now) {
    return {
      action: oneShotAction.action,
      webmClip: oneShotAction.webmClip || ACTION_TO_WEBM[oneShotAction.action] || 'idle',
      arkClip: oneShotAction.arkClip || ACTION_TO_ARK_CLIP[oneShotAction.action] || 'interact',
      phase: oneShotAction.phase || 'oneshot',
      source: 'oneshot',
      label: oneShotAction.label || t(lang, ACTION_LABEL_KEY[oneShotAction.action] || 'action.idle'),
      target: oneShotAction.target || '',
    };
  }
  if (!settings.autoMode && settings.pinnedAction) {
    const pinned = settings.pinnedAction;
    return {
      action: SPRITE_ACTIONS.has(pinned) ? pinned : 'IDLE',
      webmClip: ACTION_TO_WEBM[pinned] || pinned.toLowerCase(),
      arkClip: ACTION_TO_ARK_CLIP[pinned] || 'idle',
      phase: 'pinned',
      source: 'pinned',
      label: t(lang, ACTION_LABEL_KEY[pinned] || 'action.idle'),
      target: '',
    };
  }
  if (hook && hook.until && hook.until > now && hook.action) {
    const phase = String(hook.phase || 'working');
    const baseLabel = t(lang, PHASE_LABEL_KEY[phase] || ACTION_LABEL_KEY[hook.action] || 'action.thinking');
    const target = String(hook.target || '').trim();
    const label = target && ['reading', 'editing', 'running', 'searching'].includes(phase)
      ? `${baseLabel} · ${target}`
      : baseLabel;
    const media = inferHookMedia(hook, hook.action);
    return {
      action: media.action,
      webmClip: media.webmClip,
      arkClip: media.arkClip,
      phase,
      source: 'hook',
      label,
      target,
      tool: String(hook.tool || ''),
    };
  }

  // Idle state: quota warning -> high CTX sweat -> living idle -> gentle ambient roam / calm idle
  if (quota?.lowQuota) {
    return {
      action: 'IDLE',
      webmClip: 'low_quota',
      arkClip: 'sleep',
      phase: 'idle',
      source: 'idle',
      label: t(lang, I18N_KEYS.ACTION?.IDLE || 'action.idle'),
      target: '',
    };
  }
  if (telemetry?.context?.tier?.color === 'red') {
    return {
      action: 'IDLE',
      webmClip: 'sweat',
      arkClip: 'interact',
      phase: 'idle',
      source: 'idle',
      label: t(lang, I18N_KEYS.ACTION?.IDLE || 'action.idle'),
      target: '',
    };
  }

  const lastActiveAt = Number(hook?.updatedAt || 0);
  const idleMs = lastActiveAt > 0 ? Math.max(0, now - lastActiveAt) : 0;
  if (settings.livingIdle !== false && !settings.staticIdle && idleMs >= 60_000) {
    const slot = Math.floor((idleMs - 60_000) / 55_000) % LIVING_MODES.length;
    const cycleTag = `living:${Math.floor((idleMs - 60_000) / 55_000)}`;
    const mode = LIVING_MODES[slot];
    return {
      action: pickFromPool(`sprite:living_${slot}`, cycleTag, mode.sprite) || 'IDLE',
      webmClip: mode.clip,
      arkClip: pickFromPool(`ark:living_${slot}`, cycleTag, mode.ark) || 'idle',
      phase: `living_${mode.clip}`,
      source: 'living',
      livingSlot: slot,
      livingBubbleKey: mode.bubbleKey,
      label: t(lang, mode.labelKey),
      target: '',
    };
  }

  // Gentle ambient idle shift every ~35s so Arknights / Classic pets naturally stroll/sit instead of freezing in Relax
  if (settings.livingIdle !== false && !settings.staticIdle) {
    const roamSlot = Math.floor(now / 35_000);
    const arkRoam = pickFromPool('ark:ambient', String(roamSlot), ['idle', 'sit', 'work', 'move', 'interact']);
    return {
      action: 'IDLE',
      webmClip: 'idle',
      arkClip: arkRoam,
      phase: 'idle',
      source: 'idle',
      label: t(lang, I18N_KEYS.ACTION?.IDLE || 'action.idle'),
      target: '',
    };
  }

  return {
    action: 'IDLE',
    webmClip: 'idle',
    arkClip: 'idle',
    phase: 'idle',
    source: 'idle',
    label: t(lang, I18N_KEYS.ACTION?.IDLE || 'action.idle'),
    target: '',
  };
}

// Memoize random quote per event key so bubbles never flicker on poll ticks
let lastQuoteEventKey = '';
let lastQuoteText = '';

function pickStable(lang, quoteKey, eventTag, vars = null) {
  const sig = `${eventTag}:${quoteKey}:${lang}:${vars?.target || ''}:${vars?.tool || ''}`;
  if (sig !== lastQuoteEventKey) {
    lastQuoteEventKey = sig;
    lastQuoteText = pickLocalizedQuote(lang, quoteKey, vars);
  }
  return lastQuoteText;
}

export function resolveBubble({ manualBubble, settings, activity, hook, quota, telemetry, now }) {
  if (manualBubble && manualBubble.expiresAt > now) {
    return manualBubble.text;
  }
  if (!settings.showBubble) return null;

  const lang = settings.language || 'vi';
  const B = I18N_KEYS.BUBBLE || {};

  if (activity.source === 'hook') {
    const phase = activity.phase;
    const target = String(hook?.target || '').trim();
    const tool = String(hook?.tool || '').replace(/^default_api:/, '').trim() || 'tool';
    const tag = String(hook?.eventId || phase);

    if (phase === 'reading') {
      return target
        ? pickStable(lang, B.READING_TARGET || 'bubble.readingTarget', tag, { target })
        : pickStable(lang, B.READING || 'bubble.reading', tag);
    }
    if (phase === 'searching') {
      return pickStable(lang, B.SEARCHING || 'bubble.searching', tag, { target });
    }
    if (phase === 'editing') {
      return target
        ? pickStable(lang, B.EDITING_TARGET || 'bubble.editingTarget', tag, { target })
        : pickStable(lang, B.EDITING || 'bubble.editing', tag);
    }
    if (phase === 'running') {
      return target
        ? pickStable(lang, B.RUNNING_TARGET || 'bubble.runningTarget', tag, { target })
        : pickStable(lang, B.RUNNING || 'bubble.running', tag);
    }
    if (phase === 'tool_done') {
      return pickStable(lang, B.TOOL_DONE || 'bubble.toolDone', tag, { tool });
    }
    if (phase === 'thinking') {
      return pickStable(lang, B.THINKING || 'bubble.thinking', tag);
    }
    if (phase === 'done') {
      const turnMs = Number(hook?.lastTurnDurationMs || 0);
      if (turnMs >= 10_000) {
        return pickStable(lang, B.DONE_LONG || 'bubble.doneLong', tag, { sec: Math.round(turnMs / 1000) });
      }
      return pickStable(lang, B.DONE || 'bubble.done', tag);
    }
    if (phase === 'error') {
      return pickStable(lang, B.ERROR || 'bubble.error', tag, { tool });
    }
    if (phase === 'ready') {
      return pickStable(lang, B.READY || 'bubble.ready', tag);
    }
  }

  if (quota?.lowQuota && activity.action === 'IDLE') {
    return pickStable(lang, B.LOW_QUOTA || 'bubble.lowQuota', 'lowQuota');
  }
  if (telemetry?.context?.tier?.compactHint && activity.action === 'IDLE') {
    const pct = Math.round(telemetry.context.tier.percent || 0);
    return pickStable(lang, B.COMPACT_WARN || 'bubble.compactWarn', `compact:${Math.floor(pct / 5)}`, { pct });
  }

  if (activity.source === 'living' && activity.livingBubbleKey) {
    // Show living-idle whisper briefly at the start of each 55s cycle (~8s)
    const lastActiveAt = Number(hook?.updatedAt || 0);
    const inSlotMs = Math.max(0, (now - lastActiveAt - 60_000) % 55_000);
    if (inSlotMs < 8_000) {
      return pickStable(lang, activity.livingBubbleKey, `living:${activity.livingSlot}`);
    }
  }

  return null;
}

/**
 * Context-aware headpat/click reaction:
 * - Combos (>= 3 clicks within 2.4s) trigger playful combo quotes + proud/sweat clip.
 * - Clicking while Agent is busy keeps work animation intact and replies in-context.
 * - Clicking while idle triggers full headpat animation + warm idle quote.
 */
let lastClickAt = 0;
let clickStreak = 0;

export function resolveClickReaction({ activity, settings, now = Date.now() }) {
  const lang = settings.language || 'vi';
  const B = I18N_KEYS.BUBBLE || {};

  if (now - lastClickAt <= 2400) {
    clickStreak += 1;
  } else {
    clickStreak = 1;
  }
  lastClickAt = now;

  if (clickStreak >= 3) {
    const text = pickLocalizedQuote(lang, B.CLICK_COMBO || 'bubble.clickCombo', { combo: clickStreak });
    return {
      bubble: { text, expiresAt: now + 3200 },
      oneShot:
        activity?.source === 'hook'
          ? null
          : {
              action: pickFromPool('click:combo:sprite', String(now), ['JUMPING', 'WAVING']),
              webmClip: clickStreak >= 5 ? 'sweat' : pickFromPool('click:combo:webm', String(now), ['proud', 'music', 'wave']),
              arkClip: pickFromPool('click:combo:ark', String(now), ['special', 'interact']),
              label: t(lang, I18N_KEYS.ACTION?.PROUD || 'action.proud'),
              until: now + 2400,
            },
      combo: clickStreak,
    };
  }

  const phase = String(activity?.phase || 'idle');
  const target = String(activity?.target || '').trim() || 'code';

  if (activity?.source === 'hook') {
    let key = B.CLICK_THINKING || 'bubble.clickThinking';
    if (phase === 'editing') key = B.CLICK_EDITING || 'bubble.clickEditing';
    else if (phase === 'running') key = B.CLICK_RUNNING || 'bubble.clickRunning';
    else if (phase === 'reading' || phase === 'searching') key = B.CLICK_SEARCHING || 'bubble.clickSearching';
    else if (phase === 'error') key = B.CLICK_ERROR || 'bubble.clickError';

    return {
      bubble: { text: pickLocalizedQuote(lang, key, { target }), expiresAt: now + 3000 },
      oneShot: null, // Preserve active agent work animation!
      combo: clickStreak,
    };
  }

  return {
    bubble: { text: pickLocalizedQuote(lang, B.CLICK_IDLE || 'bubble.clickIdle'), expiresAt: now + 3000 },
    oneShot: {
      action: pickFromPool('click:idle:sprite', String(now), ['WAVING', 'JUMPING', 'RUNNING_RIGHT']),
      webmClip: pickFromPool('click:idle:webm', String(now), ['petting', 'wave', 'proud']),
      arkClip: pickFromPool('click:idle:ark', String(now), ['interact', 'special', 'move']),
      label: t(lang, I18N_KEYS.ACTION?.HEADPAT || 'action.headpat'),
      until: now + 2200,
    },
    combo: clickStreak,
  };
}
