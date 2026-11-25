# Tự cập nhật bot trên Mac và Android

## Cài đặt lần đầu

Thư mục dự án phải tạo bằng Git clone, không phải tải file ZIP.

```bash
git clone https://github.com/DEVTRAN07/JOHNTRAN-JS.git
cd JOHNTRAN-JS
cargo build --release -p john-tran
```

Giữ lại `.env`, `config.toml`, `account.json`, `cookie.json` và `data/`
theo cấu hình riêng của từng máy. Không sao chép file `target/` đã build
từ Mac sang Android.

## Cập nhật khi bot đang chạy

Chạy bot bằng supervisor:

```bash
./target/release/john-tran-supervisor -- /duong/dan/toi/JOHNTRAN-JS
```

Từ tài khoản quản trị bot (quyền 2), gửi lệnh trong nhóm Zalo:

```text
/update
```

Supervisor làm 3 việc:

1. Dừng bot con trước khi thay đổi file.
2. Lấy code mới (`git pull`, chỉ fast-forward), build lại
   (`cargo build --release`) nếu code đổi.
3. Chạy lại bot. Bot gửi tin báo kết quả về đúng nhóm đã gọi lệnh.

Dữ liệu cục bộ (`data/`, `config.toml`, `account.json`, `cookie.json`)
được giữ nguyên, không bị ghi đè.

## Cập nhật tay (không cần supervisor)

```bash
cd JOHNTRAN-JS
git pull origin main
cargo build --release -p john-tran
./target/release/john-tran
```

## Android (Termux)

Bot chạy trên Android qua Termux, luân phiên với máy Mac (không chạy
cùng lúc). Cần build bản `aarch64-linux-android` rồi chép sang điện thoại
cùng thư mục `config.toml` + `data/`. Đổi máy chạy thì quét lại mã QR
trên máy đó, hoặc chép thư mục `data/` sang.

iPhone không chạy trực tiếp được file bot. Trên iPhone, điện thoại chỉ
để quét mã QR đăng nhập và dùng Zalo.
