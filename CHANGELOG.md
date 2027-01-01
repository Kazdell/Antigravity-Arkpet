# CHANGELOG.md — Lịch sử Phiên bản Antigravity ArkPet (`rust-pet`)

Mọi thay đổi đáng chú ý của dự án được ghi nhận theo phiên bản dưới đây.

---

## [Unreleased]

## [0.8.17] — 2027-01-01

### Cải tiến
- **ArkPet Relay & Kết nối MCP:** Bổ sung ArkPet Relay cho URL HTTPS cố định, tự kiểm tra và phục hồi kết nối công khai, sửa lỗi treo khi kết nối lại.
- **Tối ưu hiệu năng & Giao diện Studio:** Giảm tải CPU/RAM khi chạy nền, làm mượt phản hồi giao diện, cải thiện bố cục tab Hệ thống, quản lý phiên và phân quyền công cụ MCP.
- **Ổn định & Bảo trì:** Tinh gọn cấu trúc mã nguồn, tăng cường kiểm soát chất lượng và độ tin cậy khi vận hành.

## [0.8.16] — 2026-12-30

### Cải tiến
- **Ổn định mạng & Funnel:** Tự phục hồi khi đổi mạng, hỗ trợ proxy và giữ kết nối khi máy thức dậy hoặc chạy nền.
- **Phiên MCP & Nhật ký:** Lưu phiên bị thu hồi bền vững qua khởi động lại và tách rõ lỗi timeout/exit của lệnh shell.
- **Dev Mode Admin Hot-Switch:** Chuyển nhanh chế độ quản trị mà không làm gián đoạn Funnel hay phiên MCP.
- **Tối ưu Studio & Sandbox:** Tăng tốc cắt chữ giao diện, sửa tràn nút cuộn, giảm cấp phát thừa ở Tab Quota và siết an toàn JS sandbox.

## [0.8.15] — 2026-12-30

### Cải tiến
- **Nâng cấp MCP Engine:** Cập nhật JS sandbox mới hơn, tối ưu khởi chạy và bổ sung chế độ chạy tuần tự thuần Rust dự phòng.
- **Quản lý phiên MCP trên Studio:** Thêm mục **Phiên** để xem trạng thái kết nối trực tiếp, dọn phiên chết và ngắt phiên thủ công có xác nhận.
- **Ổn định kết nối & hiệu năng:** Tích hợp tối ưu render/bộ nhớ Studio, vá lỗi rớt Tailscale Funnel và tự kết nối lại OAuth ổn định hơn.
- **Chất lượng & bảo mật:** Vá đồng bộ kết nối, siết an toàn truy cập tệp, dọn tài nguyên thừa và hoàn thiện đa ngôn ngữ (3 ngôn ngữ).

## [0.8.13] — 2026-12-29

### Cải tiến
- **Đại tu giao diện & trải nghiệm:** Làm mới Pet Studio, menu khay hệ thống và các cửa sổ phụ theo hệ màu Catppuccin sáng/tối, thêm sidebar thu gọn, bố cục chọn nhân vật kèm xem thử trang phục trực tiếp và hỗ trợ kính mờ Mica ổn định hơn.
- **Chuẩn hóa MCP & bảo mật phiên:** Nâng cấp giao thức kết nối MCP, tách bạch quyền truy cập và ràng buộc phiên theo chủ thể, gỡ bỏ hoàn toàn các cơ chế xác thực cũ và tăng cường an toàn kết nối công khai cùng tác vụ nền.
- **Reflex Engine & Kill-Switch:** Bổ sung vòng điều khiển tự động theo vùng ảnh đa màn hình, tự chặn khi có Anti-Cheat và hỗ trợ dừng khẩn cấp.
- **Dọn dẹp & nâng cao khả năng bảo trì:** Tái cấu trúc các module lớn, loại bỏ mã thừa/cấu hình cũ, xử lý các điểm có nguy cơ lỗi và tinh gọn mã nguồn theo chuẩn dự án.

## [0.8.10] — 2026-12-28

### Cải tiến
- **MCP đa phiên, tự phục hồi mạng & Swarm:** Mở rộng chịu tải đa phiên song song tách riêng làn đọc/ghi, tự nối lại khi đổi Wi-Fi, thêm bảng trạng thái Swarm dùng chung cùng các nút **Force Reconnect**, **Test MCP** và **Copy Diag** trên Studio/khay hệ thống.
- **Công cụ Workspace & chuẩn MCP:** Bổ sung sửa file theo diff có rollback, di chuyển/xóa an toàn kèm Undo, lọc glob/stat/đọc cuối file, thu hồi phiên OAuth, duyệt lệnh không chặn luồng và tự thử lại khi gặp khóa file Windows.
- **Tối ưu hiệu năng:** Tăng tốc đáng kể thời gian nạp danh mục nhân vật và tìm kiếm mã nguồn (tự dò Ripgrep an toàn, tối ưu bộ quét dự phòng).

## [0.8.9] — 2026-12-26

### Cải tiến
- **MCP đa phiên & tự phục hồi kết nối:** Nâng cấp tầng HTTP xử lý mượt nhiều phiên chat song song, tự nén Gzip phản hồi, hỗ trợ khôi phục phiên tùy chọn sau khi khởi động lại và tự động kết nối lại Tailscale/Cloudflare ổn định hơn.
- **Công cụ Workspace nhanh & an toàn hơn:** Thêm kiểm tra Git chỉ đọc không cần duyệt shell, tự động sao lưu trước khi sửa để hoàn tác nhanh, tăng tốc tìm kiếm mã nguồn bằng Ripgrep và mở rộng chặn file bí mật.
- **Pet Studio & hệ thống:** Chuyển điều khiển Studio sang phong cách phẳng gọn gàng hơn, hiển thị trạng thái MCP Code Mode trực quan và dọn gọn kiến trúc mã nguồn cùng tài liệu.

