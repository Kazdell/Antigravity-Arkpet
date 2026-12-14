import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { BRAIN_DIR, readJsonSafe, resolvePricingCatalogPath } from './paths.mjs';

const DEFAULT_MODEL_RATES = {
  gemini: { input: 2.0, cache: 0.1, output: 10.0, family: 'Gemini' },
  claude: { input: 4.0, cache: 0.2, output: 20.0, family: 'Claude' },
  gpt: { input: 2.5, cache: 0.25, output: 10.0, family: 'GPT' },
  fallback: { input: 1.5, cache: 0.1, output: 7.5, family: 'Other' },
};

let pricingCache = null;
const modelInfoCache = new Map();

function loadPricing() {
  if (pricingCache) return pricingCache;
  const p = resolvePricingCatalogPath();
  const data = p ? readJsonSafe(p, {}) : {};
  pricingCache = (data && data.pricing && typeof data.pricing === 'object') ? data.pricing : {};
  return pricingCache;
}

function getModelInfo(rawModel) {
  const model = String(rawModel || 'unknown').trim().toLowerCase();
  const cached = modelInfoCache.get(model);
  if (cached) return cached;

  const catalog = loadPricing();
  let entry = catalog[model];

  if (!entry) {
    const keys = Object.keys(catalog);
    const partial = keys.find((k) => model.includes(k) || k.includes(model));
    if (partial) entry = catalog[partial];
  }

  let rates;
  if (entry) {
    rates = {
      input: Number(entry.input || 0),
      cache: Number(entry.cache || 0),
      output: Number(entry.output || 0),
      short: String(entry.short || model),
      family: String(entry.family || 'Other'),
    };
  } else if (model.includes('claude') || model.includes('opus') || model.includes('sonnet')) {
    rates = { ...DEFAULT_MODEL_RATES.claude, short: model };
  } else if (model.includes('gpt') || model.includes('o1') || model.includes('o3') || model.includes('o4')) {
    rates = { ...DEFAULT_MODEL_RATES.gpt, short: model };
  } else if (model.includes('gemini') || model.includes('neon') || model.includes('hydrogen') || model.includes('carbon') || model.includes('argon') || model.includes('helix')) {
    rates = { ...DEFAULT_MODEL_RATES.gemini, short: model };
  } else {
    rates = { ...DEFAULT_MODEL_RATES.fallback, short: model };
  }

  const contextLimit =
    rates.family === 'Claude' || model.includes('claude')
      ? 200_000
      : rates.family === 'GPT'
        ? 128_000
        : 1_000_000;

  const info = { ...rates, contextLimit };
  if (modelInfoCache.size < 256) modelInfoCache.set(model, info);
  return info;
}

function calcCostUsd(model, inputTokens, cacheReadTokens, outputTokens) {
  const info = getModelInfo(model);
  return (
    (inputTokens * info.input + cacheReadTokens * info.cache + outputTokens * info.output) /
    1_000_000
  );
}

// Bounded per-file parsed transcript cache keyed by full path -> { mtimeMs, size, parsed }
const MAX_TRANSCRIPT_CACHE = 128;
const transcriptCache = new Map();

function trimTranscriptCache() {
  if (transcriptCache.size <= MAX_TRANSCRIPT_CACHE) return;
  const entries = Array.from(transcriptCache.entries()).sort((a, b) => a[1].mtimeMs - b[1].mtimeMs);
  const excess = entries.length - MAX_TRANSCRIPT_CACHE;
  for (let i = 0; i < excess; i++) {
    transcriptCache.delete(entries[i][0]);
  }
}

