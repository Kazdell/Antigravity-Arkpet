# Kế Hoạch Nâng Cấp Antigravity Pet Assistant MCP — Cloudflare Code Mode & Async Jobs

> **Phiên bản:** v1.3 *(Code Mode Only + gỡ bỏ `allow_presets` theo quyết định YAGNI; đã qua verify GO từ M1 & M2)*  
> **Trạng thái:** Wave 1 & Wave 2 Completed — Đang thực thi dọn bỏ `allow_presets`  
> **Dự án:** `D:\DesktopPet` (`rust-pet` v0.8.6)  
> **Mục tiêu:** Khắc phục các điểm nghẽn thực tế khi agent làm việc nặng (chạy CI/test, đọc log lỗi, vá nhiều file) và nâng cấp MCP server lên chuẩn **Cloudflare Code Mode Only** (`mcp_search` + `mcp_execute`) với mô hình cấp quyền gọn sạch (`allow_workspace_shell` + `saved_allow_rules`).

---

## 1. Bối cảnh & Điểm nghẽn đã kiểm chứng trong Codebase

### 1.1. 4 điểm đau thực tế từ phiên chạy CI VGTool
1. **Bề mặt ~35 tool phẳng tốn schema token & `mcp_batch` thiếu luồng điều khiển:** `mcp_batch` (`rust-pet/src/bridges/mcp_server/tools/mod.rs`) chỉ nối tuần tự qua `$0` / `${prev...}`, không có `if/else`, vòng lặp, hay lọc output cục bộ → vòng lặp *test → lọc lỗi → đọc code → sửa → test lại* tốn 5–6 round-trip.
2. **Mất log lỗi do cắt từ đầu (head-only truncation):**
   - Trong `rust-pet/src/bridges/mcp_server/workspace_tools/cmd_tools.rs`:
     - `spawn_bounded_pipe_reader` dừng lưu sau `MAX_CMD_PIPE_BYTES = 32_768` bytes đầu tiên (các byte sau bị đọc bỏ hoàn toàn).
     - `truncate_chars(..., MAX_CMD_OUTPUT_CHARS = 16_000)` tiếp tục giữ phần đầu.
   - Hậu quả: với `cargo test` (>300 test), toàn bộ block `failures:` và panic backtrace ở cuối log bị mất sạch.
3. **Timeout RPC `~60s` (`DEADLINE_EXCEEDED`) trên lệnh nặng:**
   - Dù `tool_ws_run_command` clamp `timeout_secs` tới `90s`, tầng MCP HTTP/RPC client bên ngoài ngắt ở mốc `~60s` khi build lạnh hoặc chạy full `.\scripts\ci-gate.ps1`. Chưa có cơ chế chạy nền (`job_id` + long-poll + cancel).
4. **PowerShell 5.1 & `savedAllowRules` quá cứng:**
   - `run_powershell_bounded` hardcode `Command::new("powershell")` (PS 5.1, không có `&&`, `??`, mặc định codepage OEM làm vỡ UTF-8).
   - `authorize_command` (`workspace_tools/safety.rs`) và `matches_saved_allow` (`core/assistant/workspaces.rs`) chỉ cho phép exact-match trên `cmd_str` cho `ws_run_command` → đổi 1 cờ test là dính prompt duyệt lại nếu không bật blanket `allow_workspace_shell`.

