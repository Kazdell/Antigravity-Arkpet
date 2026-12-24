use serde_json::{json, Value};

pub(super) const MAX_UI_ELEMENTS: usize = 120;
pub(super) const MAX_TEXT_CHARS: usize = 2000;
pub(super) const MAX_SHAPES: usize = 24;

const KEY_NAMES: &[&str] = &[
    "ctrl", "alt", "shift", "win", "esc", "enter", "tab", "space", "backspace", "delete", "insert", "home", "end",
    "pageup", "pagedown", "up", "down", "left", "right", "f1..f24", "a-z", "0-9",
];

fn norm() -> Value {
    json!({ "type": "number", "minimum": 0, "maximum": 1 })
}

fn action_schema() -> Value {
    let n = norm();
    json!({
        "type": "object",
        "description": "One physical action. x/y are normalized 0..1 within the observed monitor (0,0 = top-left).",
        "oneOf": [
            { "properties": { "type": { "enum": ["move"] }, "x": n, "y": n }, "required": ["type", "x", "y"] },
            { "properties": { "type": { "enum": ["click"] }, "x": n, "y": n,
                "button": { "type": "string", "enum": ["left", "right", "middle"], "default": "left" },
                "count": { "type": "integer", "minimum": 1, "maximum": 3, "default": 1 } }, "required": ["type", "x", "y"] },
            { "properties": { "type": { "enum": ["drag"] }, "fromX": n, "fromY": n, "toX": n, "toY": n },
              "required": ["type", "fromX", "fromY", "toX", "toY"] },
            { "properties": { "type": { "enum": ["scroll"] }, "x": n, "y": n,
                "delta": { "type": "integer", "description": "Win32 wheel notches (120 units each): positive = up, negative = down." } },
              "required": ["type", "x", "y", "delta"] },
            { "properties": { "type": { "enum": ["key"] },
                "chord": { "type": "array", "minItems": 1, "items": { "type": "string" },
                    "description": format!("Keys pressed together, e.g. [\"ctrl\",\"l\"]. Supported: {}. win/alt+tab need local approval.", KEY_NAMES.join(", ")) } },
              "required": ["type", "chord"] },
            { "properties": { "type": { "enum": ["text"] }, "text": { "type": "string", "maxLength": MAX_TEXT_CHARS } },
              "required": ["type", "text"] },
            { "properties": { "type": { "enum": ["wait"] }, "ms": { "type": "integer", "minimum": 0, "maximum": 5000 } },
              "required": ["type", "ms"] }
        ]
    })
}

fn semantic_schema() -> Value {
    json!({
        "type": "object",
        "description": "One semantic (non-pixel) action. Prefer click_ui / wait_ui / fill_ui inside batches to avoid stale coordinates.",
        "oneOf": [
            { "properties": { "type": { "enum": ["open_url"] }, "url": { "type": "string", "description": "http(s) only; localhost/LAN needs local approval." } },
              "required": ["type", "url"] },
            { "properties": { "type": { "enum": ["focus_window"] }, "query": { "type": "string", "description": "Substring of window title or exe name." } },
              "required": ["type", "query"] },
            { "properties": { "type": { "enum": ["clipboard_paste"] },
                "text": { "type": "string", "description": "Optional; written to the clipboard first, else pastes the current clipboard." },
                "pressEnter": { "type": "boolean", "default": false } },
              "required": ["type"] },
            { "properties": { "type": { "enum": ["click_ui"] },
                "query": { "type": "string", "default": "", "description": "Element name filter (or empty if role is set)." },
                "role": { "type": "string", "description": "Optional UIA role (button, edit, link, tab, etc.)." },
                "exact": { "type": "boolean", "default": false },
                "mustBeEnabled": { "type": "boolean", "default": true },
                "button": { "type": "string", "enum": ["left", "right", "middle"], "default": "left" },
                "count": { "type": "integer", "minimum": 1, "maximum": 3, "default": 1 },
                "timeoutMs": { "type": "integer", "minimum": 0, "maximum": 15000, "default": 3000 } },
              "required": ["type"] },
            { "properties": { "type": { "enum": ["wait_ui"] },
                "query": { "type": "string", "default": "" },
                "role": { "type": "string" },
                "exact": { "type": "boolean", "default": false },
                "mustBeEnabled": { "type": "boolean", "default": false },
                "gone": { "type": "boolean", "default": false, "description": "true = wait until element disappears." },
                "timeoutMs": { "type": "integer", "minimum": 0, "maximum": 15000, "default": 5000 } },
              "required": ["type"] },
            { "properties": { "type": { "enum": ["fill_ui"] },
                "query": { "type": "string", "default": "", "description": "Target input element name (or empty with role:'edit')." },
                "role": { "type": "string" },
                "exact": { "type": "boolean", "default": false },
                "text": { "type": "string", "maxLength": MAX_TEXT_CHARS },
                "clear": { "type": "boolean", "default": false },
                "pressEnter": { "type": "boolean", "default": false },
                "submitQuery": { "type": "string", "description": "Optional submit button name to wait-enabled & click." },
                "submitRole": { "type": "string" },
                "submitExact": { "type": "boolean", "default": true },
                "waitSubmitGoneMs": { "type": "integer", "minimum": 0, "maximum": 15000, "default": 0 },
                "timeoutMs": { "type": "integer", "minimum": 0, "maximum": 15000, "default": 3000 } },
              "required": ["type", "text"] }
        ]
    })
}

