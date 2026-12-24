---
name: prts-dive
description: "Token-efficient workflow for controlling the Windows desktop with rust-pet PRTS-Dive MCP tools (desktop_status, desktop_windows, desktop_inspect_ui, desktop_observe, desktop_act, desktop_session, overlay_annotate)."
---

# PRTS-Dive Desktop Control (<= 2 LLM Turns Workflow)

Use the `antigravity-pet-monitor` MCP tools (`pet`) in **at most 2 LLM turns** to minimize latency and tokens:

1. **Turn 1 — Compact batch discovery (`mcp_batch`):** Combine `desktop_status`, `desktop_windows`, and `desktop_inspect_ui` (`compact: true` by default — returns concise `lines` like `button "Thêm" (0.377,0.376)` with `[disabled]` flag, avoiding `output.txt` offloads).
   ```json
   { "stop_on_error": false, "steps": [
     { "tool": "desktop_status", "args": {} },
     { "tool": "desktop_windows", "args": { "limit": 20 } },
     { "tool": "desktop_inspect_ui", "args": { "compact": true, "max_elements": 60 } }
   ] }
   ```
   Pass `query`, `role`, `exact: true`, or `only_enabled: true` when narrowing down a control.

2. **Turn 2 — Single `mcp_batch` with `auto_envelope` + atomic UIA semantics (`<= 64` steps):**
   - Start with `desktop_session { op: "start", observe: true, include_image: false, include_windows: false }`.
   - **Omit `envelope`** on subsequent `desktop_act` / `overlay_annotate` steps — `mcp_batch` auto-threads the latest envelope (`auto_envelope: true`) and strips duplicate per-step metadata (`compact: true`), returning a single top-level `"envelope"`.
   - Prefer atomic UIA actions over pixel coordinates + blind `wait`:
     - `click_ui`: `{ "type": "click_ui", "query": "Thêm", "role": "button", "exact": true, "mustBeEnabled": true, "timeoutMs": 3000 }`
     - `wait_ui`: `{ "type": "wait_ui", "role": "edit", "gone": false, "timeoutMs": 5000 }`
     - `fill_ui`: `{ "type": "fill_ui", "role": "edit", "text": "...", "clear": true, "submitQuery": "Lưu", "submitExact": true, "waitSubmitGoneMs": 5000 }`
   - Optionally append `desktop_observe { include_image: true, max_size: [1280, 720] }` for final visual verification, then `desktop_session { op: "stop" }`.

3. **Screenshots only on demand:** Skip mid-flow PNGs unless visual verification is needed, UIA returns `count: 0`, or after `STALE_SCENE`.

4. **Respect safety gates:**
   - `MCP_DISABLED` / `PET_OFFLINE`: ask the user to start `rust-pet.exe` and click **Start MCP Server** in Pet Studio -> **MCP** tab (keep **Full Schema** ON to expose all tools directly).
   - `REMOTE_DISABLED`: ask the user to toggle ON **Allow AI screen control (PRTS-Dive)** in Pet Studio -> **MCP** tab.
   - `APPROVAL_PENDING` or user-takeover pause: wait for the user's local approval card, poll `desktop_status`, or call `desktop_session { op: "resume" }`.
   - Optionally call `overlay_annotate` to highlight the target box/label before risky clicks.
