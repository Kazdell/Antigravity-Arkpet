//! Structured request telemetry & correlation IDs (M21).

use std::collections::VecDeque;

use serde::Serialize;
use serde_json::Value;

pub const MAX_STRUCTURED_LOGS: usize = 200;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StructuredRequestLog {
    pub req_id: String,
    pub method: String,
    pub path: String,
    pub http_status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rpc_code: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_err_kind: Option<String>,
    pub duration_ms: u64,
    pub session_prefix: String,
}

pub fn next_request_id(seq: u64) -> String {
    format!("r{seq:06x}")
}

pub fn session_prefix_of(session_id: &str) -> String {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        "__anon__".to_string()
    } else {
        trimmed.chars().take(12).collect()
    }
}

pub fn push_structured_log(ring: &mut VecDeque<StructuredRequestLog>, entry: StructuredRequestLog) {
    while ring.len() >= MAX_STRUCTURED_LOGS {
        ring.pop_front();
    }
    ring.push_back(entry);
}

pub fn extract_rpc_error_info(resp: Option<&Value>) -> (Option<i64>, Option<String>) {
    let Some(val) = resp else {
        return (None, None);
    };
    if let Some(arr) = val.as_array() {
        for item in arr {
            let info = extract_rpc_error_info(Some(item));
            if info.0.is_some() || info.1.is_some() {
                return info;
            }
        }
        return (None, None);
    }
    if let Some(err) = val.get("error") {
        let code = err.get("code").and_then(|v| v.as_i64());
        return (code, Some("jsonrpc_error".to_string()));
    }
    if val
        .get("result")
        .and_then(|r| r.get("isError"))
        .and_then(|v| v.as_bool())
        == Some(true)
    {
        return (None, Some("tool_error".to_string()));
    }
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_m21_ring_cap_200_request_id_and_rpc_error_extraction() {
        assert_eq!(next_request_id(1), "r000001");
        assert_eq!(next_request_id(255), "r0000ff");
        assert_eq!(session_prefix_of(""), "__anon__");
        assert_eq!(session_prefix_of("pet_1234567890abcdef"), "pet_12345678");

        let mut ring = VecDeque::new();
        for i in 1..=250u64 {
            push_structured_log(
                &mut ring,
                StructuredRequestLog {
                    req_id: next_request_id(i),
                    method: "POST".into(),
                    path: "/mcp".into(),
                    http_status: 200,
                    rpc_code: None,
                    tool_err_kind: None,
                    duration_ms: 5,
                    session_prefix: "__anon__".into(),
                },
            );
        }
        assert_eq!(ring.len(), MAX_STRUCTURED_LOGS);
        assert_eq!(ring.front().map(|e| e.req_id.as_str()), Some("r000033"));
        assert_eq!(ring.back().map(|e| e.req_id.as_str()), Some("r0000fa"));

        let rpc_err = json!({"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"bad"}});
        assert_eq!(
            extract_rpc_error_info(Some(&rpc_err)),
            (Some(-32602), Some("jsonrpc_error".to_string()))
        );
        let tool_err = json!({"jsonrpc":"2.0","id":1,"result":{"isError":true,"content":[]}});
        assert_eq!(
            extract_rpc_error_info(Some(&tool_err)),
            (None, Some("tool_error".to_string()))
        );
        let ok_val = json!({"jsonrpc":"2.0","id":1,"result":{"content":[]}});
        assert_eq!(extract_rpc_error_info(Some(&ok_val)), (None, None));
    }
}