### 1.2. Ràng buộc kiến trúc hiện có (Observed)
- **Trần kích thước file `< 800` LOC:** `core/assistant/workspaces.rs` (739 LOC), `bridges/mcp_server/tools/mod.rs` (690 LOC), `core/assistant/mod.rs` (797 LOC) đều sát ngưỡng → **mọi tính năng mới phải tách thành submodule riêng**, giữ file cũ gọn nhẹ.
- **Mô hình đồng bộ (`tiny_http` + `WORKER_POOL_SIZE = 8`, không `tokio`):** `bridges/mcp_server/mod.rs:54` dùng thread pool cố định phục vụ chung HTTP + SSE + OAuth + tool calls + `request_approval` (block tối đa `120s` ở `safety.rs:91`). Mọi tính năng long-poll hoặc sandbox execution đều phải chống pool starvation và truyền `deadline` xuống FFI.
- **Tái sử dụng hạ tầng sẵn có:**
  - `crate::platform::sys::attach_child_kill_on_close(&child)` **đã có sẵn** (`windows-sys` đã bật `Win32_System_JobObjects`) với `.terminate()` và kill-on-close → dùng trực tiếp cho Async Job Runner.
  - `resolve_safe_path`, `path_is_hard_denied`, `path_git_write_guard`, `ensure_path_and_parent_safe` (`workspaces.rs` + `safety.rs`) đã xử lý canonicalize, chặn `..`, chặn symlink/reparse point, và chặn file nhạy cảm.
  - **Lưu ý bảo mật quan trọng ở `tools/mod.rs:339–358`:** `execute_tool_inner` **không** tự kiểm tra `has_tool_scope` cho `workspace_tools` và `bridge_tools` (scope check nằm ở tầng ngoài). Do đó mọi caller nội bộ như `code_mode/bindings.rs` **bắt buộc** tự gọi `has_tool_scope` + `ToolRateLimiter` + `record_tool_log` trước khi dispatch.

---

## 2. Bước 0 — Chốt Baseline trước khi triển khai

1. Chốt trạng thái working tree `v0.8.7` hiện tại (40 file modified trên `develop`): commit theo phê duyệt của user hoặc mở `git worktree` riêng cho nhánh MCP upgrade.
2. Chạy `cargo test` trong `D:\DesktopPet\rust-pet` để ghi nhận baseline xanh.
3. Dọn thư mục `rust-pet\graphify-out` bị trùng và chạy `graphify update .` ở thư mục gốc `D:\DesktopPet` sau khi chốt code.

---

## 3. Wave 1 — Smart Truncation, Async Job Runner & Shell Hygiene

*Mục tiêu: Giải quyết triệt để điểm đau #2, #3, #4 với bề mặt cấu hình tối giản (YAGNI).*

### 3.1. Smart Truncation (`head_tail` / `tail` / `grep`) & UTF-8 / ANSI Hygiene
- **File mới:** `rust-pet/src/bridges/mcp_server/workspace_tools/output_filter.rs`
- **File cập nhật:** `workspace_tools/cmd_tools.rs`, `workspace_tools/mod.rs` (schema `ws_run_command`).
- **Thay đổi kỹ thuật:**
  1. **Head + Ring-Tail Buffer an toàn UTF-8:** Nâng cấp `spawn_bounded_pipe_reader` từ head-only 32 KB sang giữ **`4 KB` đầu tiên + ring buffer `128 KB` cuối cùng** (vẫn drain pipe đến EOF để không gây broken-pipe, tổng RAM bounded `< 132 KB`/stream). Khi đọc `ring_tail`, bắt buộc **căn lại biên UTF-8 hợp lệ** (tìm vị trí `\n` hoặc char boundary hợp lệ đầu tiên) để không bao giờ cắt ngang ký tự tiếng Việt / ký hiệu khung của `vitest` / `cargo`.
  2. **Khử rác ANSI & ép UTF-8:** Tự đặt biến môi trường `NO_COLOR=1`, `CARGO_TERM_COLOR=never` cho tiến trình con và bật `strip_ansi` mặc định trong `output_filter.rs` (tiết kiệm 15–30% dung lượng 16 KB). Khi fallback về `powershell` 5.1, tự động tiền tố `[Console]::OutputEncoding = [System.Text.Encoding]::UTF8;` để tránh vỡ Unicode theo codepage OEM.
  3. **Tham số lọc phía server trên `ws_run_command`:**
     - `output_mode`: `"head_tail"` *(mặc định mới)* | `"tail"` | `"grep"`.
     - `pattern`: dùng **substring / multi-keyword case-insensitive thuần Rust (`0` crate mới)** — hoặc `regex-lite` nếu thật sự cần regex cơ bản (không kéo crate `regex` full vào `Cargo.toml`) — kèm `context_lines` (mặc định `2`).
  4. **Ngưỡng cắt mặc định `head_tail`:** **`2 KB` đầu + `\n[... truncated N bytes ...]\n` + `14 KB` cuối** (tổng `<= 16 KB`), đảm bảo block `failures:` / compiler error / exit summary ở cuối log luôn được giữ nguyên.

