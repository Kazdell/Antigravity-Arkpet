//! Workspace & Shell MCP Tools with Project-Scoped Policy & Approval Gate.

pub(super) mod approval_broker;
mod cmd_tools;
pub(super) mod fs_extra;
pub(super) mod git_tools;
mod jobs;
pub(super) mod output_filter;
pub(super) mod patch_tool;
mod read_tools;
pub(super) mod safety;
mod search_rg;
mod undo_store;
mod write_tools;

pub(super) use jobs::JobManager;
pub(crate) use undo_store::lookup_undo_target_path;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use serde_json::{json, Map, Value};

use crate::core::assistant::WorkspaceProject;

use super::McpState;

pub(super) const SKIP_DIRS: &[&str] = &[".git", "node_modules", "target", "dist", "build"];
pub(super) const MAX_READ_FILE_BYTES: u64 = 2 * 1024 * 1024;

#[cfg(windows)]
pub(super) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Shared concurrency budget for synchronous (`ws_run_command`) + background (`ws_job_start`) processes.
pub(super) const MAX_HEAVY_CMD_INFLIGHT: usize = 12;

const PS5_UTF8_PREFIX: &str = "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; ";

pub(super) fn has_pwsh_in_path() -> bool {
    static HAS_PWSH: OnceLock<bool> = OnceLock::new();
    *HAS_PWSH.get_or_init(|| {
        let Some(path_var) = std::env::var_os("PATH") else {
            return false;
        };
        #[cfg(windows)]
        let exe_name = "pwsh.exe";
        #[cfg(not(windows))]
        let exe_name = "pwsh";

        std::env::split_paths(&path_var).any(|dir| dir.join(exe_name).is_file())
    })
}

/// Builds a PowerShell `Command` with UTF-8 / no-color hygiene.
/// IMPORTANT: Call this ONLY AFTER `authorize_command` has approved the raw `cmd_str`,
/// because the PowerShell 5.1 fallback prepends a `;`-delimited encoding preamble.
pub(super) fn build_shell_command(cmd_str: &str, exec_cwd: &Path) -> Command {
    let use_pwsh = has_pwsh_in_path();
    let (shell_bin, effective_cmd) = if use_pwsh {
        ("pwsh", cmd_str.to_string())
    } else {
        ("powershell", format!("{PS5_UTF8_PREFIX}{cmd_str}"))
    };

    let mut command = Command::new(shell_bin);
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", &effective_cmd])
        .current_dir(exec_cwd)
        .env("NO_COLOR", "1")
        .env("CARGO_TERM_COLOR", "never")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

pub(super) struct WsInflightGuard<'a>(&'a AtomicUsize);

impl Drop for WsInflightGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(super) struct OwnedWsInflightGuard(Arc<AtomicUsize>);

impl Drop for OwnedWsInflightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(super) fn try_acquire_ws_slot(
    counter: &AtomicUsize,
    limit: usize,
) -> Option<WsInflightGuard<'_>> {
    counter
        .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
            (cur < limit).then_some(cur + 1)
        })
        .ok()
        .map(|_| WsInflightGuard(counter))
}

pub(super) fn try_acquire_owned_ws_slot(
    counter: &Arc<AtomicUsize>,
    limit: usize,
) -> Option<OwnedWsInflightGuard> {
    counter
        .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
            (cur < limit).then_some(cur + 1)
        })
        .ok()
        .map(|_| OwnedWsInflightGuard(Arc::clone(counter)))
}

pub(super) fn truncate_chars(s: &str, max_chars: usize) -> (String, bool) {
    if let Some((idx, _)) = s.char_indices().nth(max_chars) {
        (s[..idx].to_string(), true)
    } else {
        (s.to_string(), false)
    }
}

pub(super) fn is_skipped_dir_name(name: &str) -> bool {
    SKIP_DIRS.iter().any(|d| name.eq_ignore_ascii_case(d))
}

pub(super) fn active_workspace_and_roots(
    state: &McpState,
) -> (Option<WorkspaceProject>, Vec<PathBuf>) {
    let ws = state.store.active_workspace();
    let roots = ws
        .as_ref()
        .map(|w| w.roots.iter().map(PathBuf::from).collect())
        .unwrap_or_default();
    (ws, roots)
}

pub(super) fn auth_err_verdict(err: &str) -> &'static str {
    if err.starts_with("ACCESS_DENIED:") {
        "denied"
    } else {
        "error"
    }
}

