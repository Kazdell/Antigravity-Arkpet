---
name: prts-dive
description: "Token-efficient workflow for controlling the Windows desktop with rust-pet PRTS-Dive MCP tools (desktop_status, desktop_windows, desktop_inspect_ui, desktop_observe, desktop_act, desktop_session, overlay_annotate)."
---

# PRTS-Dive Desktop Control (Token-Efficient Workflow)

Use the `antigravity-pet-monitor` MCP tools (`pet`) in this order to minimize tokens and keep actions safe:

1. **Text-first discovery:** Start with `desktop_status` (check `remoteEnabled`, `state`, `pauseReason`) and `desktop_windows` (z-order visible windows with `hwnd`, `exe`, `title`, and normalized `norm` bounds).
2. **UI structure without pixels:** Call `desktop_inspect_ui` (pass `hwnd` or omit for foreground) to get UIA `role`, `name`, and `center` (`0..1` normalized coords) before taking any screenshot.
3. **Batch actions with `mcp_batch`:** Chain `desktop_session { op: "start", observe: true }` followed by `desktop_act` steps in a single `mcp_batch` call using `$0.envelope`. For each subsequent `desktop_act`, copy the envelope and increment `envelope.seq` by `+1`.
4. **Screenshots only on demand:** Call `desktop_observe` only when visual verification is required, UIA is empty/canvas-based, or after `STALE_SCENE`. Pass `include_image: false` when you only need a refreshed scene envelope/windows list, or `max_size: [1280, 720]` to cap image token cost.
5. **Respect safety gates:**
   - `MCP_DISABLED` / `PET_OFFLINE`: ask the user to start `rust-pet.exe` and click **Start MCP Server** in Pet Studio -> **MCP** tab (keep **Full Schema** ON to expose all tools directly).
   - `REMOTE_DISABLED`: ask the user to toggle ON **Allow AI screen control (PRTS-Dive)** in Pet Studio -> **MCP** tab.
   - `APPROVAL_PENDING` or user-takeover pause: wait for the user's local approval card, poll `desktop_status`, or call `desktop_session { op: "resume" }`.
   - Optionally call `overlay_annotate` to highlight the target box/label before risky clicks.