### 3.2. Async Job Runner (`ws_job_start` / `ws_job_poll` / `ws_job_cancel` / `ws_job_list`)
- **File mới:** `rust-pet/src/bridges/mcp_server/workspace_tools/jobs.rs`
- **File cập nhật:** `bridges/mcp_server/mod.rs` (tăng `WORKER_POOL_SIZE` từ `8` → `16`, gắn `Arc<JobManager>` vào `McpState`, móc `cancel_all()` vào `McpServerHandle::stop()` / `Drop`), `workspace_tools/mod.rs`, `tools/mod.rs`, `tools/schema.rs`.
- **Hợp đồng API:**
  - `ws_job_start(command, cwd?, env?, output_mode?)` → Kiểm tra `resolve_command_cwd` + `authorize_command` y hệt `ws_run_command`, spawn tiến trình nền, gắn **`attach_child_kill_on_close(&child)`** (Windows Job Object `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), trả về `{ ok, jobId, pid, cwd, status: "running" }` trong `< 100ms`.
    - **Rào chắn `env?` (P0/P1):** Chỉ whitelist biến vô hại khi auto-allow (`RUST_LOG`, `RUST_BACKTRACE`, `NO_COLOR`, `CI`, `FORCE_COLOR`, `CARGO_TERM_COLOR`). Mọi biến điều hướng thực thi (`PATH`, `RUSTC_WRAPPER`, `NODE_OPTIONS`, `PSModulePath`, `COMSPEC`, `COR_PROFILER`, ...) bị **chặn cứng** khỏi auto-allow và buộc đi qua `request_approval` (hoặc từ chối hẳn).
  - `ws_job_poll(job_id, wait_secs?, cursor?, tail_lines?, max_chars?)` → Long-poll dùng **`Condvar::wait_timeout`** (trả về **ngay lập tức** khi job đổi trạng thái thay vì ngủ chờ hết giờ), clamp cứng `wait_secs` trong **`1..=25s`** (mặc định `15s`, luôn thấp hơn ngưỡng `~60s` RPC). Hỗ trợ **`cursor` (`offset_bytes` tăng dần)** để chỉ trả về **delta output mới** phát sinh từ lần poll trước (tránh lặp lại tail cũ tốn token), hoặc fallback `tail_lines` nếu không truyền `cursor`. Trả về `{ ok, jobId, status: "running" | "exited" | "failed" | "cancelled", exitCode?, elapsedMs, nextCursor, stdoutDelta, stderrDelta, truncated }`.
  - `ws_job_cancel(job_id)` → Gọi `job_guard.terminate()` + `child.kill()` + `child.wait()` để dọn sạch toàn bộ cây tiến trình con (`cargo` → `rustc` / `node`), cập nhật trạng thái `"cancelled"`, đánh thức mọi `Condvar` đang chờ.
  - `ws_job_list()` → Trả về danh sách rút gọn các job đang chạy và vừa kết thúc gần đây (hữu ích sau khi nén ngữ cảnh).
- **Chống cạn Worker Pool & Giới hạn tài nguyên:**
  - Tăng `WORKER_POOL_SIZE` lên `16`, đặt trần riêng **`MAX_CONCURRENT_POLLS = 4`** để long-poll không bao giờ chiếm hết pool khiến `ws_job_cancel` hay `get_pet_status` bị treo.
  - **Gộp ngân sách tiến trình nặng:** Dùng chung slot đếm với `ws_run_command` (tổng đồng bộ + nền tối đa `6` tiến trình thay vì `3 + 6 = 9`), ring buffer `256 KB`/job, tự động dọn metadata job đã kết thúc sau `15 phút` TTL (tối đa 32 job lịch sử).
  - **Clean Shutdown:** Móc `JobManager::cancel_all()` vào `McpServerHandle::stop()` / `Drop` để không để lại tiến trình con mồ côi khi tắt app hoặc restart server.

### 3.3. Shell Resolution & Per-Command Approval (YAGNI — Đã gỡ `allow_presets` ở v1.3)
- **Quyết định YAGNI (v1.3):** Vì MCP đã rút gọn xuống **2 tool Code Mode** (`mcp_search`, `mcp_execute`), người dùng quyết định **gỡ bỏ hoàn toàn `allow_presets`** (`rust_dev`, `node_dev`, `qa_tools`), xóa `core/assistant/allow_presets.rs` & `ui/studio/tab_mcp/presets.rs`, và cấu hình quyền trực tiếp theo 2 nhánh sạch trong helper dùng chung `workspace_tools/safety.rs::check_command_needs_approval`:
  1. `InsideWorkspace && allow_workspace_shell` (bật `Allow Shell` cho workspace khi muốn tự chạy lệnh trong root).
  2. `matches_saved_allow` (luật Always Allow / Ask theo từng lệnh cụ thể).
- **Tương thích ngược `assistant.json`:** `WorkspaceProject` không đặt `deny_unknown_fields`, nên field `allowPresets` cũ (nếu có) sẽ tự được bỏ qua an toàn khi load và dọn sạch ở lần save kế tiếp.
- **Fail-closed & 1 nguồn chân lý:** Mọi lệnh ngoài workspace root vẫn luôn hỏi duyệt; cả `authorize_command` và `code_mode/bindings.rs::preflight_command_approval` dùng chung `check_command_needs_approval` (fail-fast `APPROVAL_REQUIRED` trong `mcp_execute` kèm hint dẫn tới `Allow Shell` / `Always Allow`).
- **Shell resolution:** Tự nhận diện `pwsh` (PowerShell 7+) nếu có trong `PATH`, fallback về `powershell` (5.1 + ép UTF-8).

---

## 4. Wave 2 — Cloudflare Code Mode MCP (`bridges/mcp_server/code_mode/`)

*Mục tiêu: Rút gọn ~35 tool phẳng xuống 2 tool lõi (`mcp_search` + `mcp_execute`), cho phép LLM viết script **JavaScript thuần (ES2023)** có điều kiện/vòng lặp/lọc output cục bộ trong sandbox cô lập.*

### 4.1. Cấu trúc module đề xuất
```text
rust-pet/src/bridges/mcp_server/code_mode/
├── mod.rs        # Mode routing (legacy | hybrid | code_mode), concurrency cap & entrypoints
├── registry.rs   # Catalog đặc tả .d.ts theo namespace + lọc theo OAuth scope cho mcp_search
├── sandbox.rs    # JS runtime cô lập (RAM/deadline/console.log/payload cap) cho mcp_execute
└── bindings.rs   # Cầu nối api.{ws, jobs, desktop, pet, bridge, agy} + scope/rate/audit/deadline guard
```

### 4.2. Chế độ vận hành — Code Mode Only (v1.2 Cutover)
- **Quyết định chốt (v1.2):** Loại bỏ hoàn toàn `legacy` / `hybrid` và bỏ cấu hình `mcp_mode` (tránh split-brain giữa UI/Store/Server và loại bỏ bề mặt ~35 tool phẳng).
- **`tools/list` luôn trả về đúng 2 tool lõi:** `mcp_search` và `mcp_execute` (giảm tối đa schema token ngay lập tức).
- **1-step manual approval fallback:** `tools/call` vẫn giữ đường gọi trực tiếp tool gốc khi client cần xin duyệt thủ công 1 bước sau khi `mcp_execute` fail-fast trả `APPROVAL_REQUIRED`.

### 4.3. `mcp_search(query, category?)` (`registry.rs`)
- Lưu đặc tả TypeScript `.d.ts` siêu gọn (chỉ dùng làm tài liệu kiểu cho LLM) chia theo 6 namespace: `ws`, `jobs`, `desktop`, `pet`, `bridge`, `agy`.
- **Lọc theo OAuth Scope:** Chỉ trả về các namespace/hàm mà `scopes` của token hiện tại được phép gọi (token chỉ có `pet:read` không thấy schema `api.ws.*` hay `api.desktop.*`).
- Chấm điểm keyword match trên tên hàm + mô tả ngắn, trả về đúng phần `.d.ts` liên quan + 1 ví dụ JavaScript thuần (`< 2 KB`).

### 4.4. `mcp_execute(code, timeout_secs?)` (`sandbox.rs` + `bindings.rs`)
- **Ranh giới ngôn ngữ (P1):** Ghi rõ trong mô tả tool và tài liệu: **`mcp_execute` chỉ chạy JavaScript thuần (ES2023), KHÔNG hỗ trợ cú pháp TypeScript** (không viết type annotation như `const x: string`).
- **Lựa chọn JS Runtime (Spike 15 phút đầu Wave 2):**
  | Runtime | Ưu điểm | Rủi ro & Yêu cầu kiểm chứng Spike |
  | :--- | :--- | :--- |
  | **`rquickjs` (Ưu tiên 1)** | Nhúng QuickJS C (chế độ **sync**, không cần `tokio`), cold-start `< 1ms`, hỗ trợ trực tiếp `Runtime::set_memory_limit(64 MB)` và `set_interrupt_handler`. | Phải xác nhận dùng **prebuilt bindings** (không phụ thuộc `libclang.dll`/`bindgen`), biên dịch thành công với **`lto = true`** trên toolchain `mingw-mstorsjo-llvm-ucrt` hiện tại, và đo mức tăng dung lượng `rust-pet.exe`. |
  | **`boa_engine` (Fallback)** | 100% pure Rust, không phụ thuộc C toolchain. | Binary lớn hơn và chậm hơn QuickJS; chỉ dùng nếu `rquickjs` vướng build `lto`/UCRT. |
- **SDK `api` & Bảo mật trong `bindings.rs` (P0):**
  - Chỉ expose duy nhất 1 global object `api` (`api.ws.*`, `api.jobs.*`, `api.desktop.*`, `api.pet.*`, `api.bridge.*`, `api.agy.*`) và `console.log` / `console.warn` (buffer cap `<= 8 KB` trả kèm kết quả `return`).
  - **Kiểm tra quyền đầy đủ trên từng lời gọi `api.*`:** Trước khi gọi `execute_tool_inner(state, mapped_tool, &args, scopes)`, `bindings.rs` **bắt buộc** thực hiện đủ 3 bước:
    1. Kiểm tra `has_tool_scope(mapped_tool, scopes)` → từ chối ngay `ACCESS_DENIED` nếu thiếu scope.
    2. Kiểm tra `ToolRateLimiter`.
    3. Ghi `ToolActivityEntry` audit log.
  - **Truyền `remaining_deadline` xuyên FFI (P0):** Vì QuickJS `set_interrupt_handler` chỉ ngắt được vòng lặp JS thuần (không ngắt được hàm Rust blocking), `bindings.rs` bắt buộc tính `remaining = sandbox_deadline.saturating_duration_since(Instant::now())` và **ép clamp timeout** của mọi lời gọi `api.ws.runCommand` (trần cứng `<= min(15s, remaining)`) và `api.jobs.poll` bên trong sandbox.
  - **Hành vi khi đụng `request_approval` trong sandbox (P0):** Chốt chính sách **fail-fast trả mã `APPROVAL_REQUIRED`** (kèm tên tool/target bị chặn) thay vì block `120s` bên trong sandbox, tránh khóa OS worker thread và vượt deadline `45s` của `mcp_execute`.
- **Sandbox Hardening & Concurrency:**
  - Không có `fs`, `child_process`, `fetch`, `require`, hay truy cập OS ngoài `api.*`.
  - **Concurrency cap:** `MAX_CONCURRENT_CODE_EXEC = 2` (tách riêng trong `WORKER_POOL_SIZE = 16`).
  - **RAM cap:** `64 MB` cứng trên mỗi lần chạy `mcp_execute`.
  - **Timeout:** mặc định `30s`, tối đa `45s` (lệnh nặng > 15s đồng bộ buộc chuyển sang `api.jobs.start`).
  - **Payload cap:** giá trị `return` serialize JSON `<= 32 KB` (+ `console` logs `<= 8 KB`).
  - **Re-entrancy & Call cap:** chặn gọi lồng `mcp_execute` / `mcp_batch`, giới hạn tối đa `32` lời gọi `api.*` trong 1 script.

---

## 5. Kịch bản nghiệm thu bắt buộc (Acceptance Gate)

| # | Kịch bản test | Tiêu chí đạt |
| :-: | :--- | :--- |
| **AC1** | **Smart Truncation & UTF-8/ANSI** | Chạy lệnh sinh `> 50 KB` stdout có mã màu ANSI và ký tự tiếng Việt qua `ws_run_command`: mặc định giữ đúng `2 KB` đầu + `14 KB` cuối (giữ nguyên block `failures:`), không có ký tự vỡ UTF-8 `` và đã strip ANSI; `output_mode: "grep"` trả đúng dòng khớp. |
| **AC2** | **Async Job > 70s, Cursor & Zero Orphan** | Chạy lệnh kéo dài `> 70s` qua `ws_job_start` → `ws_job_poll` nhiều nhịp `15s` dùng `cursor` trả về đúng delta log mới mà không dính `DEADLINE_EXCEEDED`. Test `ws_job_cancel` và `JobManager::cancel_all()` trên tiến trình con lồng nhau xác nhận **0 tiến trình mồ côi**. |
| **AC3** | **Per-Command Approval & Guardrails (YAGNI)** | Chỉ còn 2 nhánh duyệt (`allow_workspace_shell` trong root & `saved_allow_rules`); lệnh chưa cấp quyền hoặc ngoài root luôn bị chặn/buộc duyệt (và fail-fast `APPROVAL_REQUIRED` trong `mcp_execute`); ghi `.env` / `.git/hooks` vẫn bị chặn cứng; `assistant.json` cũ còn `allowPresets` vẫn load bình thường. |
| **AC4** | **Code Mode 1-Turn Loop** | Trong **1 lần gọi `mcp_execute` duy nhất** (JavaScript thuần ES2023), script chạy `cargo test`, regex lọc riêng tên test `FAILED`, đọc 15 dòng code quanh vị trí lỗi, trả về JSON `< 2 KB`. |
| **AC5** | **Sandbox Hardening, FFI Deadline & Code Mode Only** | Unit test xác nhận: (a) infinite loop JS bị cắt đúng guard (`LOOP_ITERATION_LIMIT = 400_000` / `timeout_secs`), (b) `mcp_execute(timeout_secs = 5)` gọi `api.ws.runCommand("Start-Sleep 30")` bị cắt đúng mốc `~5s` (chứng minh `remaining_deadline` xuyên FFI), (c) cấp phát vượt `64 MB` ngắt sạch không crash app, (d) chạm `request_approval` trong sandbox trả ngay `APPROVAL_REQUIRED`, (e) `tools/list` luôn trả đúng 2 tool (`mcp_search`, `mcp_execute`) và `tools/call` giữ passthrough cho duyệt thủ công 1 bước. |
| **AC6** | **Env & Scope Injection Guard** | Kiểm thử `ws_job_start` với `env: { RUSTC_WRAPPER: "..." }` → bị chặn cứng hoặc buộc duyệt 100%; token chỉ có scope `pet:read` gọi `mcp_execute` chạy `api.ws.writeFile` bị trả `ACCESS_DENIED` và `mcp_search` không lộ schema `api.ws.*`. |

---

## 6. Thứ tự triển khai khuyến nghị

1. **PR/Commit 0:** Chốt baseline `v0.8.7` + verify `cargo test` xanh + dọn `rust-pet\graphify-out`.
2. **PR/Commit 1 (Wave 1A + 1B):** `output_filter.rs` (head+ring-tail UTF-8 + strip ANSI) + `jobs.rs` (`Condvar`, `cursor`, `ws_job_list`, `cancel_all`, `WORKER_POOL_SIZE = 16`, env whitelist) + AC1 & AC2.
3. **PR/Commit 2 (Wave 1C — Đã tinh gọn ở v1.3):** Giữ `pwsh` fallback UTF-8 + helper dùng chung `check_command_needs_approval` (`allow_workspace_shell` + `saved_allow_rules`); gỡ bỏ `allow_presets.rs` và hàng nút `DEV ALLOW PRESETS` trên `Studio -> MCP` theo YAGNI + AC3 & AC6 (phần env).
4. **PR/Commit 3 (Wave 2 Core — Code Mode Only):** Dùng pure-Rust `boa_engine = "0.20"` (fallback từ `rquickjs` do `x86_64-pc-windows-gnullvm`) → dựng `code_mode/{mod, registry, sandbox, bindings}.rs` (`has_tool_scope`, `remaining_deadline`, fail-fast `APPROVAL_REQUIRED`, `console.log`, `tools/list` cố định 2 tool) + AC4, AC5, AC6 (phần scope).
5. **Chốt phát hành:** Chạy `.\scripts\deploy-release.ps1` + cập nhật `graphify update .`.
