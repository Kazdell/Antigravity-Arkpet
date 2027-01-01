use super::*;

pub(super) fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(c),
        }
    }
    out
}

pub(super) fn render_oauth_consent_html(
    state: &McpState,
    params: &HashMap<String, String>,
    origin: &str,
    error_msg: &str,
) -> Vec<u8> {
    let csrf = state.issue_csrf();
    let raw_client_id = params
        .get("client_id")
        .filter(|s| !s.is_empty())
        .map(|s| s.as_str())
        .unwrap_or("Gemini App");
    let client_name = state
        .store
        .find_oauth_client(raw_client_id)
        .and_then(|c| c.get("client_name").and_then(|v| v.as_str()).map(str::to_string))
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| raw_client_id.to_string());
    let client_disp = if client_name != raw_client_id {
        format!("{} ({})", client_name, raw_client_id)
    } else {
        raw_client_id.to_string()
    };
    let passcode_configured = state
        .store
        .get_mcp_config()
        .get("passcodeConfigured")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let passcode_hint = if passcode_configured {
        "Enter the MCP Passcode configured in Pet Studio."
    } else {
        "Tip: Paste the Bearer Token from Pet Studio -> Trợ Lý & MCP -> Copy Token."
    };
    let redirect_uri = params.get("redirect_uri").map(|s| s.as_str()).unwrap_or("");
    let scope = params
        .get("scope")
        .filter(|s| !s.is_empty())
        .map(|s| s.as_str())
        .unwrap_or(crate::core::assistant::AssistantStore::full_mcp_oauth_scope());
    let host_disp = redirect_uri
        .split_once("://")
        .map(|(_, r)| r.split(['/', '?', '#']).next().unwrap_or(redirect_uri))
        .unwrap_or(redirect_uri);
    let err_block = if error_msg.is_empty() {
        String::new()
    } else {
        format!("<div class=\"err\">{}</div>", html_escape(error_msg))
    };

    let hidden_pairs = [
        ("csrf", csrf.as_str()),
        ("client_id", params.get("client_id").map(|s| s.as_str()).unwrap_or("")),
        ("redirect_uri", redirect_uri),
        ("state", params.get("state").map(|s| s.as_str()).unwrap_or("")),
        ("scope", scope),
        ("code_challenge", params.get("code_challenge").map(|s| s.as_str()).unwrap_or("")),
        ("code_challenge_method", params.get("code_challenge_method").map(|s| s.as_str()).unwrap_or("")),
        ("resource", params.get("resource").map(|s| s.as_str()).unwrap_or("")),
    ];
    let hidden_fields: String = hidden_pairs
        .iter()
        .map(|(k, v)| {
            format!(
                "<input type=\"hidden\" name=\"{}\" value=\"{}\" />",
                html_escape(k),
                html_escape(v)
            )
        })
        .collect();

    let tools = mcp_code_mode_tools_schema();
    let tools_arr = tools.as_array();
    let tools_count = tools_arr.map(|a| a.len()).unwrap_or(0);
    let tools_html: String = tools_arr
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.get("name").and_then(|v| v.as_str()))
                .map(|n| format!("<span class=\"chip\">{}</span>", html_escape(n)))
                .collect()
        })
        .unwrap_or_default();

    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\" />\
        <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\" />\
        <title>Antigravity Pet — MCP OAuth</title>\
        <style>:root{{color-scheme:dark;}}body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
        background:#0b1020;color:#e6ecff;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;padding:20px;}}\
        .card{{width:100%;max-width:460px;background:#141b30;border:1px solid #283457;border-radius:16px;padding:24px;box-shadow:0 20px 50px rgba(0,0,0,.45);}}\
        h1{{margin:0 0 6px;font-size:19px;color:#fff;}}.sub{{margin:0 0 16px;font-size:13px;color:#9fb0d6;line-height:1.5;}}\
        .meta{{background:#0e1426;border:1px solid #222e4f;border-radius:10px;padding:12px;font-size:12.5px;margin-bottom:14px;}}\
        .meta div{{margin:4px 0;word-break:break-all;}}.chips{{display:flex;flex-wrap:wrap;gap:6px;margin:10px 0 16px;}}\
        .chip{{background:#1b2646;border:1px solid #2f4070;color:#9ec5ff;font-size:11px;padding:3px 8px;border-radius:999px;}}\
        label{{display:block;font-size:12.5px;color:#cdd9f8;margin-bottom:6px;font-weight:600;}}\
        .hint{{margin:6px 0 0;font-size:11.5px;color:#8fa4d4;line-height:1.4;}}\
        input[type=password]{{width:100%;box-sizing:border-box;background:#0b1020;color:#fff;border:1px solid #354777;border-radius:10px;padding:10px 12px;font-size:14px;}}\
        .err{{background:#3d1620;border:1px solid #8a2a40;color:#ffb4c4;border-radius:10px;padding:10px 12px;font-size:12.5px;margin-bottom:14px;}}\
        .actions{{display:flex;gap:10px;margin-top:18px;}}button{{flex:1;border:none;border-radius:10px;padding:11px 14px;font-size:13.5px;font-weight:600;cursor:pointer;}}\
        .btn-ok{{background:#3b82f6;color:#fff;}}.btn-deny{{background:#202b47;color:#c8d5f2;}}</style></head>\
        <body><div class=\"card\"><h1>Authorize Pet MCP</h1>\
        <p class=\"sub\">Application <strong>{}</strong> requests access to {} Desktop Pet &amp; Workspace tools.</p>{}\
        <div class=\"meta\"><div><strong>Client:</strong> {}</div><div><strong>MCP Server:</strong> {}/mcp</div><div><strong>Scope:</strong> {}</div></div>\
        <div class=\"chips\">{}</div>\
        <form method=\"POST\" action=\"{}/oauth/authorize\">{}\
        <label for=\"passcode\">Pet Access Token / Passcode</label>\
        <input id=\"passcode\" name=\"passcode\" type=\"password\" required autofocus />\
        <p class=\"hint\">{}</p>\
        <div class=\"actions\"><button class=\"btn-deny\" type=\"submit\" name=\"decision\" value=\"deny\" formnovalidate>Deny</button>\
        <button class=\"btn-ok\" type=\"submit\" name=\"decision\" value=\"approve\">Approve</button></div></form></div></body></html>",
        html_escape(host_disp),
        tools_count,
        err_block,
        html_escape(&client_disp),
        html_escape(origin),
        html_escape(scope),
        tools_html,
        html_escape(origin),
        hidden_fields,
        html_escape(passcode_hint)
    )
    .into_bytes()
}

// Omit `form-action`: Chromium enforces `form-action` across 303/302 redirect chains,
// which silently blocks cross-origin OAuth callbacks (e.g. oauth-redirect.googleusercontent.com)
// after POST /oauth/authorize consumes the one-time CSRF nonce.
pub(super) const CONSENT_HTML_HEADERS: &[(&str, &str)] = &[
    ("X-Frame-Options", "DENY"),
    ("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consent_csp_omits_form_action_for_oauth_redirect_chains() {
        let csp = CONSENT_HTML_HEADERS
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("Content-Security-Policy"))
            .map(|(_, v)| *v)
            .expect("CSP header must be present");
        assert!(csp.contains("default-src 'none'"));
        assert!(csp.contains("frame-ancestors 'none'"));
        assert!(csp.contains("base-uri 'none'"));
        assert!(!csp.contains("form-action"));
    }

    #[test]
    fn consent_form_action_includes_relay_origin_prefix() {
        let dir = std::env::temp_dir().join(format!("rust_pet_html_{}", crate::core::assistant::new_id("h")));
        let _ = std::fs::create_dir_all(&dir);
        let store = std::sync::Arc::new(crate::core::assistant::AssistantStore::load(&dir));
        let (tx, _rx) = std::sync::mpsc::channel();
        let state = McpState::new_for_test(store, tx);
        let origin = "https://arkpet-relay.example.workers.dev/u/abc12345";
        let html_bytes = render_oauth_consent_html(&state, &HashMap::new(), origin, "");
        let html = String::from_utf8_lossy(&html_bytes);
        assert!(
            html.contains(r#"action="https://arkpet-relay.example.workers.dev/u/abc12345/oauth/authorize""#),
            "consent form POST action must include origin prefix"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