pub(super) fn workspace_tools_schema() -> Value {
    json!([
        {
            "name": "ws_project_info",
            "description": "Get the active Desktop Pet Workspace Project info (name, id, roots, permissions, saved allow rules).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "ws_list_dir",
            "description": "List files and directories inside a workspace folder (skips .git, node_modules, target, dist, build).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory path (defaults to active workspace first root)." },
                    "max_depth": { "type": "integer", "description": "Max recursion depth 1..=5 (default 2)." },
                    "limit": { "type": "integer", "description": "Max entries to return 1..=500 (default 200)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "ws_read_file",
            "description": "Read a UTF-8 text file with optional 1-based line range (capped at 400 lines / 24k chars).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path to read." },
                    "start_line": { "type": "integer", "description": "1-based start line (default 1)." },
                    "end_line": { "type": "integer", "description": "1-based inclusive end line." }
                },
                "required": ["path"],
                "additionalProperties": false
            }
        },
        {
            "name": "ws_search_text",
            "description": "Search for a text substring across files in a directory (skips .git, node_modules, target, dist, build).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Text substring to search for." },
                    "path": { "type": "string", "description": "Root directory or file to search (defaults to active workspace first root)." },
                    "case_sensitive": { "type": "boolean", "description": "Case-sensitive match (default false)." },
                    "limit": { "type": "integer", "description": "Max matching lines 1..=200 (default 50)." }
                },
                "required": ["query"],
                "additionalProperties": false
            }
        },
        {
            "name": "ws_write_file",
            "description": "Create or overwrite a UTF-8 file (creates parent directories if needed).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Target file path." },
                    "content": { "type": "string", "description": "Full UTF-8 content to write." }
                },
                "required": ["path", "content"],
                "additionalProperties": false
            }
        },
        {
            "name": "ws_edit_file",
            "description": "Replace exact target text(s) with replacement(s) in a single file. Pass either (target + replacement) or an edits array of multiple {target, replacement, replace_all} patches.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Target file path." },
                    "target": { "type": "string", "description": "Exact existing text to replace (single-edit mode)." },
                    "replacement": { "type": "string", "description": "Replacement text (single-edit mode)." },
                    "replace_all": { "type": "boolean", "description": "Replace all occurrences instead of requiring a unique match (default false)." },
                    "edits": {
                        "type": "array",
                        "description": "Ordered list of {target, replacement, replace_all?} edits applied sequentially to the file (1..=20).",
                        "items": {
                            "type": "object",
                            "properties": {
                                "target": { "type": "string" },
                                "replacement": { "type": "string" },
                                "replace_all": { "type": "boolean" }
                            },
                            "required": ["target", "replacement"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["path"],
                "additionalProperties": false
            }
        },
        {
            "name": "ws_read_batch",
            "description": "Batch up to 12 read-only workspace operations (project_info, list_dir, read_file, search_text) in a single MCP call to reduce round-trips and approval prompts.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "ops": {
                        "type": "array",
                        "description": "List of read operations (1..=12), each with 'op': 'project_info' | 'list_dir' | 'read_file' | 'search_text' plus that op's normal parameters.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "op": { "type": "string", "enum": ["project_info", "list_dir", "read_file", "search_text"] },
                                "path": { "type": "string" },
                                "max_depth": { "type": "integer" },
                                "limit": { "type": "integer" },
                                "start_line": { "type": "integer" },
                                "end_line": { "type": "integer" },
                                "query": { "type": "string" },
                                "case_sensitive": { "type": "boolean" }
                            },
                            "required": ["op"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["ops"],
                "additionalProperties": false
            }
        },
        {
            "name": "ws_write_batch",
            "description": "Batch up to 12 workspace file writes or edits ('write' | 'edit') in a single MCP call instead of prompting per file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "ops": {
                        "type": "array",
                        "description": "List of write/edit operations (1..=12), each with 'op': 'write' | 'edit', 'path', and write/edit fields.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "op": { "type": "string", "enum": ["write", "edit"] },
                                "path": { "type": "string" },
                                "content": { "type": "string" },
                                "target": { "type": "string" },
                                "replacement": { "type": "string" },
                                "replace_all": { "type": "boolean" },
                                "edits": {
                                    "type": "array",
                                    "items": {
                                        "type": "object",
                                        "properties": {
                                            "target": { "type": "string" },
                                            "replacement": { "type": "string" },
                                            "replace_all": { "type": "boolean" }
                                        },
                                        "required": ["target", "replacement"],
                                        "additionalProperties": false
                                    }
                                }
                            },
                            "required": ["op", "path"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["ops"],
                "additionalProperties": false
            }
        },
        {
            "name": "ws_run_command",
            "description": "Execute a PowerShell command (prefers pwsh 7+ if in PATH, falls back to PowerShell 5.1 with UTF-8 output) in a working directory (timeout <= 20s, smart head+tail/tail/grep output <= 16 KB, ANSI stripped by default). cwd defaults to the active workspace's first root unless overridden.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "PowerShell command to execute." },
                    "cwd": { "type": "string", "description": "Working directory (defaults to active workspace first root)." },
                    "timeout_secs": { "type": "integer", "description": "Timeout in seconds 1..=20 (default 15)." },
                    "output_mode": {
                        "type": "string",
                        "enum": ["head_tail", "tail", "grep"],
                        "description": "Output filtering mode: 'head_tail' (default: 2 KB head + 14 KB tail), 'tail' (last 16 KB), or 'grep' (case-insensitive substring/|-keyword match)."
                    },
                    "pattern": { "type": "string", "description": "Case-insensitive substring or '|'-separated keywords when output_mode is 'grep'." },
                    "context_lines": { "type": "integer", "description": "Context lines before/after each grep match 0..=20 (default 2)." },
                    "strip_ansi": { "type": "boolean", "description": "Strip ANSI escape sequences (default true)." }
                },
                "required": ["command"],
                "additionalProperties": false
            }
        },
        {
            "name": "ws_job_start",
            "description": "Start a long-running workspace command in the background (for builds/tests > 10s) with Job Object tree teardown. Returns jobId immediately (< 100ms). Poll progress via ws_job_poll and cancel via ws_job_cancel.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "PowerShell command to run in the background." },
                    "cwd": { "type": "string", "description": "Working directory (defaults to active workspace first root)." },
                    "env": {
                        "type": "object",
                        "description": "Optional whitelisted environment variables (only RUST_LOG, RUST_BACKTRACE, NO_COLOR, CI, FORCE_COLOR, CARGO_TERM_COLOR are permitted).",
                        "additionalProperties": { "type": "string" }
                    },
                    "output_mode": {
                        "type": "string",
                        "enum": ["head_tail", "tail", "grep"],
                        "description": "Reserved hint for output mode."
                    }
                },
                "required": ["command"],
                "additionalProperties": false
            }
        },
        {
            "name": "ws_job_poll",
            "description": "Long-poll a background workspace job until status changes or wait_secs elapses (1..=20s, default 12s). Pass cursor (nextCursor from previous poll) for delta output, or omit cursor to fetch tail_lines.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "job_id": { "type": "string", "description": "Background job ID returned by ws_job_start." },
                    "wait_secs": { "type": "integer", "description": "Max seconds to wait for status change 1..=20 (default 12)." },
                    "cursor": { "type": "integer", "description": "Monotonic byte offset cursor (nextCursor from prior poll) for delta stdout/stderr." },
                    "tail_lines": { "type": "integer", "description": "Number of tail lines when cursor is omitted 1..=2000 (default 100)." },
                    "max_chars": { "type": "integer", "description": "Max chars per stream 256..=32000 (default 16000)." }
                },
                "required": ["job_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "ws_job_cancel",
            "description": "Terminate a running background workspace job and its entire child process tree.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "job_id": { "type": "string", "description": "Background job ID to cancel." }
                },
                "required": ["job_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "ws_job_list",
            "description": "List active and recent background workspace jobs (retained for 15 minutes after completion).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "ws_git_inspect",
            "description": "Read-only Git inspection (status, diff, log, branch, show) with secret exclusions and no shell approval.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["status", "diff", "log", "branch", "show"] },
                    "path": { "type": "string" },
                    "staged": { "type": "boolean" },
                    "stat_only": { "type": "boolean" },
                    "file": { "type": "string" },
                    "rev": { "type": "string" },
                    "limit": { "type": "integer" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "ws_undo_edit",
            "description": "List or restore automatic pre-edit/pre-write workspace file snapshots (rolling 50 entries).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "op": { "type": "string", "enum": ["list", "restore"] },
                    "id": { "type": "string" },
                    "path": { "type": "string" },
                    "limit": { "type": "integer" }
                },
                "additionalProperties": false
            }
        }
    ])
}

