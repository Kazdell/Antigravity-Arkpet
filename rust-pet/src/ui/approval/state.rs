use std::sync::mpsc::Sender;

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    Allow,
    AllowAlways,
    AllowFolder,
    Deny,
    Ask,
}

impl ApprovalDecision {
    pub fn as_str(&self) -> &'static str {
        match self {
            ApprovalDecision::Allow => "allow",
            ApprovalDecision::AllowAlways => "allow_always",
            ApprovalDecision::AllowFolder => "allow_folder",
            ApprovalDecision::Deny => "deny",
            ApprovalDecision::Ask => "ask",
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct ApprovalCardOutcome {
    pub id: String,
    pub decision: ApprovalDecision,
    pub is_waiting: bool,
}

pub fn waiting_threshold_sec(category: &str) -> f64 {
    match category.trim().to_ascii_lowercase().as_str() {
        "deferred" => 0.8,
        "question" => 1.2,
        "upload" => 1.5,
        "non_workspace" => 2.0,
        "native_confirm" => 7.0,
        "browser" => 8.0,
        _ => 9999.0,
    }
}

pub fn detect_risk_tags(tool: &str, target: &str, detail: &str) -> Vec<&'static str> {
    let combined = format!(
        "{} {} {}",
        tool.to_ascii_lowercase(),
        target.to_ascii_lowercase(),
        detail.to_ascii_lowercase()
    );
    let mut tags = Vec::new();

    if ["rm ", "rm\t", "del ", "rmdir", "remove-item", "unlink", "shred", "wipe"]
        .iter()
        .any(|k| combined.contains(k))
    {
        tags.push("delete");
    }
    if [
        "drop table",
        "drop database",
        "truncate ",
        "delete from",
        "sqlite",
        "postgres",
        "mysql",
        "prisma migrate",
        "sql",
    ]
    .iter()
    .any(|k| combined.contains(k))
    {
        tags.push("database");
    }
    if [
        "reg ",
        "regedit",
        "sc ",
        "chmod",
        "chown",
        "sudo",
        "shutdown",
        "format ",
        "diskpart",
        "net user",
        "powershell -enc",
        "system32",
    ]
    .iter()
    .any(|k| combined.contains(k))
    {
        tags.push("system");
    }
    if ["deny", "blocked", "forbidden", "policy"]
        .iter()
        .any(|k| combined.contains(k))
    {
        tags.push("deny_rule");
    }
    if [
        "git push",
        "git reset --hard",
        "git rebase",
        "git clean -f",
        "git branch -d",
        "--force",
    ]
    .iter()
    .any(|k| combined.contains(k))
    {
        tags.push("git");
    }
    if [
        "deploy",
        "kubectl",
        "docker push",
        "terraform apply",
        "vercel",
        "wrangler publish",
        "helm ",
    ]
    .iter()
    .any(|k| combined.contains(k))
    {
        tags.push("deploy");
    }
    if combined.contains("mcp_")
        || combined.contains("mcp ")
        || tool.to_ascii_lowercase().starts_with("mcp")
    {
        tags.push("mcp");
    }

    tags
}

pub(super) fn should_auto_allow(enabled: bool, mode: &str, req: &Value) -> bool {
    if mode.eq_ignore_ascii_case("off") {
        return true;
    }
    if req.get("forcePrompt").and_then(|x| x.as_bool()).unwrap_or(false) {
        return false;
    }
    if !enabled || mode.eq_ignore_ascii_case("auto") || mode.eq_ignore_ascii_case("auto_allow") {
        return true;
    }
    if mode.eq_ignore_ascii_case("risky") || mode.eq_ignore_ascii_case("risky_only") {
        let kind = req.get("kind").and_then(|x| x.as_str()).unwrap_or("");
        let tool = req.get("tool").and_then(|x| x.as_str()).unwrap_or("");
        let target = req.get("target").and_then(|x| x.as_str()).unwrap_or("");
        let detail = req.get("detail").and_then(|x| x.as_str()).unwrap_or("");
        return kind != "risky" && detect_risk_tags(tool, target, detail).is_empty();
    }
    false
}

#[derive(Debug, Clone)]
pub(super) struct IpcQueuedReq {
    pub payload: Value,
    pub reply_tx: Sender<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CardMode {
    Hidden,
    Approval,
    Waiting,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_waiting_threshold_sec() {
        assert_eq!(waiting_threshold_sec("deferred"), 0.8);
        assert_eq!(waiting_threshold_sec("question"), 1.2);
        assert_eq!(waiting_threshold_sec("upload"), 1.5);
        assert_eq!(waiting_threshold_sec("non_workspace"), 2.0);
        assert_eq!(waiting_threshold_sec("native_confirm"), 7.0);
        assert_eq!(waiting_threshold_sec("browser"), 8.0);
        assert_eq!(waiting_threshold_sec("unknown"), 9999.0);
    }

    #[test]
    fn test_detect_risk_tags() {
        assert!(detect_risk_tags("run_command", "", "rm -rf /tmp/test").contains(&"delete"));
        assert!(detect_risk_tags("run_command", "", "DROP TABLE users;").contains(&"database"));
        assert!(detect_risk_tags("run_command", "", "git push --force origin main").contains(&"git"));
        assert!(detect_risk_tags("mcp_supabase_query", "", "select 1").contains(&"mcp"));
        assert!(detect_risk_tags("read_file", "README.md", "view").is_empty());
    }

    #[test]
    fn test_should_auto_allow_force_prompt() {
        assert!(should_auto_allow(true, "off", &json!({"forcePrompt": true})));
        assert!(should_auto_allow(false, "off", &json!({"forcePrompt": true})));
        assert!(!should_auto_allow(false, "all", &json!({"forcePrompt": true})));
        assert!(!should_auto_allow(true, "auto", &json!({"forcePrompt": true})));
        assert!(should_auto_allow(true, "auto", &json!({"forcePrompt": false})));
        assert!(!should_auto_allow(true, "auto_allow", &json!({"forcePrompt": true})));
        assert!(should_auto_allow(true, "auto_allow", &json!({"forcePrompt": false})));
        assert!(should_auto_allow(true, "risky", &json!({"forcePrompt": false, "kind": "safe", "tool": "read_file"})));
        assert!(!should_auto_allow(true, "risky", &json!({"forcePrompt": false, "kind": "risky", "tool": "run_command"})));
    }
}
