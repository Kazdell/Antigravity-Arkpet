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
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const eventArg = process.argv[2] || '';
const isPreToolArg = eventArg === 'PreToolUse';

const THIS_DIR = dirname(fileURLToPath(import.meta.url));
const PLUGIN_ROOT = resolve(THIS_DIR, '..');
const DATA_DIR = join(homedir(), '.gemini', 'antigravity-pet-monitor');
const AGY_CONFIG_PATH = join(homedir(), '.gemini', 'config', 'config.json');
const AGY_PROJECTS_DIR = join(homedir(), '.gemini', 'config', 'projects');
const APPROVALS_DIR = join(DATA_DIR, 'approvals');
const APPROVAL_READY_PATH = join(APPROVALS_DIR, '.ready');
const IPC_INFO_PATH = join(DATA_DIR, 'ipc.json');
const STATE_PATH = join(DATA_DIR, 'hook-state.json');
const SETTINGS_PATH = join(DATA_DIR, 'settings.json');
const DESKTOP_PID_PATH = join(DATA_DIR, 'desktop-pet.pid');

const APPROVAL_WAIT_MS = 55_000;
const APPROVAL_POLL_MS = 80;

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

function readJsonSafe(filePath) {
  try {
    return JSON.parse(readFileSync(filePath, 'utf8'));
  } catch {
    return {};
  }
}

function sleepSync(ms) {
  try {
    Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
  } catch {
    const end = Date.now() + ms;
    while (Date.now() < end) { /* busy fallback */ }
  }
}

