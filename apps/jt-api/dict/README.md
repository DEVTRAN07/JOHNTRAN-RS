# Từ điển bundle kèm jt-api

Nguồn: **Free Vietnamese Dictionary Project** (Hồ Ngọc Đức và cộng sự,
1997–2003), giấy phép **GNU GPL-2.0** (xem đầu mỗi mục trong file gốc).
Dự án gốc host ở Đại học Leipzig tới 2024; file gốc được re-host tại
https://everyhue.me/posts/preservering-ho-ngoc-duc-vietnamese-dictionary-dataset/
(tải ngày 2026-12-05).

## File

| File | Gốc | Mục | Nội dung |
| --- | --- | --- | --- |
| `vi-vi.tsv` | `VietViet.zip` → `vv30K.dict.dz` (DICT) | 29.691 | Việt–Việt |
| `vi-en.tsv` | `VietAnh.zip` → `vietanh.dict.dz` (DICT) | 23.429 | Việt–Anh |

Định dạng: 1 mục 1 dòng, `từ \t nghĩa`, UTF-8. Nghĩa đã flatten từ
định dạng DICT (`*` từ loại, `-` nghĩa, `=` ví dụ) nối bằng ` / `.

## Cách convert lại từ file gốc

```bash
curl -sL -o VietAnh.zip https://everyhue.me/media/3019/VietAnh.zip
curl -sL -o VietViet.zip https://everyhue.me/media/3019/VietViet.zip
unzip VietAnh.zip && unzip VietViet.zip
# mỗi .dict.dz là gzip: entry bắt đầu bằng `@từ`, các dòng sau là nghĩa
# cho tới `@` tiếp theo; bỏ entry `00-database-*`.
```

## Giấy phép

GPL-2.0 — được quyền phân phối/sửa đổi kèm giấy phép này, không bảo hành.
Không ghi đè: file này là dữ liệu từ điển, không phải code bot.
