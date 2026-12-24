/**
 * Zero-dependency approval policy, risk classification, and event-state mapping for hook-bridge.mjs.
 */
import { existsSync, readdirSync } from 'node:fs';
import { homedir } from 'node:os';
import { basename, join, resolve } from 'node:path';

import { ALWAYS_ALLOW_PATH, readJsonSafe, writeAtomic } from './hook-ipc.mjs';

const AGY_CONFIG_PATH = join(homedir(), '.gemini', 'config', 'config.json');
const AGY_PROJECTS_DIR = join(homedir(), '.gemini', 'config', 'projects');

const RISKY_CMD_RULES = [
  { tag: 'delete', re: /\brm\s+(-[a-zA-Z]*[rf][a-zA-Z]*\b|--recursive\b|--force\b)|\brmdir\s+\/s\b|\bdel\s+\/[fqs]|\bremove-item\b[^\n]*-(recurse|force)\b|\bclear-content\b/i },
  { tag: 'git', re: /\bgit\s+(push\b|reset\s+--hard\b|clean\s+-[a-z]*f|rebase\b|branch\s+-D\b|tag\s+-d\b|checkout\s+--\s+\.)/i },
  { tag: 'deploy', re: /\b(npm|pnpm|yarn|bun|cargo)\s+publish\b|\btwine\s+upload\b|\bdocker\s+(push|system\s+prune|rm\s+-f)\b|\b(kubectl|helm)\s+(apply|delete|uninstall|rollback)\b|\bterraform\s+(apply|destroy)\b|\b(vercel|wrangler|flyctl|netlify|firebase)\s+deploy\b|\bgh\s+(pr\s+merge|release\s+(create|delete)|repo\s+delete)\b/i },
  { tag: 'database', re: /\b(drop\s+(table|database|schema|index)|truncate\s+table|delete\s+from)\b|\bprisma\s+(migrate\s+(deploy|reset)|db\s+push\s+--force-reset)\b|\balembic\s+downgrade\b/i },
  { tag: 'system', re: /\b(curl|wget|irm|invoke-restmethod|invoke-webrequest)\b[^\n|]*\|\s*(sh|bash|zsh|pwsh|powershell|iex|invoke-expression)\b|\b(sudo|runas|diskpart|reg\s+delete|sc\s+delete|bcdedit|shutdown|restart-computer|stop-computer)\b|-verb\s+runas\b|\bchmod\s+777\b/i },
];

const RISKY_MCP_RE = /^(delete_|remove_|drop_|destroy_|purge_|wipe_|send_|publish_|deploy_|push_|merge_|charge_|refund_|transfer_|revoke_|terminate_|kill_)/i;

export function parseToolArgs(payload) {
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

export function extractCompactTarget(args, toolName) {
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

export function classifyToolPhase(toolName) {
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

export function resolveApprovalMode(cfg) {
  const mode = String(cfg?.petApprovalMode || '').toLowerCase();
  if (mode === 'auto' || mode === 'risky' || mode === 'all' || mode === 'off') return mode;
  if (cfg?.petApprovalEnabled === false) return 'off';
  return 'auto';
}

export function decodeFolderUri(uri) {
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
export function readAntigravityPolicy(workspacePaths) {
  const globalCfg = readJsonSafe(AGY_CONFIG_PATH);
  const us = globalCfg?.userSettings && typeof globalCfg.userSettings === 'object' ? globalCfg.userSettings : {};
  const preset = String(us.permissionPreset || '').toUpperCase();
  const autoExec = String(us.autoExecutionPolicy || '').toUpperCase();
  let isTurbo = preset.includes('TURBO') || (!preset && autoExec.includes('EAGER'));
  const nonWsAsk = String(us.nonWorkspaceFileAccessPolicy || '').toUpperCase().includes('ASK');

  const allow = Array.isArray(us.globalPermissionGrants?.allow) ? [...us.globalPermissionGrants.allow] : [];
  const deny = Array.isArray(us.globalPermissionGrants?.deny) ? [...us.globalPermissionGrants.deny] : [];
  const saved = readAlwaysAllowGrants();
  for (const c of saved.commands) allow.push(`command(${c})`);
  for (const m of saved.mcp) allow.push(`mcp(${m})`);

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

export function readAlwaysAllowGrants() {
  const raw = readJsonSafe(ALWAYS_ALLOW_PATH);
  const commands = Array.isArray(raw?.commands) ? raw.commands.filter((x) => typeof x === 'string' && x.trim()) : [];
  const mcp = Array.isArray(raw?.mcp) ? raw.mcp.filter((x) => typeof x === 'string' && x.trim()) : [];
  return { commands, mcp };
}

export function saveAlwaysAllowGrant(gateable) {
  if (!gateable || gateable.riskTag === 'deny_rule') return;
  const data = readAlwaysAllowGrants();
  if (gateable.kind === 'mcp') {
    const tool = String(gateable.tool || '').trim();
    if (!tool) return;
    if (!data.mcp.includes(tool)) {
      data.mcp.push(tool);
      if (data.mcp.length > 200) data.mcp.splice(0, data.mcp.length - 200);
      writeAtomic(ALWAYS_ALLOW_PATH, data);
    }
    return;
  }
  const cmd = String(gateable.detail || '').trim();
  if (!cmd) return;
  const isChained = /&&|\|\||[;|\r\n`]|(\$\()|<\(|>\(/.test(cmd);
  const prefix = isChained
    ? (cmd.length <= 160 ? cmd : '')
    : cmd.split(/\s+/).slice(0, 2).join(' ');
  if (!prefix) return;
  if (!data.commands.includes(prefix)) {
    data.commands.push(prefix);
    if (data.commands.length > 200) data.commands.splice(0, data.commands.length - 200);
    writeAtomic(ALWAYS_ALLOW_PATH, data);
  }
}

export function extractGrantEntries(list, prefix) {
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

export function matchCommandGrant(cmd, grantList, isDeny) {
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

export function matchMcpGrant(rawTool, grantList) {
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

export function detectCommandRisk(cmd) {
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
export function classifyGateableTool(toolName, args, mode, policy) {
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

export function isOutsideWorkspaces(filePath, workspacePaths) {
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
export function classifyAttentionCategory(toolName, args, deferredToApp, workspacePaths, policy) {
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

export function mapEventToState(eventName, payload, args) {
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