function writeAtomic(filePath, data) {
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

function unlinkSafe(filePath) {
  try {
    if (existsSync(filePath)) unlinkSync(filePath);
  } catch {
    // Best-effort cleanup
  }
}

function isPidAlive(pid) {
  if (!pid || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

function readIpcInfo() {
  try {
    if (!existsSync(IPC_INFO_PATH)) return null;
    const parsed = JSON.parse(readFileSync(IPC_INFO_PATH, 'utf8'));
    if (!parsed || !parsed.port || !parsed.token || !isPidAlive(parsed.pid)) return null;
    return parsed;
  } catch {
    return null;
  }
}

function pushHookEventOverIpc(hookState) {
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

function getApprovalReadyPid() {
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

function getAliveDesktopPid() {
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

function ensureDesktopPetStarted() {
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

function parseToolArgs(payload) {
  const args =
    payload?.toolCall?.arguments ||
    payload?.toolCall?.args ||
    payload?.toolCall?.input ||
    payload?.toolInput ||
    null;
  if (typeof args === 'string') {
    try {
      const parsed = JSON.parse(args);
      return parsed && typeof parsed === 'object' ? parsed : {};
    } catch {
      return {};
    }
  }
  return args && typeof args === 'object' ? args : {};
}

function extractCompactTarget(args, toolName) {
  const pathCand =
    args.Path || args.path || args.TargetFile || args.file_path || args.FilePath || args.AbsolutePath || '';
  if (typeof pathCand === 'string' && pathCand.trim()) {
    const base = basename(pathCand.trim().replace(/[/\\]+$/, ''));
    return base.length > 26 ? `${base.slice(0, 24)}…` : base;
  }

  const cmdCand = args.toolSummary || args.CommandLine || args.command || args.query || args.Query || '';
  if (typeof cmdCand === 'string' && cmdCand.trim()) {
    const clean = cmdCand.trim().replace(/\s+/g, ' ');
    return clean.length > 26 ? `${clean.slice(0, 24)}…` : clean;
  }
  return toolName ? toolName.replace(/^default_api:/, '') : '';
}

function classifyToolPhase(toolName) {
  const lower = String(toolName || '').toLowerCase();
  if (/(edit|write|patch|replace|create|format|multi_replace)/.test(lower)) {
    return { action: 'REVIEW', phase: 'editing' };
  }
  if (/(read_file|view_file|view_code|view_file_outline|read)/.test(lower)) {
    return { action: 'REVIEW', phase: 'reading' };
  }
  if (/(search|grep|find|list|glob|web|browser|inspect|marketplace)/.test(lower)) {
    return { action: 'RUNNING', phase: 'searching' };
  }
  if (/(run_command|exec|bash|cmd|shell|command|build|test|swarm|workflow)/.test(lower)) {
    return { action: 'RUNNING', phase: 'running' };
  }
  return { action: 'REVIEW', phase: 'editing' };
}

const RISKY_CMD_RULES = [
  { tag: 'delete', re: /\brm\s+(-[a-zA-Z]*[rf][a-zA-Z]*\b|--recursive\b|--force\b)|\brmdir\s+\/s\b|\bdel\s+\/[fqs]|\bremove-item\b[^\n]*-(recurse|force)\b|\bclear-content\b/i },
  { tag: 'git', re: /\bgit\s+(push\b|reset\s+--hard\b|clean\s+-[a-z]*f|rebase\b|branch\s+-D\b|tag\s+-d\b|checkout\s+--\s+\.)/i },
  { tag: 'deploy', re: /\b(npm|pnpm|yarn|bun|cargo)\s+publish\b|\btwine\s+upload\b|\bdocker\s+(push|system\s+prune|rm\s+-f)\b|\b(kubectl|helm)\s+(apply|delete|uninstall|rollback)\b|\bterraform\s+(apply|destroy)\b|\b(vercel|wrangler|flyctl|netlify|firebase)\s+deploy\b|\bgh\s+(pr\s+merge|release\s+(create|delete)|repo\s+delete)\b/i },
  { tag: 'database', re: /\b(drop\s+(table|database|schema|index)|truncate\s+table|delete\s+from)\b|\bprisma\s+(migrate\s+(deploy|reset)|db\s+push\s+--force-reset)\b|\balembic\s+downgrade\b/i },
  { tag: 'system', re: /\b(curl|wget|irm|invoke-restmethod|invoke-webrequest)\b[^\n|]*\|\s*(sh|bash|zsh|pwsh|powershell|iex|invoke-expression)\b|\b(sudo|runas|diskpart|reg\s+delete|sc\s+delete|bcdedit|shutdown|restart-computer|stop-computer)\b|-verb\s+runas\b|\bchmod\s+777\b/i },
];

const RISKY_MCP_RE = /^(delete_|remove_|drop_|destroy_|purge_|wipe_|send_|publish_|deploy_|push_|merge_|charge_|refund_|transfer_|revoke_|terminate_|kill_)/i;

function resolveApprovalMode(cfg) {
  const mode = String(cfg?.petApprovalMode || '').toLowerCase();
  if (mode === 'auto' || mode === 'risky' || mode === 'all' || mode === 'off') return mode;
  if (cfg?.petApprovalEnabled === false) return 'off';
  return 'auto';
}

function decodeFolderUri(uri) {
  try {
    let s = decodeURIComponent(String(uri || '').trim());
    if (s.toLowerCase().startsWith('file:///')) s = s.slice(8);
    return resolve(s).replace(/[\\/]+$/, '').toLowerCase();
  } catch {
    return '';
  }
}

/**
 * Reads Antigravity's official global & project permission settings (read-only)
 * so "auto" mode adapts live to Turbo vs Review/Strict & user allow/deny lists.
 */
function readAntigravityPolicy(workspacePaths) {
  const globalCfg = readJsonSafe(AGY_CONFIG_PATH);
  const us = globalCfg?.userSettings && typeof globalCfg.userSettings === 'object' ? globalCfg.userSettings : {};
  const preset = String(us.permissionPreset || '').toUpperCase();
  const autoExec = String(us.autoExecutionPolicy || '').toUpperCase();
  let isTurbo = preset.includes('TURBO') || (!preset && autoExec.includes('EAGER'));
  let nonWsAsk = String(us.nonWorkspaceFileAccessPolicy || '').toUpperCase().includes('ASK');

  const allow = Array.isArray(us.globalPermissionGrants?.allow) ? [...us.globalPermissionGrants.allow] : [];
  const deny = Array.isArray(us.globalPermissionGrants?.deny) ? [...us.globalPermissionGrants.deny] : [];

  // Merge matching project grants if workspacePaths matches a configured project
  const wsNorms = Array.isArray(workspacePaths)
    ? workspacePaths.map((p) => resolve(String(p)).replace(/[\\/]+$/, '').toLowerCase())
    : [];
  if (wsNorms.length > 0 && existsSync(AGY_PROJECTS_DIR)) {
    try {
      for (const fname of readdirSync(AGY_PROJECTS_DIR)) {
        if (!fname.endsWith('.json')) continue;
        const proj = readJsonSafe(join(AGY_PROJECTS_DIR, fname));
        const resources = proj?.projectResources?.resources;
        if (!Array.isArray(resources)) continue;
        const matched = resources.some((r) => {
          const uri = r?.folderUri || r?.gitFolder?.folderUri || '';
          const norm = decodeFolderUri(uri);
          return norm && wsNorms.some((w) => w === norm || w.startsWith(`${norm}\\`) || w.startsWith(`${norm}/`));
        });
        if (!matched) continue;
        const pg = proj?.permissionGrants?.permissionGrants || proj?.permissionGrants || {};
        if (Array.isArray(pg.allow)) allow.push(...pg.allow);
        if (Array.isArray(pg.deny)) deny.push(...pg.deny);
        if (!preset && proj?.settings?.autoExecutionPolicy) {
          isTurbo = String(proj.settings.autoExecutionPolicy).toUpperCase().includes('EAGER');
        }
        break;
      }
    } catch {
      // Ignore unreadable project file
    }
  }

  return { isTurbo, nonWsAsk, preset, allow, deny };
}

function extractGrantEntries(list, prefix) {
  const out = [];
  const head = `${prefix}(`;
  for (const item of list) {
    if (typeof item !== 'string') continue;
    if (item.startsWith(head) && item.endsWith(')')) {
      const inner = item.slice(head.length, -1).trim();
      if (inner) out.push(inner);
    }
  }
  return out;
}

function matchCommandGrant(cmd, grantList, isDeny) {
  const entries = extractGrantEntries(grantList, 'command');
  if (entries.length === 0) return '';
  if (isDeny) {
    const segments = cmd
      .split(/&&|\|\||[;|\r\n]+/)
      .map((s) => s.trim().replace(/^&\s*/, '').toLowerCase())
      .filter(Boolean);
    for (const seg of segments) {
      for (const pat of entries) {
        const p = pat.toLowerCase();
        if (seg === p || seg.startsWith(`${p} `) || seg.startsWith(`${p}\t`)) {
          return pat;
        }
      }
    }
    return '';
  }
  // Allow check: never auto-allow chained multi-command strings by a single prefix
  const unquoted = cmd.replace(/'[^']*'|"([^"\\]|\\.)*"/g, ' ');
  if (/&&|\|\||[;|\r\n`]|(\$\()|<\(|>\(/.test(cmd) || /&/.test(unquoted)) return '';
  const norm = cmd.trim().replace(/^&\s*/, '').toLowerCase();
  for (const pat of entries) {
    const p = pat.toLowerCase();
    if (norm === p || norm.startsWith(`${p} `) || norm.startsWith(`${p}\t`)) {
      return pat;
    }
  }
  return '';
}

function matchMcpGrant(rawTool, grantList) {
  const entries = extractGrantEntries(grantList, 'mcp');
  if (entries.length === 0) return '';
  const normTool = String(rawTool || '').toLowerCase().replace(/^mcp_/, '').replace(/[:]/g, '/');
  for (const pat of entries) {
    const p = pat.toLowerCase();
    const pUnder = p.replace(/\//g, '_');
    if (normTool === p || normTool === pUnder || normTool.endsWith(`/${p}`) || normTool.endsWith(`_${pUnder}`)) {
      return pat;
    }
  }
  return '';
}

function detectCommandRisk(cmd) {
  for (const rule of RISKY_CMD_RULES) {
    if (rule.re.test(cmd)) return rule.tag;
  }
  return '';
}

/**
 * Mode A eligibility:
 * - "auto" (default): adapts live to Antigravity config.json (Turbo -> only deny-list /
 *   high-risk commands; Review/Strict -> any command/MCP not already in user allow-list).
 * - "risky": always gate only high-risk/destructive commands & MCP calls.
 * - "all": gate all terminal & mutating MCP calls.
 * - "off": never gate in PreToolUse (Mode B waiting alerts still work).
 */
function classifyGateableTool(toolName, args, mode, policy) {
  if (mode === 'off') return null;
  const raw = String(toolName || '').trim();
  const clean = raw.replace(/^default_api:/i, '');
  const lower = clean.toLowerCase();

  if (['run_command', 'bash', 'exec', 'shell', 'execute_command', 'terminal'].includes(lower)) {
    const cmd = String(args.CommandLine || args.command || args.cmd || '').trim();
    if (!cmd) return null;
    const riskTag = detectCommandRisk(cmd);
    const denyMatch = matchCommandGrant(cmd, policy.deny, true);

    if (mode === 'auto') {
      if (denyMatch) {
        return {
          kind: 'risky',
          riskTag: 'deny_rule',
          tool: clean,
          summary: String(args.toolSummary || '').trim() || `deny rule: ${denyMatch}`,
          detail: cmd.slice(0, 600),
        };
      }
      if (policy.isTurbo) {
        if (!riskTag) return null;
      } else if (matchCommandGrant(cmd, policy.allow, false)) {
        return null;
      }
    } else if (mode === 'risky' && !riskTag && !denyMatch) {
      return null;
    }

    return {
      kind: riskTag || denyMatch ? 'risky' : 'command',
      riskTag: riskTag || (denyMatch ? 'deny_rule' : ''),
      tool: clean,
      summary: String(args.toolSummary || '').trim() || (riskTag ? `risk:${riskTag}` : ''),
      detail: cmd.slice(0, 600),
    };
  }

  // External MCP tools
  const isMcp = lower.startsWith('mcp_') || (raw.includes(':') && !raw.toLowerCase().startsWith('default_api:'));
  if (isMcp) {
    const tail = lower.split(/[:/]/).pop() || lower;
    if (/^(get_|list_|read_|search_|find_|describe_|fetch_|check_|view_|inspect_|desktop_(status|windows|inspect_ui|observe)$)/.test(tail)) {
      return null;
    }
    const denyMcp = matchMcpGrant(raw, policy.deny);
    const allowMcp = matchMcpGrant(raw, policy.allow);
    if (mode === 'auto') {
      if (!denyMcp) {
        if (allowMcp) return null;
        if (policy.isTurbo && !RISKY_MCP_RE.test(tail)) return null;
      }
    } else if (mode === 'risky' && !denyMcp && !RISKY_MCP_RE.test(tail)) {
      return null;
    }
    let detail = '';
    try {
      detail = JSON.stringify(args, null, 2).slice(0, 500);
    } catch {
      detail = clean;
    }
    return {
      kind: 'mcp',
      riskTag: denyMcp ? 'deny_rule' : 'mcp',
      tool: clean,
      summary: clean,
      detail: detail && detail !== '{}' ? detail : clean,
    };
  }

  return null;
}

function isOutsideWorkspaces(filePath, workspacePaths) {
  if (!filePath || !Array.isArray(workspacePaths) || workspacePaths.length === 0) return false;
  const norm = (p) => resolve(String(p)).replace(/[\\/]+$/, '').toLowerCase();
  const target = norm(filePath);
  for (const ws of workspacePaths) {
    if (!ws) continue;
    const root = norm(ws);
    if (target === root || target.startsWith(`${root}\\`) || target.startsWith(`${root}/`)) {
      return false;
    }
  }
  return true;
}

/**
 * Mode B categorization: determines when Desktop Pet should show a waiting-for-approval
 * attention banner with 1-click focus to Antigravity.
 */
function classifyAttentionCategory(toolName, args, deferredToApp, workspacePaths, policy) {
  if (deferredToApp) return 'deferred';
  const clean = String(toolName || '').replace(/^default_api:/i, '').toLowerCase();

  if (clean === 'ask_question') return 'question';
  if (/(upload|file_chooser|set_input_files)/.test(clean)) return 'upload';
  if (clean === 'write_file' && args?.ArtifactMetadata?.RequestFeedback) return 'upload';
  if (clean.startsWith('browser_') || (clean === 'invoke_subagent' && String(args?.TypeName || '').toLowerCase() === 'browser')) {
    return 'browser';
  }
  if (clean === 'write_file' || clean === 'edit_file') {
    const p = args.Path || args.path || args.TargetFile || args.file_path || '';
    return policy?.nonWsAsk && isOutsideWorkspaces(p, workspacePaths) ? 'non_workspace' : 'silent';
  }
  if (['run_command', 'bash', 'exec', 'shell'].includes(clean) || clean.startsWith('mcp_')) {
    return 'native_confirm';
  }
  return 'silent';
}

function pruneStaleApprovalFiles(now) {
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

function waitForPetApprovalIpc(reqPayload, info) {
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
        if (dec === 'allow' || dec === 'deny' || dec === 'ask') {
          finish({
            decision: dec,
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

async function waitForPetApproval(reqPayload, desktopPid) {
  const ipc = readIpcInfo();
  if (ipc) {
    const ipcRes = await waitForPetApprovalIpc(reqPayload, ipc);
    if (ipcRes) return ipcRes;
  }
  return waitForPetApprovalFile(reqPayload, desktopPid);
}

function waitForPetApprovalFile(reqPayload, desktopPid) {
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
        if (dec === 'allow' || dec === 'deny' || dec === 'ask') {
          finish({
            decision: dec,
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

function mapEventToState(eventName, payload, args) {
  const toolName = String(payload?.toolCall?.name || '').trim();
  const target = extractCompactTarget(args, toolName);
  const hasError =
    Boolean(payload?.error) ||
    ['error', 'failed', 'interrupted'].includes(String(payload?.terminationReason || '').toLowerCase());

  if (eventName === 'SessionStart') {
    return { action: 'WAVING', phase: 'ready', tool: '', target: '', hasError: false, durationMs: 3500 };
  }
  if (eventName === 'PreInvocation') {
    return { action: 'WAITING', phase: 'thinking', tool: '', target: '', hasError: false, durationMs: 120_000 };
  }
  if (eventName === 'PreToolUse') {
    const cls = classifyToolPhase(toolName);
    return {
      action: cls.action,
      phase: cls.phase,
      tool: toolName,
      target,
      hasError: false,
      durationMs: 120_000,
    };
  }
  if (eventName === 'PostToolUse') {
    if (hasError) {
      return {
        action: 'FAILED',
        phase: 'error',
        tool: toolName,
        target,
        hasError: true,
        durationMs: 5500,
      };
    }
    return {
      action: 'WAITING',
      phase: 'tool_done',
      tool: toolName,
      target,
      hasError: false,
      durationMs: 60_000,
    };
  }
  if (eventName === 'PostInvocation') {
    return { action: 'WAITING', phase: 'thinking', tool: '', target: '', hasError: false, durationMs: 30_000 };
  }
  if (eventName === 'Stop') {
    if (hasError) {
      return { action: 'FAILED', phase: 'error', tool: '', target: '', hasError: true, durationMs: 5500 };
    }
    return { action: 'JUMPING', phase: 'done', tool: '', target: '', hasError: false, durationMs: 5000 };
  }
  return { action: 'IDLE', phase: 'idle', tool: '', target: '', hasError: false, durationMs: 1000 };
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