## [0.8.8] — 2026-12-25

### Cải tiến
- **Giao diện Pet Studio (DirectWrite, Win11 Mica & Easing):** nâng cấp hiển thị chữ sắc nét hơn (tối ưu dấu tiếng Việt/CJK và DPI cao), hỗ trợ nền kính mờ Mica trên Windows 11 (tự fallback Obsidian trên Windows 10), và bổ sung hiệu ứng chuyển động mượt 150ms cho chuyển tab, toggle, hover và cuộn trang.
- **Độ ổn định & tốc độ MCP Server:** tăng gấp đôi năng lực xử lý đồng thời và giới hạn lệnh cho làm việc đa phiên, bổ sung cơ chế chống rớt kết nối (`403`/timeout CLI), tự động phục hồi Tailscale Funnel an toàn theo ý định người dùng, và cô lập lỗi panic để server không sập.

---

## [0.8.7] — 2026-12-25

### Thêm mới
- **Vật lí lắc khi nắm kéo:** Nhân vật tự nghiêng, vẩy theo tốc độ kéo và tự lật hướng mượt mà khi nắm lắc trên màn hình.
- **Tương tác đàn & đồng hành nâng cao:** Hỗ trợ chế độ đội hình, tương tác theo nhóm/cặp và độ thân thiết động giữa các nhân vật.
- **Tiện ích hằng ngày:** Thêm Pomodoro tập trung, phản ứng theo nhạc đang phát, giọng nói tương tác, đồ chơi (Prop) trên màn hình và trò chuyện ngắn tự động.
- **Nhận diện ngữ cảnh làm việc:** Tự điều chỉnh hành vi theo ứng dụng đang mở, phản ứng khi lập trình và ghi nhớ vị trí trên nhiều màn hình.
- **Phím tắt & điều khiển nhanh:** Hỗ trợ phím tắt toàn cục, đổi kích thước nhanh bằng `Ctrl + Scroll`, chế độ mờ khi rê chuột và chế độ an toàn khi khởi động lại sau lỗi.

### Cải tiến
- **Pet Studio & Cài đặt:** Làm mới giao diện gọn gàng hơn, tinh gọn tab Cài đặt (Cơ bản / Nâng cao), thêm 3 Preset 1-click và thanh trượt chỉnh kích thước/độ mờ.
- **HoverDock:** Rút gọn thanh công cụ nổi về 4–5 nút cốt lõi kèm chú thích đa ngôn ngữ (`vi`/`en`/`zh`) và chuyển nút ném đồ chơi vào menu khay hệ thống.
- **Tối ưu hiệu năng:** Giảm mức tiêu thụ CPU/RAM, tối ưu tốc độ khung hình theo nguồn pin và cải thiện thời gian tải nhân vật.
- **Hành vi & hiển thị tự nhiên hơn:** Giới hạn chiều rộng bong bóng thoại gọn gàng khi phóng to nhân vật và cân bằng lại tần suất, nhịp diễn của hành động tương tác.
- **MCP & chẩn đoán:** Hỗ trợ theo dõi/hủy tác vụ chạy nền ngay trong Studio và thu gọn thẻ trạng thái khi nghỉ.

---

## [0.8.6] — 2026-12-24
- **MCP Code Mode Only (`boa_engine = "0.20"`):** Chuyển hẳn sang 2 tool lõi (`mcp_search` + `mcp_execute` ES2023 sandbox), gỡ bỏ hoàn toàn `legacy`/`hybrid` và `mcp_mode`; giữ `tools/call` passthrough cho duyệt thủ công 1 bước sau fail-fast `APPROVAL_REQUIRED`; khớp OAuth scope 1-1.
- **Smart Truncation & Async Job Runner:** Buffer `4 KB` head + `128 KB` ring-tail căn biên UTF-8, strip ANSI, `NO_COLOR=1`, `grep` thuần Rust, `pwsh`/PS 5.1 UTF-8; `ws_job_start/poll/cancel/list` với `Condvar`, `cursor` delta, `env` whitelist, `WORKER_POOL_SIZE = 16`, và `cancel_all()` chống tiến trình mồ côi.
- **YAGNI Approval:** Gỡ bỏ `allow_presets` (`rust_dev`, `node_dev`, `qa_tools`), giữ 1 nguồn chân lý `check_command_needs_approval` (`allow_workspace_shell` + `saved_allow_rules`).
- **UIA Bridge & Desktop Control:** Bổ sung `uia_bridge.c` và mở rộng `desktop_tools/{observe, parse}.rs`.

## [0.8.5]
- Bổ sung `mcp-stdio-bridge.mjs` và cải thiện native telemetry.

## [0.8.4]
- Refactor giao diện **PRTS Tactical UI v1.1** (`tiny_skia` + Win32 GDI), thêm desktop interact HUD, sửa lỗi vật lý & capture màn hình.

## [0.8.0]
- Phát hành **Social Chemistry (`SocialDirector` + `AffinityStore`)**, **Studio UI v2**, và `mcp_batch`.

## [0.4.0 – 0.7.0]
- Nền tảng render Spine 3.8 gốc trên Rust, hỗ trợ 711 Operator/Boss, companion cơ bản và tích hợp Antigravity IDE giai đoạn đầu.
