//! Workspace projects, safe path resolution, hard-deny guardrails, and saved allow rules.

use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{ensure_array_mut, new_id, now_epoch_f64, AssistantStore};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SavedAllowRule {
    pub id: String,
    pub tool: String,
    pub target: String,
    pub cwd: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceProject {
    pub id: String,
    pub name: String,
    pub roots: Vec<String>,
    pub allow_workspace_write: bool,
    pub allow_workspace_shell: bool,
    pub saved_allow_rules: Vec<SavedAllowRule>,
    pub created_at: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathAccessVerdict {
    InsideWorkspace,
    OutsideWorkspace,
    HardDenied,
}

fn normalize_win_str(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        if !rest.starts_with("pipe\\") && rest != "pipe" && !rest.starts_with("unc\\") {
            return rest.to_string();
        }
    }
    s
}

/// `AppData\Local` holds browser profiles (Cookies/Login Data SQLite), `Packages` and local CLI tokens.
/// Only the user temp dir (`AppData\Local\Temp`) stays reachable.
fn is_appdata_local_denied(norm: &str) -> bool {
    const NEEDLE: &str = r"\appdata\local";
    let Some(pos) = norm.find(NEEDLE) else {
        return false;
    };
    let rest = &norm[pos + NEEDLE.len()..];
    if !(rest.is_empty() || rest.starts_with('\\')) {
        return false;
    }
    let after = rest.trim_start_matches('\\');
    !(after == "temp" || after.starts_with(r"temp\"))
}

/// Classifies writes to git metadata that can execute code or redirect remotes.
pub fn path_git_write_guard(p: &Path) -> Option<&'static str> {
    let s = normalize_win_str(p);
    if s.contains(r"\.git\hooks\") || s.ends_with(r"\.git\hooks") {
        return Some("git_hooks");
    }
    if s.ends_with(r"\.git\config") || s.contains(r"\.git\config\") {
        return Some("git_config");
    }
    None
}

/// Tools whose saved allow rules may use a `folder\*` prefix (never shell commands).
pub fn tool_supports_folder_rule(tool: &str) -> bool {
    matches!(
        tool.trim().to_ascii_lowercase().as_str(),
        "ws_list_dir"
            | "ws_read_file"
            | "ws_search_text"
            | "ws_read_batch"
            | "ws_write_file"
            | "ws_edit_file"
            | "ws_write_batch"
            | "ws_git_inspect"
            | "ws_undo_edit"
    )
}

fn is_secret_path_segment(part: &str) -> bool {
    if matches!(
        part,
        ".env.example" | ".env.sample" | ".env.template" | ".env.dist" | ".env.defaults"
    ) || part.ends_with(".env.example")
        || part.ends_with(".env.sample")
        || part.ends_with(".env.template")
        || part.ends_with(".env.dist")
        || part.ends_with(".env.defaults")
    {
        return false;
    }
    part == ".env"
        || part.starts_with(".env.")
        || part.ends_with(".env")
        || part.ends_with(".pem")
        || part.ends_with(".key")
        || part.ends_with(".p12")
        || part.ends_with(".pfx")
        || matches!(part, "id_rsa" | "id_ed25519" | "id_ecdsa")
}

/// Hard-deny sensitive system/credential paths regardless of workspace roots.
pub fn path_is_hard_denied(p: &Path) -> bool {
    let raw_norm = p.to_string_lossy().replace('/', "\\").to_ascii_lowercase();

    if raw_norm.starts_with(r"\\?\pipe\")
        || raw_norm == r"\\?\pipe"
        || raw_norm.starts_with(r"\\?\unc\")
        || raw_norm.starts_with(r"\\.\")
    {
        return true;
    }

    let stripped = if let Some(rest) = raw_norm.strip_prefix(r"\\?\") {
        rest
    } else if raw_norm.starts_with(r"\\") {
        return true;
    } else {
        raw_norm.as_str()
    };

    if stripped.contains(r"\.git\credentials")
        || stripped.contains(r"\appdata\roaming")
        || is_appdata_local_denied(stripped)
        || stripped.contains(r"\windows\")
        || stripped.ends_with(r"\windows")
        || stripped.contains(r"\program files")
    {
        return true;
    }

    for part in stripped.split('\\').filter(|s| !s.is_empty()) {
        if is_secret_path_segment(part) {
            return true;
        }
        if matches!(
            part,
            ".ssh"
                | ".aws"
                | ".gnupg"
                | crate::core::constants::ASSISTANT_FILE_NAME
                | crate::core::constants::IPC_FILE_NAME
                | crate::core::constants::PID_FILE_NAME
                | crate::core::constants::PET_CHAT_FILE_NAME
        ) {
            return true;
        }
    }

    false
}

fn find_existing_prefix_len(comps: &[Component<'_>]) -> usize {
    let mut existing_len = 0usize;
    for i in 1..=comps.len() {
        let prefix: PathBuf = comps[..i].iter().collect();
        if fs::symlink_metadata(&prefix).is_ok() {
            existing_len = i;
        } else if !matches!(comps[i - 1], Component::Prefix(_)) {
            break;
        }
    }
    existing_len
}

fn append_tail_components(resolved: &mut PathBuf, tail: &[Component<'_>]) -> Result<(), String> {
    for comp in tail {
        match comp {
            Component::Normal(seg) => resolved.push(seg),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err("path traversal ('..') in non-existent path segment is not allowed".to_string());
            }
            Component::Prefix(_) | Component::RootDir => {
                return Err("invalid path component in tail".to_string());
            }
        }
    }
    Ok(())
}

/// Resolve and classify a path against active workspace roots without following uncreated `..` escapes.
pub fn resolve_safe_path(raw: &str, active_roots: &[PathBuf]) -> Result<(PathBuf, PathAccessVerdict), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty path".to_string());
    }

    let raw_norm = trimmed.replace('/', "\\");
    if raw_norm.starts_with(r"\\") {
        return Err("UNC and device paths are not allowed".to_string());
    }

    let raw_path = Path::new(trimmed);
    let candidate = if raw_path.is_relative() {
        let base = active_roots
            .first()
            .ok_or_else(|| "no active workspace root for relative path".to_string())?;
        base.join(raw_path)
    } else {
        raw_path.to_path_buf()
    };

    let comps: Vec<Component<'_>> = candidate.components().collect();
    let existing_len = find_existing_prefix_len(&comps);
    if existing_len == 0 {
        return Err("no existing path ancestor found".to_string());
    }

    let prefix: PathBuf = comps[..existing_len].iter().collect();
    let mut resolved = fs::canonicalize(&prefix).map_err(|e| format!("failed to canonicalize ancestor: {e}"))?;
    append_tail_components(&mut resolved, &comps[existing_len..])?;

    if path_is_hard_denied(&resolved) {
        return Ok((resolved, PathAccessVerdict::HardDenied));
    }

    let resolved_key = normalize_win_str(&resolved);
    let resolved_path_key = Path::new(&resolved_key);

    for root in active_roots {
        let canon_root = fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        let root_key = normalize_win_str(&canon_root);
        if !root_key.is_empty() && resolved_path_key.starts_with(Path::new(&root_key)) {
            return Ok((resolved, PathAccessVerdict::InsideWorkspace));
        }
    }

    Ok((resolved, PathAccessVerdict::OutsideWorkspace))
}

pub fn default_workspace_cwd(active_roots: &[PathBuf]) -> Option<PathBuf> {
    active_roots
        .iter()
        .find(|p| p.is_dir())
        .cloned()
        .or_else(|| active_roots.first().cloned())
}

fn clean_root_path(folder: &str) -> Result<String, String> {
    let t = folder.trim();
    if t.is_empty() {
        return Err("folder path is required".to_string());
    }
    let p = Path::new(t);
    if !p.is_dir() {
        return Err("folder does not exist or is not a directory".to_string());
    }
    let canon = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let s = canon.to_string_lossy().to_string();
    Ok(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string())
}

fn normalize_match_str(s: &str) -> String {
    let trimmed = s.trim().replace('/', "\\").to_ascii_lowercase();
    trimmed.strip_prefix(r"\\?\").unwrap_or(&trimmed).to_string()
}

pub(super) fn parse_workspaces(data: &Value) -> Vec<WorkspaceProject> {
    data.get("workspaces")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| serde_json::from_value::<WorkspaceProject>(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn write_workspaces(data: &mut Value, list: &[WorkspaceProject]) {
    let Some(arr) = ensure_array_mut(data, "workspaces") else {
        return;
    };
    *arr = list
        .iter()
        .filter_map(|w| serde_json::to_value(w).ok())
        .collect();
}

impl AssistantStore {
    pub fn list_workspaces(&self) -> Vec<WorkspaceProject> {
        let guard = self.lock_inner();
        parse_workspaces(&guard.data)
    }

    pub fn active_workspace_id(&self) -> String {
        self.lock_inner()
            .data
            .get("activeWorkspaceId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    }

    pub fn active_workspace(&self) -> Option<WorkspaceProject> {
        let guard = self.lock_inner();
        let active_id = guard
            .data
            .get("activeWorkspaceId")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if active_id.is_empty() {
            return None;
        }
        parse_workspaces(&guard.data)
            .into_iter()
            .find(|w| w.id == active_id)
    }

    pub fn create_workspace(
        &self,
        name: &str,
        initial_root: Option<&str>,
    ) -> Result<WorkspaceProject, String> {
        let clean_name = name.trim();
        if clean_name.is_empty() {
            return Err("workspace name is required".to_string());
        }

        let mut roots = Vec::new();
        if let Some(raw_root) = initial_root.map(str::trim).filter(|s| !s.is_empty()) {
            roots.push(clean_root_path(raw_root)?);
        }

        let ws = WorkspaceProject {
            id: new_id("ws"),
            name: clean_name.to_string(),
            roots,
            allow_workspace_write: false,
            allow_workspace_shell: false,
            saved_allow_rules: Vec::new(),
            created_at: now_epoch_f64(),
        };

        self.mutate_and_save(|guard| {
            let mut list = parse_workspaces(&guard.data);
            list.push(ws.clone());
            write_workspaces(&mut guard.data, &list);
            guard.data["activeWorkspaceId"] = json!(ws.id);
            ((), true)
        });
        Ok(ws)
    }

    pub fn set_active_workspace(&self, id: &str) -> bool {
        let target_id = id.trim();
        self.mutate_and_save(|guard| {
            let exists = parse_workspaces(&guard.data).iter().any(|w| w.id == target_id);
            if !exists {
                return (false, false);
            }
            guard.data["activeWorkspaceId"] = json!(target_id);
            (true, true)
        })
    }

    /// Disable the currently active workspace so MCP tools operate with no active project.
    pub fn disable_active_workspace(&self) -> bool {
        self.mutate_and_save(|guard| {
            let prev = guard
                .data
                .get("activeWorkspaceId")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if prev.is_empty() {
                return (false, false);
            }
            guard.data["activeWorkspaceId"] = json!("");
            (true, true)
        })
    }

    /// Remove all saved allow rules from a workspace project.
    pub fn clear_saved_allow_rules(&self, id: &str) -> bool {
        let target_id = id.trim();
        self.mutate_and_save(|guard| {
            let mut list = parse_workspaces(&guard.data);
            let Some(ws) = list.iter_mut().find(|w| w.id == target_id) else {
                return (false, false);
            };
            if ws.saved_allow_rules.is_empty() {
                return (false, false);
            }
            ws.saved_allow_rules.clear();
            write_workspaces(&mut guard.data, &list);
            (true, true)
        })
    }

    pub fn delete_workspace(&self, id: &str) -> bool {
        let target_id = id.trim();
        self.mutate_and_save(|guard| {
            let mut list = parse_workspaces(&guard.data);
            let before = list.len();
            list.retain(|w| w.id != target_id);
            if list.len() == before {
                return (false, false);
            }
            write_workspaces(&mut guard.data, &list);
            let current_active = guard
                .data
                .get("activeWorkspaceId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if current_active == target_id {
                let next_active = list.first().map(|w| w.id.as_str()).unwrap_or("");
                guard.data["activeWorkspaceId"] = json!(next_active);
            }
            (true, true)
        })
    }

    pub fn add_workspace_root(&self, id: &str, folder: &str) -> Result<WorkspaceProject, String> {
        let clean = clean_root_path(folder)?;
        let clean_key = normalize_match_str(&clean);

        self.mutate_and_save(|guard| {
            let mut list = parse_workspaces(&guard.data);
            let Some(ws) = list.iter_mut().find(|w| w.id == id.trim()) else {
                return (Err("workspace not found".to_string()), false);
            };
            if !ws.roots.iter().any(|r| normalize_match_str(r) == clean_key) {
                ws.roots.push(clean);
            }
            let updated = ws.clone();
            write_workspaces(&mut guard.data, &list);
            (Ok(updated), true)
        })
    }

    pub fn remove_workspace_root(&self, id: &str, folder: &str) -> bool {
        let raw_key = normalize_match_str(folder);
        let canon_key = fs::canonicalize(folder.trim())
            .ok()
            .map(|p| normalize_match_str(&p.to_string_lossy()));
        self.mutate_and_save(|guard| {
            let mut list = parse_workspaces(&guard.data);
            let Some(ws) = list.iter_mut().find(|w| w.id == id.trim()) else {
                return (false, false);
            };
            let before = ws.roots.len();
            ws.roots.retain(|r| {
                let rk = normalize_match_str(r);
                rk != raw_key && canon_key.as_deref() != Some(rk.as_str())
            });
            if ws.roots.len() == before {
                return (false, false);
            }
            write_workspaces(&mut guard.data, &list);
            (true, true)
        })
    }

    pub fn rename_workspace(&self, id: &str, new_name: &str) -> Result<String, String> {
        let clean = new_name.trim();
        if clean.is_empty() {
            return Err("workspace name is required".to_string());
        }
        let capped: String = clean.chars().take(80).collect();
        self.mutate_and_save(|guard| {
            let mut list = parse_workspaces(&guard.data);
            let Some(ws) = list.iter_mut().find(|w| w.id == id.trim()) else {
                return (Err("workspace not found".to_string()), false);
            };
            ws.name = capped.clone();
            write_workspaces(&mut guard.data, &list);
            (Ok(capped.clone()), true)
        })
    }

    pub fn update_workspace_flags(
        &self,
        id: &str,
        allow_write: Option<bool>,
        allow_shell: Option<bool>,
    ) -> bool {
        self.mutate_and_save(|guard| {
            let mut list = parse_workspaces(&guard.data);
            let Some(ws) = list.iter_mut().find(|w| w.id == id.trim()) else {
                return (false, false);
            };
            if let Some(w) = allow_write {
                ws.allow_workspace_write = w;
            }
            if let Some(s) = allow_shell {
                ws.allow_workspace_shell = s;
            }
            write_workspaces(&mut guard.data, &list);
            (true, true)
        })
    }

    pub fn add_saved_allow_rule(
        &self,
        id: &str,
        tool: &str,
        target: &str,
        cwd: &str,
    ) -> Result<SavedAllowRule, String> {
        let clean_tool = tool.trim();
        if clean_tool.is_empty() {
            return Err("tool name is required".to_string());
        }
        let clean_target = target.trim();
        if clean_target.is_empty() {
            return Err("target required".to_string());
        }
        let clean_cwd = cwd.trim();
        if clean_tool.eq_ignore_ascii_case("ws_run_command") && clean_cwd.is_empty() {
            return Err("cwd required for ws_run_command".to_string());
        }
        let rule = SavedAllowRule {
            id: new_id("rule"),
            tool: clean_tool.to_string(),
            target: clean_target.to_string(),
            cwd: clean_cwd.to_string(),
        };

        self.mutate_and_save(|guard| {
            let mut list = parse_workspaces(&guard.data);
            let Some(ws) = list.iter_mut().find(|w| w.id == id.trim()) else {
                return (Err("workspace not found".to_string()), false);
            };
            ws.saved_allow_rules.push(rule.clone());
            write_workspaces(&mut guard.data, &list);
            (Ok(rule), true)
        })
    }

    pub fn remove_saved_allow_rule(&self, id: &str, rule_id: &str) -> bool {
        self.mutate_and_save(|guard| {
            let mut list = parse_workspaces(&guard.data);
            let Some(ws) = list.iter_mut().find(|w| w.id == id.trim()) else {
                return (false, false);
            };
            let before = ws.saved_allow_rules.len();
            ws.saved_allow_rules.retain(|r| r.id != rule_id.trim());
            if ws.saved_allow_rules.len() == before {
                return (false, false);
            }
            write_workspaces(&mut guard.data, &list);
            (true, true)
        })
    }

    pub fn matches_saved_allow(&self, id: &str, tool: &str, target: &str, cwd: &str) -> bool {
        let guard = self.lock_inner();
        let list = parse_workspaces(&guard.data);
        let Some(ws) = list.iter().find(|w| w.id == id.trim()) else {
            return false;
        };
        let tool_t = tool.trim();
        let target_norm = normalize_match_str(target);
        let cwd_norm = normalize_match_str(cwd);

        ws.saved_allow_rules.iter().any(|r| {
            let tool_ok = r.tool.eq_ignore_ascii_case(tool_t);
            let rt = r.target.trim();
            let prefix_allowed = tool_supports_folder_rule(tool_t);
            let folder_match = if prefix_allowed {
                rt.strip_suffix("\\*")
                    .or_else(|| rt.strip_suffix("/*"))
                    .map(normalize_match_str)
                    .is_some_and(|prefix_norm| {
                        !prefix_norm.is_empty()
                            && Path::new(&target_norm).starts_with(Path::new(&prefix_norm))
                    })
            } else {
                false
            };
            let target_ok = !rt.is_empty()
                && (rt == "*" || normalize_match_str(rt) == target_norm || folder_match);
            let rc = r.cwd.trim();
            let cwd_ok = if tool_t.eq_ignore_ascii_case("ws_run_command") {
                !rc.is_empty() && !cwd_norm.is_empty() && normalize_match_str(rc) == cwd_norm
            } else {
                rc.is_empty() || rc == "*" || normalize_match_str(rc) == cwd_norm
            };
            tool_ok && target_ok && cwd_ok
        })
    }
}
