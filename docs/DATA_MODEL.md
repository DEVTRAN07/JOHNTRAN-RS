# Dữ liệu bot lưu những gì, ở đâu

## Nơi lưu

Mặc định bot dùng file JSON trên máy: `data/store.json`.
Đổi file bằng biến môi trường `JT_DB_FILE`.

Nếu có đủ `SUPABASE_URL` + `SUPABASE_SERVICE_KEY`, bot lưu lên Supabase
thay vì file JSON. Không có 2 biến này thì bot tự dùng file JSON.
Xem cách tạo bảng trong `docs/SUPABASE_SETUP.md`.

## Các bảng

| Bảng | Khóa | Lưu gì |
|---|---|---|
| `bot_threads` | ID nhóm | Cài đặt từng nhóm: bot bật/tắt, 22 cờ Anti, lệnh tắt riêng, đếm topchat |
| `bot_users` | ID người dùng | Dữ liệu người dùng, quyền admin/support |
| `bot_metrics` | Khóa metric | Thống kê: lệnh nào chạy bao nhiêu lần |
| `bot_stats` | Tên | Trạng thái bot (để panel đọc) |
| `bot_media_cache` | Khóa cache | Thông tin file media đã tải (bảng có trong `supabase/schema.sql`; bản Rust hiện cache media trên đĩa máy thay vì bảng này) |

Mỗi bảng có 3 cột: `id` (khóa), `data` (nội dung dạng JSON), `updated_at`
(giờ sửa lần cuối). Code đọc/ghi nằm trong `crates/store/src/supabase.rs`
và `crates/store/src/json.rs`.

## File chạy khác (không phải bảng)

| File | Để làm gì |
|---|---|
| `data/store.json` | Toàn bộ dữ liệu khi chạy bằng file JSON |
| `data/update-request.json` | Lệnh `/update` ghi yêu cầu, supervisor đọc |
| `data/update-result.json` | Supervisor ghi kết quả update, bot đọc rồi báo về nhóm |
| `data/message_cache.json` | Ảnh chụp nhanh tin nhắn vừa qua (worker `message-cache`) |
| `theme/selection.json` | Ảnh nền đang chọn cho thẻ Canvas |
| `account.json`, `cookie.json` | Thông tin đăng nhập Zalo (không commit) |
| `qr.png` | Mã QR đăng nhập (tạo lúc chạy, không commit) |

## Lưu ý

- Không xóa `data/` khi cập nhật bot.
- File `data/*` đã nằm trong `.gitignore` nên không bị đẩy lên GitHub.
- Khóa `service_role` của Supabase chỉ dùng ở máy chủ, không đưa vào
  code hay trang web.
