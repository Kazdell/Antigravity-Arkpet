#!/usr/bin/env node
/**
 * Antigravity Pet & Usage Monitor - Lifecycle Hook Bridge.
 * Zero-dependency, strictly schema-compliant:
 * - Mode A (Interactive Pet Approval): gates eligible PreToolUse calls (run_command,
 *   mutating MCP tools) when petApprovalEnabled is on and Desktop Pet is alive.
 *   Returns strictly valid {"decision":"allow"|"deny"|"ask", "reason"?: "..."}.
 *   Falls back safely to "ask" on timeout or if Desktop Pet closes.
 * - Mode B (Waiting-in-App Watchdog): records pendingTool metadata in hook-state.json
 *   so Desktop Pet can alert & offer 1-click focus to Antigravity for native UI prompts
 *   (confirm upload, browser access, ask_question, sandbox/non-workspace prompts).
 * - Non-gated tools finish in ~15ms with {"decision":"allow"}.
 */
import {
  APPROVAL_WAIT_MS,
  STATE_PATH,
  SETTINGS_PATH,
  ensureDesktopPetStarted,
  getApprovalReadyPid,
  pruneStaleApprovalFiles,
  pushHookEventOverIpc,
  readJsonSafe,
  waitForPetApproval,
  writeAtomic,
} from './hook-ipc.mjs';
import {
  classifyAttentionCategory,
  classifyGateableTool,
  mapEventToState,
  parseToolArgs,
  readAntigravityPolicy,
  resolveApprovalMode,
  saveAlwaysAllowGrant,
} from './hook-policy.mjs';

const eventArg = process.argv[2] || '';
const isPreToolArg = eventArg === 'PreToolUse';

function emitResult(isPreTool, resultObj = null) {
  if (!isPreTool) {
    process.stdout.write('{}\n');
    return;
  }
  const decision = resultObj?.decision;
  if (decision === 'deny' || decision === 'ask') {
    const out = { decision };
    if (resultObj?.reason) out.reason = String(resultObj.reason).slice(0, 240);
    process.stdout.write(`${JSON.stringify(out)}\n`);
    return;
  }
  process.stdout.write('{"decision":"allow"}\n');
}

let raw = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', (chunk) => {
  raw += chunk;
});

