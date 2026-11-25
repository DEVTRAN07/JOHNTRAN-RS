# Lệnh STK Discord — tải khung từ raw GitHub

Lệnh `/stk` ghép khung trang trí Discord lên ảnh. Khung không nằm
trong repo bot mà tải từ kho công khai lúc chạy:

- Repository: https://github.com/DEVTRAN07/Discord-decor
- Raw URL: https://raw.githubusercontent.com/DEVTRAN07/Discord-decor/main/
- Kho có đủ `menu.jpg` và 200 file khung PNG.

## Cách dùng

1. Gửi ảnh, sticker, GIF hoặc video vào Zalo.
2. Reply đúng tin media đó.
3. Gõ `/stk` để xem menu 200 khung.
4. Reply ảnh/sticker/GIF/video rồi gõ `/stk 1` đến `/stk 200` để ghép khung.

Khi không reply media, bot thử lấy ảnh đại diện Zalo của người gửi lệnh.
Nếu media reply bị lỗi, bot thử dùng ảnh đại diện của chủ tin được reply.

## Cách tải ảnh và cache

- Bot không chứa 200 ảnh trong repo.
- `/stk` chỉ tải `menu.jpg`.
- `/stk N` chỉ tải file PNG của khung số N, không tải toàn bộ kho.
- Ảnh tải về được lưu cache trên máy chạy bot. Cache mặc định giữ 7 ngày;
  hết hạn bot thử tải lại từ raw GitHub.
- Nếu raw GitHub tạm lỗi nhưng cache cũ còn hạn, bot dùng tiếp cache cũ.
- Đổi thư mục cache bằng biến môi trường `STK_DISCORD_CACHE_DIR`.
- Đổi nguồn raw bằng biến môi trường `STK_DISCORD_RAW_BASE_URL`.
- Không cần token GitHub vì repo tài nguyên là public.

Danh sách 200 khung nằm sẵn trong code
(`crates/commands/src/autocmds.rs`, bảng `STK_CATALOG`).
