//! Code Mode `.d.ts` catalog and OAuth scope-filtered search for `mcp_search`.
//!
//! All returned documentation is kept compact (`< 2 KB` total) and accompanied by a
//! pure ES2023 JavaScript example (no TypeScript syntax).

use serde_json::{json, Value};

const MAX_DTS_BYTES: usize = 1320;
const MAX_TOTAL_TEXT_BYTES: usize = 1850;

#[derive(Clone, Copy)]
enum ScopeRule {
    /// Allowed for `pet:read` or `pet:write` (read-only pet data only).
    PetRead,
    /// Requires `pet:write` (or an explicit namespace scope).
    WriteOr(&'static str),
}

impl ScopeRule {
    fn is_allowed(self, scopes: &[String]) -> bool {
        match self {
            ScopeRule::PetRead => scopes.iter().any(|s| s == "pet:read" || s == "pet:write"),
            ScopeRule::WriteOr(extra) => scopes.iter().any(|s| s == "pet:write" || s == extra),
        }
    }
}

#[derive(Clone, Copy)]
struct MethodDoc {
    ns: &'static str,
    name: &'static str,
    sig: &'static str,
    keywords: &'static str,
    scope: ScopeRule,
}

const NAMESPACE_ORDER: [&str; 6] = ["ws", "jobs", "desktop", "pet", "bridge", "agy"];

const CATALOG: &[MethodDoc] = &[
    // ws
    MethodDoc {
        ns: "ws",
        name: "projectInfo",
        sig: "projectInfo(): {workspace:any};",
        keywords: "workspace root info project",
        scope: ScopeRule::WriteOr("ws:read"),
    },
    MethodDoc {
        ns: "ws",
        name: "list",
        sig: "list(a?:{path?:string,max_depth?:number}): {entries:any[]};",
        keywords: "dir directory files tree list",
        scope: ScopeRule::WriteOr("ws:read"),
    },
    MethodDoc {
        ns: "ws",
        name: "stat",
        sig: "stat(a:{path:string}): {exists:boolean,kind?:string,size?:number,mtime?:number,sha256?:string};",
        keywords: "stat metadata size mtime sha256 exists file",
        scope: ScopeRule::WriteOr("ws:read"),
    },
    MethodDoc {
        ns: "ws",
        name: "glob",
        sig: "glob(a:{pattern:string,path?:string,limit?:number}): {matches:any[]};",
        keywords: "glob pattern wildcard find files",
        scope: ScopeRule::WriteOr("ws:read"),
    },
    MethodDoc {
        ns: "ws",
        name: "readSpill",
        sig: "readSpill(a:{id:string,offset?:number,limit?:number}): {chunk:string,eof:boolean,nextOffset:number};",
        keywords: "spill payload large chunk offset read",
        scope: ScopeRule::WriteOr("ws:read"),
    },
    MethodDoc {
        ns: "ws",
        name: "read",
        sig: "read(a:{path:string,start_line?:number,end_line?:number}): {content:string};",
        keywords: "file read lines source code inspect",
        scope: ScopeRule::WriteOr("ws:read"),
    },
    MethodDoc {
        ns: "ws",
        name: "search",
        sig: "search(a:{query:string,path?:string,limit?:number}): {matches:any[]};",
        keywords: "grep find text search",
        scope: ScopeRule::WriteOr("ws:read"),
    },
    MethodDoc {
        ns: "ws",
        name: "readBatch",
        sig: "readBatch(a:{ops:any[]}): {results:any[]};",
        keywords: "batch multi read",
        scope: ScopeRule::WriteOr("ws:read"),
    },
    MethodDoc {
        ns: "ws",
        name: "edit",
        sig: "edit(a:{path:string,target:string,replacement:string}): {ok:boolean};",
        keywords: "patch replace modify file edit",
        scope: ScopeRule::WriteOr("ws:write"),
    },
    MethodDoc {
        ns: "ws",
        name: "write",
        sig: "write(a:{path:string,content:string}): {ok:boolean};",
        keywords: "create save overwrite file write",
        scope: ScopeRule::WriteOr("ws:write"),
    },
    MethodDoc {
        ns: "ws",
        name: "patch",
        sig: "patch(a:{path:string,diff:string,expectedSha256?:string}): {ok:boolean,hunksApplied:number,undoId?:string};",
        keywords: "unified diff hunk patch modify file",
        scope: ScopeRule::WriteOr("ws:write"),
    },
    MethodDoc {
        ns: "ws",
        name: "move",
        sig: "move(a:{from:string,to:string,overwrite?:boolean}): {ok:boolean,from:string,to:string};",
        keywords: "move rename file path",
        scope: ScopeRule::WriteOr("ws:write"),
    },
    MethodDoc {
        ns: "ws",
        name: "delete",
        sig: "delete(a:{path:string}): {ok:boolean,kind:string,undoId?:string};",
        keywords: "delete remove single file empty dir undo",
        scope: ScopeRule::WriteOr("ws:write"),
    },
    MethodDoc {
        ns: "ws",
        name: "writeBatch",
        sig: "writeBatch(a:{ops:any[]}): {results:any[]};",
        keywords: "batch multi write edit",
        scope: ScopeRule::WriteOr("ws:write"),
    },
    MethodDoc {
        ns: "ws",
        name: "runCommand",
        sig: "runCommand(a:{command:string,cwd?:string,output_mode?:\"head_tail\"|\"tail\"|\"grep\",pattern?:string}): {exitCode:number,stdout:string,stderr:string};",
        keywords: "shell powershell cmd cargo test build clippy run command",
        scope: ScopeRule::WriteOr("ws:write"),
    },
    MethodDoc {
        ns: "ws",
        name: "gitInspect",
        sig: "gitInspect(a:{action:\"status\"|\"diff\"|\"log\"|\"branch\"|\"show\",path?:string,staged?:boolean,stat_only?:boolean,file?:string,rev?:string,limit?:number}): {stdout:string,exitCode:number};",
        keywords: "git status diff log branch show inspect readonly",
        scope: ScopeRule::WriteOr("ws:read"),
    },
    MethodDoc {
        ns: "ws",
        name: "approvalStatus",
        sig: "approvalStatus(a:{id:string}): {ok:boolean,status:string,expiresInSecs?:number};",
        keywords: "approval pending broker status poll",
        scope: ScopeRule::WriteOr("ws:read"),
    },
    MethodDoc {
        ns: "ws",
        name: "undo",
        sig: "undo(a?:{op?:\"list\"|\"restore\",id?:string,path?:string,limit?:number}): {ok:boolean,entries?:any[]};",
        keywords: "undo restore backup revert snapshot edit history",
        scope: ScopeRule::WriteOr("ws:write"),
    },
    // jobs
    MethodDoc {
        ns: "jobs",
        name: "start",
        sig: "start(a:{command:string,cwd?:string,env?:Record<string,string>}): {jobId:string,status:string};",
        keywords: "async background long run test build job start",
        scope: ScopeRule::WriteOr("ws:write"),
    },
    MethodDoc {
        ns: "jobs",
        name: "poll",
        sig: "poll(a:{job_id:string,wait_secs?:number,cursor?:number}): {status:string,nextCursor:number,stdoutDelta:string,stderrDelta:string};",
        keywords: "async wait log delta output test poll job",
        scope: ScopeRule::WriteOr("ws:read"),
    },
    MethodDoc {
        ns: "jobs",
        name: "cancel",
        sig: "cancel(a:{job_id:string}): {ok:boolean};",
        keywords: "stop kill abort job cancel",
        scope: ScopeRule::WriteOr("ws:write"),
    },
    MethodDoc {
        ns: "jobs",
        name: "list",
        sig: "list(): {jobs:any[]};",
        keywords: "running background status job list",
        scope: ScopeRule::WriteOr("ws:read"),
    },
    // desktop
    MethodDoc {
        ns: "desktop",
        name: "status",
        sig: "status(): {state:string,remoteEnabled:boolean};",
        keywords: "screen remote control session desktop status",
        scope: ScopeRule::WriteOr("desktop:read"),
    },
    MethodDoc {
        ns: "desktop",
        name: "observe",
        sig: "observe(a?:{include_image?:boolean,auto_start?:boolean}): {envelope:any,windows:any[]};",
        keywords: "screenshot capture screen observe desktop",
        scope: ScopeRule::WriteOr("desktop:read"),
    },
    MethodDoc {
        ns: "desktop",
        name: "inspectUi",
        sig: "inspectUi(a?:{query?:string,role?:string}): {elements:any[]};",
        keywords: "uia dom button element inspect ui",
        scope: ScopeRule::WriteOr("desktop:read"),
    },
    MethodDoc {
        ns: "desktop",
        name: "windows",
        sig: "windows(a?:{query?:string}): {windows:any[]};",
        keywords: "hwnd list window desktop",
        scope: ScopeRule::WriteOr("desktop:read"),
    },
    MethodDoc {
        ns: "desktop",
        name: "session",
        sig: "session(a:{op:\"start\"|\"resume\"|\"stop\"|\"status\",observe?:boolean}): any;",
        keywords: "control start stop resume session desktop",
        scope: ScopeRule::WriteOr("desktop:write"),
    },
    MethodDoc {
        ns: "desktop",
        name: "act",
        sig: "act(a:{envelope:any,action?:any,semantic?:any}): any;",
        keywords: "click type key scroll drag desktop act",
        scope: ScopeRule::WriteOr("desktop:write"),
    },
    MethodDoc {
        ns: "desktop",
        name: "focusWindow",
        sig: "focusWindow(a:{query:string}): {ok:boolean};",
        keywords: "foreground activate focus window",
        scope: ScopeRule::WriteOr("desktop:write"),
    },
    MethodDoc {
        ns: "desktop",
        name: "openUrl",
        sig: "openUrl(a:{url:string}): {ok:boolean};",
        keywords: "browser launch open url",
        scope: ScopeRule::WriteOr("desktop:write"),
    },
    MethodDoc {
        ns: "desktop",
        name: "annotate",
        sig: "annotate(a:{shapes:any[],ttl_ms?:number}): {ok:boolean};",
        keywords: "overlay highlight box draw annotate",
        scope: ScopeRule::WriteOr("desktop:write"),
    },
    // pet
    MethodDoc {
        ns: "pet",
        name: "status",
        sig: "status(): {petId:string,mood:string};",
        keywords: "active character mood pet status",
        scope: ScopeRule::PetRead,
    },
    MethodDoc {
        ns: "pet",
        name: "list",
        sig: "list(a?:{query?:string,rarity?:number}): {pets:any[]};",
        keywords: "catalog search characters pet list",
        scope: ScopeRule::PetRead,
    },
    MethodDoc {
        ns: "pet",
        name: "notes",
        sig: "notes(a?:{query?:string,tag?:string}): {notes:any[]};",
        keywords: "personal memo list notes",
        scope: ScopeRule::PetRead,
    },
    MethodDoc {
        ns: "pet",
        name: "reminders",
        sig: "reminders(a?:{include_done?:boolean}): {reminders:any[]};",
        keywords: "schedule alarm timer reminders",
        scope: ScopeRule::PetRead,
    },
    MethodDoc {
        ns: "pet",
        name: "switch",
        sig: "switch(a:{query:string}): {ok:boolean};",
        keywords: "change character skin pet switch",
        scope: ScopeRule::WriteOr("pet:write"),
    },
    MethodDoc {
        ns: "pet",
        name: "notify",
        sig: "notify(a:{message:string,mood?:string,chime?:boolean}): {ok:boolean};",
        keywords: "bubble alert toast chime notify",
        scope: ScopeRule::WriteOr("pet:write"),
    },
    MethodDoc {
        ns: "pet",
        name: "addNote",
        sig: "addNote(a:{text:string,tag?:string,pinned?:boolean}): {ok:boolean};",
        keywords: "personal memo save create add note",
        scope: ScopeRule::WriteOr("pet:write"),
    },
    MethodDoc {
        ns: "pet",
        name: "deleteNote",
        sig: "deleteNote(a:{id:string}): {ok:boolean};",
        keywords: "personal memo remove delete note",
        scope: ScopeRule::WriteOr("pet:write"),
    },
    MethodDoc {
        ns: "pet",
        name: "setReminder",
        sig: "setReminder(a:{title:string,in_minutes?:number,due_iso?:string}): {ok:boolean};",
        keywords: "schedule alarm timer create set reminder",
        scope: ScopeRule::WriteOr("pet:write"),
    },
    MethodDoc {
        ns: "pet",
        name: "completeReminder",
        sig: "completeReminder(a:{id:string}): {ok:boolean};",
        keywords: "schedule alarm done finish complete reminder",
        scope: ScopeRule::WriteOr("pet:write"),
    },
    // bridge
    MethodDoc {
        ns: "bridge",
        name: "listTasks",
        sig: "listTasks(a?:{to?:string,status?:string}): {tasks:any[]};",
        keywords: "cross agent queue bridge list tasks",
        scope: ScopeRule::WriteOr("bridge:read"),
    },
    MethodDoc {
        ns: "bridge",
        name: "postTask",
        sig: "postTask(a:{to:string,title:string,body:string}): {id:string};",
        keywords: "cross agent dispatch send bridge post task",
        scope: ScopeRule::WriteOr("bridge:write"),
    },
    MethodDoc {
        ns: "bridge",
        name: "swarmState",
        sig: "swarmState(a?:{op?:\"read\"|\"claim\"|\"update\"|\"release\"|\"clear\",agent?:string,task?:string,files?:string[],status?:string,note?:string}): {entries?:any[],claimedFiles?:Record<string,string>};",
        keywords: "swarm state board multi agent claim files coordinate",
        scope: ScopeRule::WriteOr("bridge:read"),
    },
    MethodDoc {
        ns: "bridge",
        name: "replyTask",
        sig: "replyTask(a:{id:string,reply:string}): {ok:boolean};",
        keywords: "cross agent answer bridge reply task",
        scope: ScopeRule::WriteOr("bridge:write"),
    },
    // agy
    MethodDoc {
        ns: "agy",
        name: "listConversations",
        sig: "listConversations(): {conversations:any[]};",
        keywords: "antigravity ide chats agy conversations",
        scope: ScopeRule::WriteOr("agy:read"),
    },
    MethodDoc {
        ns: "agy",
        name: "ask",
        sig: "ask(a:{prompt:string,cwd?:string,mode?:string}): any;",
        keywords: "antigravity cli prompt subagent agy ask",
        scope: ScopeRule::WriteOr("agy:write"),
    },
];

fn tokenize(raw: &str) -> Vec<String> {
    raw.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

fn ns_rank(ns: &str) -> usize {
    NAMESPACE_ORDER
        .iter()
        .position(|&n| n == ns)
        .unwrap_or(NAMESPACE_ORDER.len())
}

fn score_entry(entry: &MethodDoc, tokens: &[String]) -> u32 {
    if tokens.is_empty() {
        return 1;
    }
    let name_l = entry.name.to_ascii_lowercase();
    let ns_l = entry.ns.to_ascii_lowercase();
    let kw_l = entry.keywords.to_ascii_lowercase();
    let mut score = 0u32;
    for tok in tokens {
        if ns_l == *tok {
            score += 6;
        }
        if name_l == *tok {
            score += 8;
        } else if name_l.contains(tok.as_str()) {
            score += 4;
        }
        if kw_l.split_whitespace().any(|w| w == tok) {
            score += 5;
        } else if kw_l.contains(tok.as_str()) {
            score += 2;
        }
    }
    score
}

fn pick_example(top_ns: Option<&str>) -> &'static str {
    match top_ns {
        Some("ws") | Some("jobs") => {
            "// Pure JS (ES2023) only — do NOT use TypeScript syntax\n// For commands > 10s, use api.jobs.start + api.jobs.poll.\nconst r = api.ws.runCommand({ command: \"cargo test --lib\", output_mode: \"tail\" });\nreturn { exitCode: r.exitCode, ok: r.exitCode === 0 };"
        }
        Some("desktop") => {
            "// Pure JS (ES2023) only — do NOT use TypeScript syntax\nconst st = api.desktop.status();\nreturn { state: st.state, remote: st.remoteEnabled };"
        }
        Some("pet") => {
            "// Pure JS (ES2023) only — do NOT use TypeScript syntax\nconst st = api.pet.status();\nconst notes = api.pet.notes({ limit: 5 });\nreturn { pet: st.petId, notes: notes.notes };"
        }
        Some("bridge") => {
            "// Pure JS (ES2023) only — do NOT use TypeScript syntax\nconst tasks = api.bridge.listTasks({ status: \"open\" });\nreturn { count: (tasks.tasks || []).length };"
        }
        Some("agy") => {
            "// Pure JS (ES2023) only — do NOT use TypeScript syntax\nconst convs = api.agy.listConversations();\nreturn { count: (convs.conversations || []).length };"
        }
        _ => "",
    }
}

/// Search compact `.d.ts` documentation for `mcp_execute`'s `api.*` SDK, filtered
/// strictly by OAuth `scopes` and capped under 2 KB.
pub fn mcp_search_docs(query: &str, category: Option<&str>, scopes: &[String]) -> Value {
    let cat_filter = category
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let tokens = tokenize(query);

    let mut scored: Vec<(u32, usize, &MethodDoc)> = CATALOG
        .iter()
        .enumerate()
        .filter(|(_, m)| m.scope.is_allowed(scopes))
        .filter(|(_, m)| {
            cat_filter
                .as_deref()
                .is_none_or(|c| m.ns.eq_ignore_ascii_case(c))
        })
        .filter_map(|(idx, m)| {
            let s = score_entry(m, &tokens);
            if s > 0 { Some((s, idx, m)) } else { None }
        })
        .collect();

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| ns_rank(a.2.ns).cmp(&ns_rank(b.2.ns)))
            .then_with(|| a.1.cmp(&b.1))
    });

    if scored.is_empty() {
        return json!({
            "ok": true,
            "mode": "js_es2023_only",
            "namespaces": [],
            "dts": "",
            "example": "",
            "truncated": false
        });
    }

    let top_ns = Some(scored[0].2.ns);
    let example = pick_example(top_ns);
    let dts_budget = MAX_DTS_BYTES.min(MAX_TOTAL_TEXT_BYTES.saturating_sub(example.len()));

    // Select entries in relevance order while respecting the byte budget.
    let mut chosen: Vec<&MethodDoc> = Vec::new();
    let mut used = "declare const api: {\n};\n".len();
    let mut seen_ns: Vec<&'static str> = Vec::new();
    let mut truncated = false;

    for (_, _, entry) in &scored {
        let ns_overhead = if seen_ns.contains(&entry.ns) {
            0
        } else {
            entry.ns.len() + 10
        };
        let line_cost = 4 + entry.sig.len() + 1;
        if used + ns_overhead + line_cost > dts_budget {
            truncated = true;
            break;
        }
        if !seen_ns.contains(&entry.ns) {
            seen_ns.push(entry.ns);
        }
        used += ns_overhead + line_cost;
        chosen.push(entry);
    }

    // Order namespaces canonically for clean `.d.ts` output.
    seen_ns.sort_by_key(|ns| ns_rank(ns));
    let mut dts = String::with_capacity(used + 32);
    dts.push_str("declare const api: {\n");
    for &ns in &seen_ns {
        dts.push_str("  ");
        dts.push_str(ns);
        dts.push_str(": {\n");
        for entry in chosen.iter().filter(|m| m.ns == ns) {
            dts.push_str("    ");
            dts.push_str(entry.sig);
            dts.push('\n');
        }
        dts.push_str("  };\n");
    }
    dts.push_str("};");

    json!({
        "ok": true,
        "mode": "js_es2023_only",
        "namespaces": seen_ns,
        "dts": dts,
        "example": example,
        "truncated": truncated
    })
}