#[cfg(test)]
pub(super) fn execute_workspace_tool(state: &McpState, name: &str, args: &Map<String, Value>) -> Value {
    let (res, target, verdict) = execute_workspace_tool_raw(state, name, args);
    state.record_tool_log(name, &target, verdict);
    res
}

pub(super) fn execute_workspace_tool_raw(
    state: &McpState,
    name: &str,
    args: &Map<String, Value>,
) -> (Value, String, &'static str) {
    let sid = safety::active_session_id_opt().unwrap_or_default();
    execute_workspace_tool_raw_with_session(state, name, args, &sid)
}

pub(super) fn execute_workspace_tool_raw_with_session(
    state: &McpState,
    name: &str,
    args: &Map<String, Value>,
    session_id: &str,
) -> (Value, String, &'static str) {
    let _session_guard = safety::SessionScopeGuard::enter(session_id);
    match name {
        "ws_project_info" => {
            let r = read_tools::tool_ws_project_info(state);
            let v = if r.get("ok") == Some(&Value::Bool(true)) { "auto" } else { "error" };
            (r, String::new(), v)
        }
        "ws_list_dir" => read_tools::tool_ws_list_dir(state, args),
        "ws_stat" => fs_extra::tool_ws_stat(state, args),
        "ws_glob" => fs_extra::tool_ws_glob(state, args),
        "ws_read_file" => read_tools::tool_ws_read_file(state, args),
        "ws_search_text" => read_tools::tool_ws_search_text(state, args),
        "ws_read_batch" => read_tools::tool_ws_read_batch(state, args),
        "ws_write_file" => write_tools::tool_ws_write_file(state, args),
        "ws_edit_file" => write_tools::tool_ws_edit_file(state, args),
        "ws_write_batch" => write_tools::tool_ws_write_batch(state, args),
        "ws_patch" => patch_tool::tool_ws_patch(state, args),
        "ws_move" => fs_extra::tool_ws_move(state, args),
        "ws_delete" => fs_extra::tool_ws_delete(state, args),
        "ws_git_inspect" => git_tools::tool_ws_git_inspect(state, args),
        "ws_undo_edit" => undo_store::tool_ws_undo_edit(state, args),
        "ws_run_command" => cmd_tools::tool_ws_run_command(state, args),
        "ws_job_start" => jobs::tool_ws_job_start(state, args),
        "ws_job_poll" => jobs::tool_ws_job_poll(state, args),
        "ws_job_cancel" => jobs::tool_ws_job_cancel(state, args),
        "ws_job_list" => jobs::tool_ws_job_list(state),
        "ws_approval_status" => {
            let id = args.get("approvalId").and_then(|v| v.as_str()).unwrap_or("").trim();
            let v = state.approval_broker.get_status_for_session(id, session_id);
            let st = if v.get("ok") == Some(&Value::Bool(true)) { "auto" } else { "error" };
            (v, id.to_string(), st)
        }
        _ => (
            json!({ "ok": false, "error": format!("Unknown workspace tool: {}", name) }),
            String::new(),
            "error",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::cmd_tools::run_powershell_bounded;
    use super::output_filter::{
        spawn_bounded_pipe_reader, OutputFilterOptions, PIPE_HEAD_BYTES, PIPE_RING_TAIL_BYTES,
    };
    use super::read_tools::search_dir_bounded;
    use super::*;
    use crate::bridges::mcp_server::McpPetCommand;
    use crate::core::assistant::{new_id, AssistantStore};
    use std::fs;
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    pub(super) fn setup_ws_test() -> (PathBuf, PathBuf, Arc<AssistantStore>, McpState, mpsc::Receiver<McpPetCommand>) {
        let base = std::env::temp_dir().join(format!("rust_pet_ws_test_{}", new_id("w")));
        let data_dir = base.join("data");
        let ws_dir = base.join("project");
        let _ = fs::create_dir_all(&data_dir);
        let _ = fs::create_dir_all(&ws_dir);
        let store = Arc::new(AssistantStore::load(&data_dir));
        let ws = store.create_workspace("TestProj", Some(&ws_dir.to_string_lossy())).unwrap();
        let _ = store.update_workspace_flags(&ws.id, Some(true), Some(true));
        let (tx, rx) = mpsc::channel();
        let state = McpState::new_for_test(Arc::clone(&store), tx);
        (base, ws_dir, store, state, rx)
    }

    #[test]
    fn test_workspace_file_tools_and_hard_deny() {
        let (base, ws_dir, _store, state, _rx) = setup_ws_test();

        let info = execute_workspace_tool(&state, "ws_project_info", &Map::new());
        assert_eq!(info["ok"], true);
        assert_eq!(info["hasActiveWorkspace"], true);

        let file_path = ws_dir.join("hello.txt");
        let mut wargs = Map::new();
        wargs.insert("path".into(), json!(file_path.to_string_lossy()));
        wargs.insert("content".into(), json!("line1\nhello world\nline3\n"));
        let wres = execute_workspace_tool(&state, "ws_write_file", &wargs);
        assert_eq!(wres["ok"], true);

        let mut eargs = Map::new();
        eargs.insert("path".into(), json!(file_path.to_string_lossy()));
        eargs.insert("target".into(), json!("hello world"));
        eargs.insert("replacement".into(), json!("rust pet"));
        let eres = execute_workspace_tool(&state, "ws_edit_file", &eargs);
        assert_eq!(eres["ok"], true);

        let mut rargs = Map::new();
        rargs.insert("path".into(), json!(file_path.to_string_lossy()));
        let rres = execute_workspace_tool(&state, "ws_read_file", &rargs);
        assert_eq!(rres["ok"], true);
        assert!(rres["content"].as_str().unwrap().contains("rust pet"));

        let mut sargs = Map::new();
        sargs.insert("query".into(), json!("rust pet"));
        let sres = execute_workspace_tool(&state, "ws_search_text", &sargs);
        assert_eq!(sres["ok"], true);
        assert_eq!(sres["count"], 1);

        let lres = execute_workspace_tool(&state, "ws_list_dir", &Map::new());
        assert_eq!(lres["ok"], true);
        assert!(lres["count"].as_u64().unwrap() >= 1);

        let env_path = ws_dir.join(".env");
        fs::write(&env_path, b"SECRET_TOKEN=top_secret_xyz").unwrap();

        let lres_with_env = execute_workspace_tool(&state, "ws_list_dir", &Map::new());
        assert_eq!(lres_with_env["ok"], true);
        let listed_paths: Vec<&str> = lres_with_env["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e.get("path").and_then(|v| v.as_str()))
            .collect();
        assert!(!listed_paths.contains(&".env"));

        let mut env_search = Map::new();
        env_search.insert("query".into(), json!("top_secret_xyz"));
        let env_sres = execute_workspace_tool(&state, "ws_search_text", &env_search);
        assert_eq!(env_sres["ok"], true);
        assert_eq!(env_sres["count"], 0);

        let mut deny_args = Map::new();
        deny_args.insert("path".into(), json!(env_path.to_string_lossy()));
        let deny_res = execute_workspace_tool(&state, "ws_read_file", &deny_args);
        assert_eq!(deny_res["ok"], false);
        assert!(deny_res["error"].as_str().unwrap().contains("ACCESS_DENIED"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_ws_search_dir_bounded_stops_at_max_files() {
        let base = std::env::temp_dir().join(format!("rust_pet_ws_budget_{}", new_id("b")));
        let _ = fs::create_dir_all(&base);
        for i in 0..6 {
            fs::write(base.join(format!("f{i}.txt")), "needle line\n").unwrap();
        }
        let (matches, scanned, exhausted) =
            search_dir_bounded(&base, "needle", "needle", false, 50, 3, Duration::from_secs(10));
        assert_eq!(scanned, 3);
        assert!(exhausted);
        assert_eq!(matches.len(), 3);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_spawn_bounded_pipe_reader_drains_past_cap_without_breaking_writer() {
        use std::io::Write;
        let (reader, mut writer) = std::io::pipe().unwrap();
        let (jh, buf) = spawn_bounded_pipe_reader(reader);
        let cap = PIPE_HEAD_BYTES + PIPE_RING_TAIL_BYTES;
        let total = cap + 16_384;
        let writer_jh = std::thread::spawn(move || {
            let payload = vec![b'A'; total];
            writer.write_all(&payload).unwrap();
        });
        writer_jh.join().unwrap();
        jh.join().unwrap();
        let g = buf.lock().unwrap();
        assert_eq!(g.total_bytes(), total);
        assert_eq!(g.retained_bytes(), cap);
        assert!(g.overflowed());
    }

    #[test]
    fn test_run_powershell_bounded_timeout_returns_error() {
        let cwd = std::env::temp_dir();
        let (res, verdict) = run_powershell_bounded(
            "Start-Sleep -Seconds 5",
            &cwd,
            &cwd.to_string_lossy(),
            1,
            "auto",
            &OutputFilterOptions::default(),
            None,
        );
        assert_eq!(res["ok"], false);
        assert_eq!(verdict, "timeout");
        assert!(res["error"].as_str().unwrap_or("").contains("timed out"));
    }

    #[test]
    fn test_m20_auto_background_adopts_running_command_without_killing() {
        let cwd = std::env::temp_dir();
        let mgr = JobManager::new();
        let inflight = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let slot = try_acquire_owned_ws_slot(&inflight, 4).expect("slot");
        let (res, verdict) = run_powershell_bounded(
            "Write-Output 'm20-before'; Start-Sleep -Milliseconds 1400; Write-Output 'm20-after'",
            &cwd,
            &cwd.to_string_lossy(),
            1,
            "auto",
            &OutputFilterOptions::default(),
            Some((&mgr, slot)),
        );
        assert_eq!(verdict, "auto");
        assert_eq!(res["ok"], true, "got: {res}");
        assert_eq!(res["backgrounded"], true, "got: {res}");
        let job_id = res["jobId"].as_str().expect("jobId").to_string();
        assert_eq!(res["status"], "running");
        assert_eq!(inflight.load(std::sync::atomic::Ordering::Acquire), 1);

        // Wait via Condvar-backed poll_job (deterministic, no sleep) so adopted job finishes naturally.
        let polled = mgr
            .poll_job(&job_id, None, 5, None, 100, 4096)
            .expect("poll adopted job");
        assert_eq!(polled["status"], "exited", "got: {polled}");
        assert!(
            polled["stdoutDelta"].as_str().unwrap_or("").contains("m20-after"),
            "adopted job should complete output without being killed: {polled}"
        );
        assert_eq!(inflight.load(std::sync::atomic::Ordering::Acquire), 0);
    }

    #[test]
    fn test_workspace_batch_read_edit_and_write() {
        let (base, ws_dir, _store, state, _rx) = setup_ws_test();
        let f1 = ws_dir.join("a.txt");
        let f2 = ws_dir.join("b.txt");
        let env_path = ws_dir.join(".env");
        fs::write(&env_path, b"SECRET=nope").unwrap();

        let mut wb = Map::new();
        wb.insert(
            "ops".into(),
            json!([
                { "op": "write", "path": f1.to_string_lossy(), "content": "alpha\nbeta\ngamma\n" },
                { "op": "write", "path": f2.to_string_lossy(), "content": "one two\n" },
                {
                    "op": "edit",
                    "path": f1.to_string_lossy(),
                    "edits": [
                        { "target": "alpha", "replacement": "ALPHA" },
                        { "target": "gamma", "replacement": "GAMMA" }
                    ]
                },
                { "op": "write", "path": env_path.to_string_lossy(), "content": "hack" }
            ]),
        );
        let wres = execute_workspace_tool(&state, "ws_write_batch", &wb);
        assert_eq!(wres["ok"], false);
        assert_eq!(wres["succeeded"], 3);
        assert_eq!(wres["failed"], 1);
        assert!(wres["results"][3]["error"].as_str().unwrap().contains("ACCESS_DENIED"));

        let mut rb = Map::new();
        rb.insert(
            "ops".into(),
            json!([
                { "op": "project_info" },
                { "op": "list_dir" },
                { "op": "read_file", "path": f1.to_string_lossy() },
                { "op": "search_text", "query": "ALPHA" },
                { "op": "read_file", "path": env_path.to_string_lossy() }
            ]),
        );
        let rres = execute_workspace_tool(&state, "ws_read_batch", &rb);
        assert_eq!(rres["ok"], true);
        assert_eq!(rres["succeeded"], 4);
        assert!(rres["results"][2]["content"].as_str().unwrap().contains("ALPHA\nbeta\nGAMMA"));
        assert!(rres["results"][4]["error"].as_str().unwrap().contains("ACCESS_DENIED"));

        let _ = fs::remove_dir_all(&base);
    }
}
