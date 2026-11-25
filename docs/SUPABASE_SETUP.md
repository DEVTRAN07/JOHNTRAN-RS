# Kết nối bot với Supabase

Supabase là nơi lưu dữ liệu bền vững thay cho file JSON trên máy.
Không bắt buộc: không có Supabase thì bot vẫn chạy bằng `data/store.json`.

## 1. Tạo project và lấy key

1. Tạo một project trong Supabase.
2. Mở **Project Settings → API Keys**.
3. Sao chép **Project URL**.
4. Tạo/lấy **Secret API key** có dạng `sb_secret_...`.
   Đây là key server-side. Không dùng publishable key.
5. Không gửi Secret key trong chat, không commit vào Git.

Bot ưu tiên `SUPABASE_SECRET_KEY`. Tên cũ `SUPABASE_SERVICE_KEY`
vẫn dùng được.

## 2. Tạo bảng

Mở **SQL Editor → New query** trong Supabase, lấy toàn bộ nội dung
file [`supabase/schema.sql`](../supabase/schema.sql), dán và chạy một lần.

Schema tạo đủ 5 bảng bot dùng:

- `bot_threads`: cài đặt nhóm, bao gồm `bot_enabled`.
- `bot_users`: dữ liệu người dùng.
- `bot_metrics`: thống kê.
- `bot_stats`: thống kê bot.
- `bot_media_cache`: cache metadata media.

Các bảng bật Row Level Security và chỉ cho role `service_role`
(dùng bởi Secret key) đọc/ghi.

## 3. Cấu hình bot

Đặt 2 biến môi trường ở máy chạy bot (hoặc ghi vào file `.env`):

```bash
SUPABASE_URL="https://<project-ref>.supabase.co"
SUPABASE_SECRET_KEY="sb_secret_..."
```

Muốn bot báo lỗi ngay khi thiếu key thì đặt thêm:

```bash
JT_DB_DRIVER=supabase
```

Bỏ trống `JT_DB_DRIVER` thì bot tự chọn Supabase khi đủ cả URL và key,
không đủ thì dùng file JSON.

Chạy lại bot. Kiểm tra log khởi động: bot ghi log khi sync dữ liệu
lên Supabase. Muốn quay về file JSON thì xóa 2 biến trên rồi chạy lại.

## 4. Lưu ý

- Secret key chỉ dùng ở máy chủ. Nếu nghi lộ key, tạo key mới trong
  Supabase rồi cập nhật ở máy chạy bot ngay.
- Không xóa `data/store.json` khi chuyển sang Supabase. File JSON gốc
  vẫn giữ làm bản sao và cho các dữ liệu chạy khác (tài khoản, QR, log).