process.stdin.on('end', async () => {
  let isPreTool = isPreToolArg;
  let finalDecision = { decision: 'allow' };

  try {
    const payload = raw.trim() ? JSON.parse(raw) : {};
    const eventName = String(payload.hookEventName || eventArg || '');
    if (eventName === 'PreToolUse') isPreTool = true;

    if (eventName === 'SessionStart' || eventName === 'PreInvocation') {
      ensureDesktopPetStarted();
    }

    const now = Date.now();
    const args = parseToolArgs(payload);
    const prev = readJsonSafe(STATE_PATH);
    const mapped = mapEventToState(eventName, payload, args);

    const next = {
      ...prev,
      event: eventName,
      eventId: `${now}-${Math.random().toString(36).slice(2, 7)}`,
      updatedAt: now,
      action: mapped.action,
      phase: mapped.phase,
      tool: mapped.tool || '',
      target: mapped.target || '',
      hasError: mapped.hasError,
      until: now + mapped.durationMs,
      conversationId: payload.conversationId || prev.conversationId || '',
      transcriptPath: payload.transcriptPath || prev.transcriptPath || '',
      modelName: payload.modelName || prev.modelName || '',
      cwd: payload.cwd || prev.cwd || '',
    };

    // Track per-conversation invocation timings so parallel subagents/tabs never pollute each other
    const convId = next.conversationId || 'default';
    const timingsByConv = {
      ...(prev.timingsByConv && typeof prev.timingsByConv === 'object' ? prev.timingsByConv : {}),
    };
    const ct = { ...(timingsByConv[convId] || {}) };
    ct.updatedAt = now;

    if (eventName === 'PreInvocation') {
      ct.invocationStartAt = now;
      ct.firstResponseAt = null;
      next.invocationStartAt = now;
      next.firstResponseAt = null;
      next.lastTurnDurationMs = ct.lastTurnDurationMs || null;
      next.pendingTool = null;
    } else if (eventName === 'PreToolUse' || eventName === 'PostInvocation' || eventName === 'Stop') {
      if (ct.invocationStartAt && !ct.firstResponseAt) {
        const dt = now - ct.invocationStartAt;
        if (dt > 50 && dt < 300_000) {
          ct.firstResponseAt = now;
          ct.lastLatencyMs = dt;
          next.firstResponseAt = now;
          next.lastLatencyMs = dt;
        }
      }
      if (eventName === 'Stop' || eventName === 'PostInvocation') {
        if (ct.invocationStartAt) {
          const total = now - ct.invocationStartAt;
          if (total > 50 && total < 600_000) {
            ct.lastTurnDurationMs = total;
            next.lastTurnDurationMs = total;
          }
        }
        next.pendingTool = null;
      }
    } else if (eventName === 'PostToolUse') {
      next.pendingTool = null;
    }

    timingsByConv[convId] = ct;
    const convEntries = Object.entries(timingsByConv)
      .sort((a, b) => (b[1]?.updatedAt || 0) - (a[1]?.updatedAt || 0))
      .slice(0, 8);
    next.timingsByConv = Object.fromEntries(convEntries);

    if (eventName === 'Stop') {
      next.lastStopId = next.eventId;
      next.lastStopAt = now;
    }

    // Mode A + Mode B orchestration on PreToolUse
    if (isPreTool) {
      pruneStaleApprovalFiles(now);
      const cfg = readJsonSafe(SETTINGS_PATH);
      const approvalMode = resolveApprovalMode(cfg);
      const policy = readAntigravityPolicy(payload.workspacePaths);
      const desktopPid = getApprovalReadyPid();
      const gateable =
        approvalMode !== 'off' && desktopPid ? classifyGateableTool(mapped.tool, args, approvalMode, policy) : null;

      let deferredToApp = false;
      if (gateable) {
        // Persist waiting state first so Pet/Sidebar reflect live awaiting status
        next.pendingTool = null;
        writeAtomic(STATE_PATH, next);

        const reqId = `${now}-${process.pid}-${Math.random().toString(36).slice(2, 6)}`;
        finalDecision = await waitForPetApproval(
          {
            id: reqId,
            kind: gateable.kind,
            riskTag: gateable.riskTag || '',
            tool: gateable.tool,
            summary: gateable.summary,
            detail: gateable.detail,
            target: mapped.target || gateable.tool,
            cwd: next.cwd || '',
            conversationId: next.conversationId || '',
            createdAt: now,
            expiresAt: now + APPROVAL_WAIT_MS,
          },
          desktopPid
        );
        deferredToApp = Boolean(finalDecision.deferredToApp);
        if (finalDecision.persistAlwaysAllow) {
          saveAlwaysAllowGrant(gateable);
        }

        // Re-read state after up-to-55s approval wait so concurrent Stop/PostToolUse updates are never clobbered
        const latest = readJsonSafe(STATE_PATH);
        if (latest && typeof latest === 'object') {
          const hadNewerEvent = Number(latest.updatedAt || 0) > now;
          Object.assign(next, latest);
          if (hadNewerEvent && latest.event && latest.event !== 'PreToolUse') {
            next.pendingTool = null;
          }
        }
      }

      const afterNow = Date.now();
      if (finalDecision.decision === 'deny') {
        next.updatedAt = afterNow;
        next.action = 'FAILED';
        next.phase = 'error';
        next.hasError = true;
        next.until = afterNow + 3200;
        next.pendingTool = null;
      } else {
        const category = classifyAttentionCategory(mapped.tool, args, deferredToApp, payload.workspacePaths, policy);
        next.updatedAt = afterNow;
        next.until = afterNow + mapped.durationMs;
        const detailCand = (() => {
          if (Array.isArray(args.questions) && args.questions.length > 0) {
            return args.questions
              .map((q) => q?.question || '')
              .filter(Boolean)
              .join(' · ');
          }
          if (args.Prompt) return String(args.Prompt);
          if (args.Task) return String(args.Task);
          if (args.Url || args.url) return String(args.Url || args.url);
          if (Array.isArray(args.Paths) && args.Paths.length > 0) return args.Paths.join(', ');
          return String(
            args.CommandLine || args.command || args.Path || args.TargetFile || args.question || ''
          );
        })();
        next.pendingTool =
          category === 'silent'
            ? null
            : {
                id: String(payload?.toolCall?.id || next.eventId),
                tool: String(mapped.tool || '').replace(/^default_api:/i, ''),
                target: mapped.target || String(mapped.tool || ''),
                detail: detailCand.trim().slice(0, 320),
                category,
                startedAt: afterNow,
                deferredToApp,
              };
      }
    }

    writeAtomic(STATE_PATH, next);
    await pushHookEventOverIpc(next);
  } catch {
    finalDecision = isPreTool ? { decision: 'ask', reason: 'Hook error — deferred to IDE approval.' } : { decision: 'allow' };
  } finally {
    emitResult(isPreTool, finalDecision);
  }
});

setTimeout(() => {
  if (!raw && process.stdin.isTTY) {
    emitResult(isPreToolArg);
    process.exit(0);
  }
}, 250).unref();
