---
name: prts-dive
description: "Token-efficient Code Mode workflow for controlling the Windows desktop with rust-pet PRTS-Dive MCP (`mcp_search` + `mcp_execute` using `api.desktop.*`)."
---

# PRTS-Dive Desktop Control (Code Mode Only, <= 2 LLM Turns)

Use the `antigravity-pet-monitor` MCP server (**Code Mode Only**: `mcp_search` + `mcp_execute`, ES2023 JS sandbox) in **at most 2 LLM turns** to minimize latency and tokens:

1. **Turn 1 — Compact discovery in one `mcp_execute` call:** Combine `api.desktop.status`, `api.desktop.windows`, and `api.desktop.inspectUi` (`compact: true` by default — returns concise `lines` like `button "Thêm" (0.377,0.376)` with `[disabled]` flag, avoiding `output.txt` offloads).
   ```js
   const status = api.desktop.status();
   const windows = api.desktop.windows({ limit: 20 });
   const ui = api.desktop.inspectUi({ compact: true, max_elements: 60 });
   return { status, windows, ui };
   ```
   Pass `query`, `role`, `exact: true`, or `only_enabled: true` when narrowing down a control.

2. **Turn 2 — Single `mcp_execute` session script with atomic UIA semantics:**
   - Start with `api.desktop.session({ op: "start", observe: true, include_image: false, include_windows: false })` and capture `const env = s.envelope;`.
   - Pass `envelope: env` (updating `env = res.envelope ?? env`) on subsequent `api.desktop.act` / `api.desktop.annotate` calls.
   - Prefer atomic UIA actions over pixel coordinates + blind `wait`:
     - `click_ui`: `{ "type": "click_ui", "query": "Thêm", "role": "button", "exact": true, "mustBeEnabled": true, "timeoutMs": 3000 }`
     - `wait_ui`: `{ "type": "wait_ui", "role": "edit", "gone": false, "timeoutMs": 5000 }`
     - `fill_ui`: `{ "type": "fill_ui", "role": "edit", "text": "...", "clear": true, "submitQuery": "Lưu", "submitExact": true, "waitSubmitGoneMs": 5000 }`
   - Optionally call `api.desktop.observe({ include_image: true, max_size: [1280, 720] })` for final visual verification, then `api.desktop.session({ op: "stop" })`.

3. **Screenshots only on demand:** Skip mid-flow PNGs unless visual verification is needed, UIA returns `count: 0`, or after `STALE_SCENE`.

4. **Respect safety gates:**
   - `MCP_DISABLED` / `PET_OFFLINE`: ask the user to start `rust-pet.exe` and click **Start MCP Server** in Pet Studio -> **MCP** tab (Code Mode exposes `mcp_search` and `mcp_execute`).
   - `REMOTE_DISABLED`: ask the user to toggle ON **Allow AI screen control (PRTS-Dive)** in Pet Studio -> **MCP** tab.
   - `APPROVAL_PENDING` or user-takeover pause: wait for the user's local approval card, poll `api.desktop.status()`, or call `api.desktop.session({ op: "resume" })`.
   - Optionally call `api.desktop.annotate(...)` to highlight the target box/label before risky clicks.