function parseTranscriptFile(filePath, conversationId) {
  let st;
  try {
    st = statSync(filePath);
  } catch {
    return null;
  }

  const cached = transcriptCache.get(filePath);
  if (cached && cached.mtimeMs === st.mtimeMs && cached.size === st.size) {
    return cached.parsed;
  }

  let content = '';
  try {
    content = readFileSync(filePath, 'utf8');
  } catch {
    return null;
  }

  const lines = content.split(/\r?\n/);
  const responses = [];
  let prevStepTs = null;
  let lastCheckpointIdx = -1;
  let stepCount = 0;
  let isUserConversation = false;
  let lastUserInputAt = 0;
  let firstUserSnippet = '';
  let lastAssistantPreview = '';
  const recentMessages = [];
  const pushMsg = (role, text, msgTs) => {
    const clean = String(text || '').trim();
    if (!clean) return;
    const truncated = clean.length > 680 ? `${clean.slice(0, 678)}…` : clean;
    recentMessages.push({ role, text: truncated, ts: Number.isFinite(msgTs) ? msgTs : st.mtimeMs });
    if (recentMessages.length > 6) recentMessages.shift();
  };

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i].trim();
    if (!line) continue;
    let row;
    try {
      row = JSON.parse(line);
    } catch {
      continue;
    }
    stepCount += 1;
    const ts = row.created_at ? Date.parse(row.created_at) : NaN;

    if (row.type === 'USER_INPUT') {
      isUserConversation = true;
      if (Number.isFinite(ts) && ts > lastUserInputAt) lastUserInputAt = ts;
      if (typeof row.content === 'string') {
        const reqMatch = row.content.match(/<USER_REQUEST>([\s\S]*?)<\/USER_REQUEST>/i);
        const rawText = reqMatch ? reqMatch[1] : row.content;
        const msgBody = rawText
          .replace(/<ADDITIONAL_METADATA>[\s\S]*/gi, '')
          .replace(/<[^>]+>/g, ' ')
          .replace(/\s+/g, ' ')
          .trim();
        if (msgBody) {
          pushMsg('user', msgBody, ts);
          if (!firstUserSnippet) {
            firstUserSnippet = msgBody
              .replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
              .replace(/https?:\/\/\S+/g, '')
              .replace(/[*_`>#]+/g, ' ')
              .replace(/\s+/g, ' ')
              .trim()
              .slice(0, 40);
          }
        }
      }
    } else if (row.type === 'CHECKPOINT') {
      lastCheckpointIdx = i;
    } else if (row.type === 'PLANNER_RESPONSE') {
      const inputTokens = Number(row.input_tokens || 0);
      const cacheReadTokens = Number(row.cache_read_tokens || 0);
      const outputTokens = Number(row.output_tokens || 0);
      const thinkingChars = typeof row.thinking === 'string' ? row.thinking.length : 0;
      const estThinkingTokens = thinkingChars > 0 ? Math.round(thinkingChars / 4) : 0;
      const model = String(row.model || 'unknown');
      const costUsd = calcCostUsd(model, inputTokens, cacheReadTokens, outputTokens);
      const rawReply =
        typeof row.response === 'string'
          ? row.response
          : typeof row.content === 'string'
            ? row.content
            : typeof row.text === 'string'
              ? row.text
              : '';
      if (rawReply.trim()) {
        pushMsg('assistant', rawReply, ts);
        const cleanReply = rawReply
          .replace(/```[\s\S]*?```/g, '[code]')
          .replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
          .replace(/[*_`>#]+/g, ' ')
          .replace(/\s+/g, ' ')
          .trim();
        if (cleanReply) lastAssistantPreview = cleanReply.slice(0, 260);
      }

      let durationSec = null;
      if (Number.isFinite(ts) && Number.isFinite(prevStepTs)) {
        const dt = (ts - prevStepTs) / 1000;
        if (dt >= 0.25 && dt <= 180) durationSec = dt;
      }

      responses.push({
        lineIdx: i,
        stepIndex: Number(row.step_index || stepCount),
        ts: Number.isFinite(ts) ? ts : st.mtimeMs,
        model,
        inputTokens,
        cacheReadTokens,
        outputTokens,
        estThinkingTokens,
        costUsd,
        durationSec,
      });
    }

    if (Number.isFinite(ts)) {
      prevStepTs = ts;
    }
  }

  const lastResp = responses.length > 0 ? responses[responses.length - 1] : null;
  const resetAfterLast = lastResp ? lastCheckpointIdx > lastResp.lineIdx : false;

  const parsed = {
    conversationId,
    filePath,
    mtimeMs: st.mtimeMs,
    stepCount,
    isUserConversation,
    lastUserInputAt,
    title: firstUserSnippet || conversationId.slice(0, 8),
    lastAssistantPreview,
    recentMessages,
    responses,
    lastResp,
    resetAfterLast,
  };

  transcriptCache.set(filePath, { mtimeMs: st.mtimeMs, size: st.size, parsed });
  trimTranscriptCache();
  return parsed;
}

function emptyBucket() {
  return {
    turns: 0,
    inputTokens: 0,
    cacheReadTokens: 0,
    outputTokens: 0,
    totalTokens: 0,
    costUsd: 0,
    cacheHitRate: 0,
    byModel: {},
  };
}

function addResponseToBucket(bucket, r) {
  bucket.turns += 1;
  bucket.inputTokens += r.inputTokens;
  bucket.cacheReadTokens += r.cacheReadTokens;
  bucket.outputTokens += r.outputTokens;
  bucket.totalTokens += r.inputTokens + r.cacheReadTokens + r.outputTokens;
  bucket.costUsd += r.costUsd;

  const info = getModelInfo(r.model);
  const key = info.short || r.model;
  if (!bucket.byModel[key]) {
    bucket.byModel[key] = {
      model: r.model,
      short: key,
      family: info.family,
      turns: 0,
      inputTokens: 0,
      cacheReadTokens: 0,
      outputTokens: 0,
      totalTokens: 0,
      costUsd: 0,
    };
  }
  const m = bucket.byModel[key];
  m.turns += 1;
  m.inputTokens += r.inputTokens;
  m.cacheReadTokens += r.cacheReadTokens;
  m.outputTokens += r.outputTokens;
  m.totalTokens += r.inputTokens + r.cacheReadTokens + r.outputTokens;
  m.costUsd += r.costUsd;
}

function finalizeBucket(bucket) {
  const promptTotal = bucket.inputTokens + bucket.cacheReadTokens;
  bucket.cacheHitRate = promptTotal > 0 ? bucket.cacheReadTokens / promptTotal : 0;
  bucket.models = Object.values(bucket.byModel).sort((a, b) => b.costUsd - a.costUsd || b.totalTokens - a.totalTokens);
  delete bucket.byModel;
  return bucket;
}

function computeContextTier(used, limit) {
  const u = Math.max(0, Number(used || 0));
  const lim = Math.max(1, Number(limit || 1_000_000));

  // Standard 1M-class models: 200k (green) -> 512k (yellow) -> 1M (red)
  // Smaller 200k/128k models scale proportionally across 3 tiers
  const tiers =
    lim >= 500_000
      ? [
          { index: 1, cap: 200_000, capLabel: '200k', color: 'green' },
          { index: 2, cap: 512_000, capLabel: '512k', color: 'yellow' },
          { index: 3, cap: lim, capLabel: lim >= 1_000_000 ? '1M' : `${Math.round(lim / 1000)}k`, color: 'red' },
        ]
      : [
          { index: 1, cap: Math.round(lim * 0.5), capLabel: `${Math.round((lim * 0.5) / 1000)}k`, color: 'green' },
          { index: 2, cap: Math.round(lim * 0.8), capLabel: `${Math.round((lim * 0.8) / 1000)}k`, color: 'yellow' },
          { index: 3, cap: lim, capLabel: `${Math.round(lim / 1000)}k`, color: 'red' },
        ];

  let active = tiers[tiers.length - 1];
  for (const t of tiers) {
    if (u <= t.cap) {
      active = t;
      break;
    }
  }

  const tierFraction = Math.min(1, u / active.cap);
  const tierPercent = Math.round(tierFraction * 1000) / 10;
  // Compact recommendation when nearing/past Tier 1 (e.g. >= 85% of 200k = 170k+)
  const compactHint = active.index >= 2 || tierFraction >= 0.85;

  return {
    index: active.index,
    cap: active.cap,
    capLabel: active.capLabel,
    color: active.color,
    fraction: tierFraction,
    percent: tierPercent,
    compactHint,
    thresholds: tiers.map((t) => ({ index: t.index, cap: t.cap, capLabel: t.capLabel, color: t.color })),
  };
}

// Two-tier telemetry cache: avoids re-scanning 200+ brain directories & 4k+ turns on every 1s tick
const FULL_SCAN_TTL_MS = 15_000;
const FAST_RESULT_TTL_MS = 2_000;

let cachedFullScan = { at: 0, dayKey: 0, byConversation: new Map() };
let cachedResult = { at: 0, hookStamp: '', value: null };

function scanRecentConversations(hookState, weekCutoff, now, forceFullScan) {
  const dayKey = Math.floor(now / 86_400_000);
  const needFull = forceFullScan || now - cachedFullScan.at >= FULL_SCAN_TTL_MS || cachedFullScan.dayKey !== dayKey;

  if (needFull) {
    const byConversation = new Map();
    if (existsSync(BRAIN_DIR)) {
      let dirs = [];
      try {
        dirs = readdirSync(BRAIN_DIR, { withFileTypes: true });
      } catch {
        dirs = [];
      }

      for (const d of dirs) {
        if (!d.isDirectory()) continue;
        const trPath = join(BRAIN_DIR, d.name, '.system_generated', 'logs', 'transcript.jsonl');
        if (!existsSync(trPath)) continue;
        try {
          const st = statSync(trPath);
          const isActive =
            (hookState?.conversationId && hookState.conversationId === d.name) ||
            (hookState?.transcriptPath && hookState.transcriptPath.toLowerCase().includes(d.name.toLowerCase()));
          if (!isActive && st.mtimeMs < weekCutoff - 3 * 24 * 60 * 60 * 1000) continue;
          const parsed = parseTranscriptFile(trPath, d.name);
          if (parsed) byConversation.set(d.name, parsed);
        } catch {
          // Skip unreadable transcript directory
        }
      }
    }
    cachedFullScan = { at: now, dayKey, byConversation };
  }

  // Fast path: always refresh the active conversation transcript if hookState points to one
  const byConversation = cachedFullScan.byConversation;
  const activeConvId = hookState?.conversationId || '';
  if (activeConvId) {
    const standardPath = join(BRAIN_DIR, activeConvId, '.system_generated', 'logs', 'transcript.jsonl');
    const targetPath = existsSync(standardPath)
      ? standardPath
      : (hookState?.transcriptPath && existsSync(hookState.transcriptPath) ? hookState.transcriptPath : '');
    if (targetPath) {
      const parsed = parseTranscriptFile(targetPath, activeConvId);
      if (parsed) byConversation.set(activeConvId, parsed);
    }
  } else if (hookState?.transcriptPath && existsSync(hookState.transcriptPath)) {
    const parsed = parseTranscriptFile(hookState.transcriptPath, 'active');
    if (parsed) byConversation.set('active', parsed);
  }

  return byConversation;
}

export function collectTelemetry(hookState = {}, now = Date.now(), force = false, pinnedConversationId = '') {
  const hookStamp = `${hookState?.updatedAt || 0}:${hookState?.conversationId || ''}:${hookState?.lastStopId || ''}:${pinnedConversationId || ''}`;
  if (!force && cachedResult.value && cachedResult.hookStamp === hookStamp && now - cachedResult.at < FAST_RESULT_TTL_MS) {
    return cachedResult.value;
  }

  const startOfToday = new Date(now);
  startOfToday.setHours(0, 0, 0, 0);
  const todayCutoff = startOfToday.getTime();
  const weekCutoff = now - 7 * 24 * 60 * 60 * 1000;

  const today = emptyBucket();
  const week = emptyBucket();
  const session = emptyBucket();

  const byConversation = scanRecentConversations(hookState, weekCutoff, now, force);
  const parsedFiles = Array.from(byConversation.values());

  // Aggregate Today and 7d across all unique recent conversations
  for (const pf of parsedFiles) {
    for (const r of pf.responses) {
      if (r.ts >= weekCutoff) {
        addResponseToBucket(week, r);
        if (r.ts >= todayCutoff) {
          addResponseToBucket(today, r);
        }
      }
    }
  }

  // Pick active USER conversation (strictly exclude background subagents / swarm workers with 0 USER_INPUTs)
  const userFiles = parsedFiles
    .filter((pf) => pf.isUserConversation)
    .sort((a, b) => (b.lastUserInputAt || b.mtimeMs) - (a.lastUserInputAt || a.mtimeMs) || b.mtimeMs - a.mtimeMs);
  parsedFiles.sort((a, b) => b.mtimeMs - a.mtimeMs);

  const pinnedFile = pinnedConversationId ? byConversation.get(pinnedConversationId) || null : null;
  const hookFile = hookState?.conversationId ? byConversation.get(hookState.conversationId) || null : null;
  const activeFile =
    pinnedFile ||
    (hookFile && hookFile.isUserConversation ? hookFile : null) ||
    userFiles[0] ||
    hookFile ||
    parsedFiles[0] ||
    null;

  if (activeFile) {
    for (const r of activeFile.responses) {
      addResponseToBucket(session, r);
    }
  }

  finalizeBucket(session);
  finalizeBucket(today);
  finalizeBucket(week);

  // Build active Context Window (CTX), Tier (200k -> 512k -> 1M), and Live Speed / TTFT
  const lastResp = activeFile?.lastResp || null;
  const activeConvId = activeFile?.conversationId || hookState?.conversationId || null;
  const hookMatchesActive = Boolean(activeConvId && hookState?.conversationId === activeConvId);
  const convTiming =
    (activeConvId && hookState?.timingsByConv && hookState.timingsByConv[activeConvId]) ||
    (hookMatchesActive ? hookState : null);

  const modelName = lastResp?.model || (hookMatchesActive ? hookState?.modelName : '') || 'unknown';
  const modelInfo = getModelInfo(modelName);
  const usedCtx = lastResp && !activeFile.resetAfterLast ? lastResp.inputTokens + lastResp.cacheReadTokens : 0;
  const ctxLimit = modelInfo.contextLimit;
  const ctxPercent = ctxLimit > 0 ? Math.min(100, (usedCtx / ctxLimit) * 100) : 0;
  const lastCacheHit =
    lastResp && lastResp.inputTokens + lastResp.cacheReadTokens > 0
      ? lastResp.cacheReadTokens / (lastResp.inputTokens + lastResp.cacheReadTokens)
      : session.cacheHitRate;
  const tier = computeContextTier(usedCtx, ctxLimit);

  // Compute live speed (tok/s) & TTFT scoped strictly to active conversation (never mixed with subagents)
  const hookLatencySec =
    typeof convTiming?.lastLatencyMs === 'number' && convTiming.lastLatencyMs > 50
      ? convTiming.lastLatencyMs / 1000
      : null;
  const hookTurnSec =
    typeof convTiming?.lastTurnDurationMs === 'number' && convTiming.lastTurnDurationMs > 200
      ? convTiming.lastTurnDurationMs / 1000
      : null;

  const effectiveDurationSec =
    hookTurnSec || (lastResp?.durationSec && lastResp.durationSec >= 1.5 ? lastResp.durationSec : null) || hookLatencySec;
  const lastOutTokens = lastResp ? lastResp.outputTokens : 0;
  const lastGenTokens = lastResp ? lastResp.outputTokens + lastResp.estThinkingTokens : 0;
  const rawTps =
    effectiveDurationSec && effectiveDurationSec >= 0.5 && lastGenTokens > 0
      ? Math.round((lastGenTokens / effectiveDurationSec) * 10) / 10
      : null;
  const tokPerSec = rawTps !== null ? Math.min(350, rawTps) : null;

  let avgTokPerSec = null;
  if (activeFile && activeFile.responses.length > 0) {
    const recent = activeFile.responses
      .slice(-6)
      .filter((r) => r.durationSec && r.durationSec >= 1.5 && r.outputTokens > 0);
    if (recent.length > 0) {
      const sumTok = recent.reduce((acc, r) => acc + r.outputTokens + r.estThinkingTokens, 0);
      const sumSec = recent.reduce((acc, r) => acc + r.durationSec, 0);
      if (sumSec > 1) avgTokPerSec = Math.min(350, Math.round((sumTok / sumSec) * 10) / 10);
    }
  }

  const recentConversations = userFiles.slice(0, 6).map((pf) => {
    const lr = pf.lastResp;
    const u = lr && !pf.resetAfterLast ? lr.inputTokens + lr.cacheReadTokens : 0;
    return {
      id: pf.conversationId,
      title: pf.title,
      used: u,
      mtimeMs: pf.mtimeMs,
    };
  });

  // Swarm / Multi-Session Radar: concurrent active sessions or subagents touched within 120s
  const activeAgents = parsedFiles
    .filter((pf) => pf.conversationId !== activeConvId && now - pf.mtimeMs <= 120_000)
    .slice(0, 4)
    .map((pf) => {
      const lr = pf.lastResp;
      const usedTok = lr && !pf.resetAfterLast ? lr.inputTokens + lr.cacheReadTokens : 0;
      const ageSec = Math.max(0, Math.round((now - pf.mtimeMs) / 1000));
      return {
        id: pf.conversationId,
        title: pf.title || pf.conversationId.slice(0, 8),
        isSubagent: !pf.isUserConversation,
        status: ageSec <= 18 ? 'running' : 'done',
        ageSec,
        used: usedTok,
      };
    });

  // Deep Telemetry: Context Sparkline (last 10 turns), Burn-Rate ETA, and Prompt Cache Warmth
  const recentResps = activeFile ? activeFile.responses.slice(-10) : [];
  const sparkline = recentResps.map((r, idx) => {
    const u = r.inputTokens + r.cacheReadTokens;
    const ch = u > 0 ? Math.round((r.cacheReadTokens / u) * 100) : 0;
    return { idx: idx + 1, used: u, cacheHit: ch };
  });

  let avgDeltaPerTurn = 0;
  let tokPerMin = 0;
  let turnsToCap = null;
  let etaMinutes = null;
  if (recentResps.length >= 2) {
    const deltas = [];
    for (let i = 1; i < recentResps.length; i++) {
      const prevU = recentResps[i - 1].inputTokens + recentResps[i - 1].cacheReadTokens;
      const curU = recentResps[i].inputTokens + recentResps[i].cacheReadTokens;
      const d = curU - prevU;
      if (d > 0 && d < 250_000) deltas.push(d);
    }
    if (deltas.length > 0) {
      avgDeltaPerTurn = Math.round(deltas.reduce((a, b) => a + b, 0) / deltas.length);
      const remainingToCap = Math.max(0, tier.cap - usedCtx);
      if (avgDeltaPerTurn > 200) {
        turnsToCap = Math.max(1, Math.round(remainingToCap / avgDeltaPerTurn));
      }
    }
    const spanMin = (recentResps[recentResps.length - 1].ts - recentResps[0].ts) / 60_000;
    const totalDelta =
      (recentResps[recentResps.length - 1].inputTokens + recentResps[recentResps.length - 1].cacheReadTokens) -
      (recentResps[0].inputTokens + recentResps[0].cacheReadTokens);
    if (spanMin >= 0.5 && totalDelta > 1000) {
      tokPerMin = Math.round(totalDelta / spanMin);
      const remainingToCap = Math.max(0, tier.cap - usedCtx);
      if (tokPerMin > 100) {
        etaMinutes = Math.max(1, Math.min(999, Math.round(remainingToCap / tokPerMin)));
      }
    }
  }

  const cacheTtlSec = 300;
  const lastRespTs = lastResp?.ts || 0;
  const idleSec = lastRespTs > 0 ? Math.max(0, Math.round((now - lastRespTs) / 1000)) : cacheTtlSec;
  const warmthLeftSec = Math.max(0, cacheTtlSec - idleSec);
  const warmthPct = lastRespTs > 0 ? Math.max(0, Math.min(100, Math.round((warmthLeftSec / cacheTtlSec) * 100))) : 0;
  const warmthStatus =
    warmthLeftSec >= 240 ? 'hot' : warmthLeftSec >= 60 ? 'cooling' : 'cold';

  const result = {
    activeConversationId: activeConvId,
    activeConversationTitle: activeFile?.title || '',
    lastAssistantPreview: activeFile?.lastAssistantPreview || '',
    recentMessages: activeFile?.recentMessages || [],
    recentConversations,
    activeAgents,
    analytics: {
      sparkline,
      burnRate: {
        avgDeltaPerTurn,
        tokPerMin,
        turnsToCap,
        etaMinutes,
        capLabel: tier.capLabel,
      },
      cacheWarmth: {
        idleSec,
        leftSec: warmthLeftSec,
        ttlSec: cacheTtlSec,
        percent: warmthPct,
        status: warmthStatus,
      },
    },
    context: {
      used: usedCtx,
      limit: ctxLimit,
      percent: Math.round(ctxPercent * 10) / 10,
      inputTokens: lastResp?.inputTokens || 0,
      cacheReadTokens: lastResp?.cacheReadTokens || 0,
      outputTokens: lastOutTokens,
      cacheHitRate: Math.round(lastCacheHit * 1000) / 10,
      model: modelName,
      modelShort: modelInfo.short,
      family: modelInfo.family,
      stepCount: activeFile?.stepCount || 0,
      tier,
    },
    speed: {
      tokPerSec: tokPerSec ?? avgTokPerSec,
      avgTokPerSec,
      ttftSec: hookLatencySec !== null ? Math.round(hookLatencySec * 100) / 100 : null,
      turnDurationSec: effectiveDurationSec !== null ? Math.round(effectiveDurationSec * 100) / 100 : null,
      lastOutputTokens: lastOutTokens,
      lastThinkingTokens: lastResp?.estThinkingTokens || 0,
    },
    usage: {
      session,
      today,
      week,
    },
  };
  cachedResult = { at: now, hookStamp, value: result };
  return result;
}