fn shape_schema() -> Value {
    let n = norm();
    json!({
        "type": "object",
        "description": "Annotation in normalized 0..1 monitor coordinates. Labels are clipped to 80 chars.",
        "oneOf": [
            { "properties": { "type": { "enum": ["box"] }, "x": n, "y": n, "w": n, "h": n, "label": { "type": "string" } },
              "required": ["type", "x", "y", "w", "h"] },
            { "properties": { "type": { "enum": ["circle"] }, "x": n, "y": n,
                "radiusPx": { "type": "number", "minimum": 1 }, "label": { "type": "string" } },
              "required": ["type", "x", "y", "radiusPx"] },
            { "properties": { "type": { "enum": ["arrow"] }, "fromX": n, "fromY": n, "toX": n, "toY": n },
              "required": ["type", "fromX", "fromY", "toX", "toY"] },
            { "properties": { "type": { "enum": ["label"] }, "x": n, "y": n, "text": { "type": "string" } },
              "required": ["type", "x", "y", "text"] }
        ]
    })
}

pub(in crate::bridges::mcp_server) fn desktop_tools_schema() -> Value {
    let envelope = json!({
        "type": "object",
        "description": "Scene fence from the latest desktop_observe / desktop_session{op:'start',observe:true}. Copy it verbatim; the server owns monitor bounds. Increment `seq` by 1 for every following action; call desktop_observe again only when the scene changed (STALE_SCENE).",
        "properties": {
            "sessionId": { "type": "string" },
            "generationId": { "type": "integer" },
            "observationId": { "type": "integer" },
            "sceneRevision": { "type": "integer" },
            "seq": { "type": "integer", "description": "Must be greater than the last accepted seq." },
            "monitorId": { "type": "string" },
            "monitorBounds": {
                "type": "object",
                "properties": {
                    "x": { "type": "integer" }, "y": { "type": "integer" },
                    "width": { "type": "integer" }, "height": { "type": "integer" }
                }
            },
            "expectedHwnd": { "type": "integer" }
        },
        "required": ["sessionId", "generationId", "observationId", "sceneRevision", "seq"]
    });
    json!([
        {
            "name": "desktop_status",
            "description": "Cheap desktop-control status: state, pauseReason, remoteEnabled, sessionId (null if none), ids and actionsDone. No screenshot.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "desktop_observe",
            "description": "Screenshot (PNG) + top visible windows (hwnd/exe/title/bounds/norm) + active window + scene envelope for desktop_act. Needs remote control ON. Read scope returns no envelope; auto_start needs pet:write.",
            "inputSchema": { "type": "object", "properties": {
                "monitor_id": { "type": "string" },
                "max_size": { "type": "array", "items": { "type": "integer" }, "minItems": 2, "maxItems": 2, "description": "[maxWidth, maxHeight] to downscale the image." },
                "auto_start": { "type": "boolean", "default": false, "description": "If the session is Ready/Stopped, start it first so an envelope is returned." },
                "include_windows": { "type": "boolean", "default": true },
                "include_image": { "type": "boolean", "default": true, "description": "false = metadata only (no PNG), cheaper." }
            }, "additionalProperties": false }
        },
        {
            "name": "desktop_windows",
            "description": "List visible top-level windows (z-order) with hwnd/exe/title/bounds/norm. No session or envelope needed; remote control must be ON.",
            "inputSchema": { "type": "object", "properties": {
                "query": { "type": "string", "description": "Case-insensitive substring of title or exe." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
            }, "additionalProperties": false }
        },
        {
            "name": "desktop_inspect_ui",
            "description": "Compact UI element list via Windows IUIAutomation (Chromium/Electron DOM + Win32 fallback). Pass query/role/exact/only_enabled to filter; compact:true returns short lines to avoid output truncation.",
            "inputSchema": { "type": "object", "properties": {
                "hwnd": { "type": "integer", "description": "Default: foreground window." },
                "max_elements": { "type": "integer", "minimum": 1, "maximum": MAX_UI_ELEMENTS, "default": 50 },
                "query": { "type": "string", "description": "Optional case-insensitive filter on element name (or role when exact:false)." },
                "role": { "type": "string", "description": "Optional UIA role filter (button, edit, link, tab, etc.)." },
                "exact": { "type": "boolean", "default": false },
                "only_enabled": { "type": "boolean", "default": false },
                "compact": { "type": "boolean", "default": true, "description": "true = short line array; false = full bounds JSON." }
            }, "additionalProperties": false }
        },
        {
            "name": "desktop_focus_window",
            "description": "Bring the first window whose title/exe contains `query` to the foreground. Standalone: no session or envelope; remote control must be ON.",
            "inputSchema": { "type": "object", "properties": {
                "query": { "type": "string" }
            }, "required": ["query"], "additionalProperties": false }
        },
        {
            "name": "desktop_open_url",
            "description": "Open an http(s) URL in the default browser. Standalone: no session or envelope; localhost/LAN URLs ask for local approval. Remote control must be ON.",
            "inputSchema": { "type": "object", "properties": {
                "url": { "type": "string" }
            }, "required": ["url"], "additionalProperties": false }
        },
        {
            "name": "desktop_act",
            "description": "Execute exactly one physical `action` or semantic action inside a running session. Needs a fresh envelope (observationId must be the latest). Requires remote control ON.",
            "inputSchema": { "type": "object", "properties": {
                "envelope": envelope.clone(),
                "action": action_schema(),
                "semantic": semantic_schema()
            }, "required": ["envelope"], "additionalProperties": false }
        },
        {
            "name": "overlay_annotate",
            "description": "Draw temporary annotations (max 24, normalized coords) over the monitor; empty `shapes` clears the overlay.",
            "inputSchema": { "type": "object", "properties": {
                "shapes": { "type": "array", "maxItems": MAX_SHAPES, "items": shape_schema() },
                "envelope": envelope,
                "monitor_id": { "type": "string" },
                "ttl_ms": { "type": "integer", "minimum": 100, "maximum": 60000, "default": 4500 }
            }, "required": ["shapes"], "additionalProperties": false }
        },
        {
            "name": "desktop_session",
            "description": "Session control: start (optionally observe:true to return envelope+optional screenshot/windows in one call), resume (needs local approval; may return APPROVAL_PENDING), stop, status.",
            "inputSchema": { "type": "object", "properties": {
                "op": { "type": "string", "enum": ["start", "resume", "stop", "status"] },
                "observe": { "type": "boolean", "default": false, "description": "Only with op=start." },
                "monitor_id": { "type": "string" },
                "max_size": { "type": "array", "items": { "type": "integer" }, "minItems": 2, "maxItems": 2 },
                "include_image": { "type": "boolean", "default": true, "description": "Only with op=start & observe=true." },
                "include_windows": { "type": "boolean", "default": true, "description": "Only with op=start & observe=true." }
            }, "required": ["op"], "additionalProperties": false }
        }
    ])
}