/// Returns a concise signature + 1-line example for `tool_name` to guide JS callers on bad args (P05).
pub(super) fn tool_signature_hint(tool_name: &str) -> Option<String> {
    let (ns, name) = match tool_name {
        "ws_project_info" => ("ws", "projectInfo"),
        "ws_list_dir" => ("ws", "list"),
        "ws_stat" => ("ws", "stat"),
        "ws_glob" => ("ws", "glob"),
        "ws_read_spill" => ("ws", "readSpill"),
        "ws_read_file" => ("ws", "read"),
        "ws_search_text" => ("ws", "search"),
        "ws_read_batch" => ("ws", "readBatch"),
        "ws_edit_file" => ("ws", "edit"),
        "ws_write_file" => ("ws", "write"),
        "ws_write_batch" => ("ws", "writeBatch"),
        "ws_patch" => ("ws", "patch"),
        "ws_move" => ("ws", "move"),
        "ws_delete" => ("ws", "delete"),
        "ws_run_command" => ("ws", "runCommand"),
        "ws_git_inspect" => ("ws", "gitInspect"),
        "ws_undo_edit" => ("ws", "undo"),
        "ws_approval_status" => ("ws", "approvalStatus"),
        "ws_job_start" => ("jobs", "start"),
        "ws_job_poll" => ("jobs", "poll"),
        "ws_job_cancel" => ("jobs", "cancel"),
        "ws_job_list" => ("jobs", "list"),
        "desktop_status" => ("desktop", "status"),
        "desktop_observe" => ("desktop", "observe"),
        "desktop_inspect_ui" => ("desktop", "inspectUi"),
        "desktop_windows" => ("desktop", "windows"),
        "desktop_session" => ("desktop", "session"),
        "desktop_act" => ("desktop", "act"),
        "desktop_focus_window" => ("desktop", "focusWindow"),
        "desktop_open_url" => ("desktop", "openUrl"),
        "overlay_annotate" => ("desktop", "annotate"),
        "get_pet_status" => ("pet", "status"),
        "list_pets" => ("pet", "list"),
        "list_notes" => ("pet", "notes"),
        "add_note" => ("pet", "addNote"),
        "delete_note" => ("pet", "deleteNote"),
        "list_reminders" => ("pet", "reminders"),
        "set_reminder" => ("pet", "setReminder"),
        "complete_reminder" => ("pet", "completeReminder"),
        "switch_pet" => ("pet", "switch"),
        "notify_pet" => ("pet", "notify"),
        "bridge_list_tasks" => ("bridge", "listTasks"),
        "bridge_post_task" => ("bridge", "postTask"),
        "bridge_reply_task" => ("bridge", "replyTask"),
        "bridge_swarm_state" => ("bridge", "swarmState"),
        "agy_list_conversations" => ("agy", "listConversations"),
        "agy_ask" => ("agy", "ask"),
        _ => return None,
    };
    CATALOG
        .iter()
        .find(|d| d.ns == ns && d.name == name)
        .map(|d| format!("api.{}.{}", d.ns, d.sig))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scopes(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn test_ac6_pet_read_scope_hides_ws_and_desktop_and_mutating_pet() {
        let ro = scopes(&["pet:read"]);
        let all = mcp_search_docs("", None, &ro);
        assert_eq!(all["ok"], true);
        assert_eq!(all["mode"], "js_es2023_only");
        let ns: Vec<&str> = all["namespaces"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert_eq!(ns, vec!["pet"]);
        let dts = all["dts"].as_str().unwrap();
        assert!(dts.contains("status("));
        assert!(dts.contains("list("));
        assert!(dts.contains("notes("));
        assert!(dts.contains("reminders("));
        assert!(!dts.contains("switch("));
        assert!(!dts.contains("notify("));
        assert!(!dts.contains("addNote("));
        assert!(!dts.contains("deleteNote("));
        assert!(!dts.contains("setReminder("));
        assert!(!dts.contains("completeReminder("));
        assert!(!dts.contains("runCommand"));
        assert!(!dts.contains("write("));

        // Searching explicitly for ws or desktop with pet:read must return nothing.
        let ws_res = mcp_search_docs("ws run test", None, &ro);
        assert!(ws_res["namespaces"].as_array().unwrap().is_empty());
        assert_eq!(ws_res["dts"].as_str().unwrap(), "");

        let desk_res = mcp_search_docs("observe click", Some("desktop"), &ro);
        assert!(desk_res["namespaces"].as_array().unwrap().is_empty());
        assert_eq!(desk_res["dts"].as_str().unwrap(), "");
    }

    #[test]
    fn test_keyword_search_ws_run_test_under_2kb() {
        let rw = scopes(&["pet:read", "pet:write"]);
        let res = mcp_search_docs("ws run test", None, &rw);
        assert_eq!(res["ok"], true);
        assert_eq!(res["mode"], "js_es2023_only");

        let ns: Vec<&str> = res["namespaces"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(ns.contains(&"ws"), "expected ws in {ns:?}");
        assert!(ns.contains(&"jobs"), "expected jobs in {ns:?}");

        let dts = res["dts"].as_str().unwrap();
        let ex = res["example"].as_str().unwrap();
        assert!(dts.contains("runCommand("));
        assert!(dts.contains("start("));
        assert!(ex.contains("ES2023"));
        assert!(!ex.contains(": string"), "example must be pure JS, not TS");

        let total_text = dts.len() + ex.len();
        assert!(total_text < 2048, "text too large: {total_text} bytes");
        let serialized = res.to_string();
        assert!(serialized.len() < 2048, "json too large: {} bytes", serialized.len());
    }

    #[test]
    fn test_category_filter_and_size_cap() {
        let rw = scopes(&["pet:read", "pet:write"]);
        let res = mcp_search_docs("", Some("jobs"), &rw);
        let ns: Vec<&str> = res["namespaces"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert_eq!(ns, vec!["jobs"]);
        let dts = res["dts"].as_str().unwrap();
        for m in ["start(", "poll(", "cancel(", "list("] {
            assert!(dts.contains(m), "missing {m}");
        }

        // Unfiltered query across all 6 namespaces must still stay strictly < 2 KB.
        let full = mcp_search_docs("", None, &rw);
        let total = full["dts"].as_str().unwrap().len() + full["example"].as_str().unwrap().len();
        assert!(total < 2048, "unfiltered text exceeded 2 KB: {total}");
        assert!(full.to_string().len() < 2048, "unfiltered json exceeded 2 KB");

        // Empty scopes -> empty result.
        let none = mcp_search_docs("ws", None, &[]);
        assert!(none["namespaces"].as_array().unwrap().is_empty());
    }

    #[test]
    fn test_pet_note_and_reminder_mutations_require_write_scope() {
        let rw = scopes(&["pet:write"]);
        let res = mcp_search_docs("note reminder", Some("pet"), &rw);
        assert_eq!(res["ok"], true);
        let dts = res["dts"].as_str().unwrap();
        for m in [
            "addNote(",
            "deleteNote(",
            "setReminder(",
            "completeReminder(",
        ] {
            assert!(dts.contains(m), "expected {m} in pet write docs:\n{dts}");
        }
        assert!(res.to_string().len() < 2048);

        let ro = scopes(&["pet:read"]);
        let ro_res = mcp_search_docs("note reminder", Some("pet"), &ro);
        let ro_dts = ro_res["dts"].as_str().unwrap();
        for m in [
            "addNote(",
            "deleteNote(",
            "setReminder(",
            "completeReminder(",
        ] {
            assert!(!ro_dts.contains(m), "pet:read must not expose {m}");
        }
    }
}
