# Từ điển tiếng Việt local — `/ghepchu` + `nt check` + bot solo

Thay API ngoài `dict.minhqnd.com/api/v1` (2026-12-05, nhóm B "API RIÊNG").
Bot không còn gọi HTTP cho từ điển nữa.

## File dùng chung (đường dẫn chính xác)

- **Dataset: `assets/vi_dict.tsv`** — đường dẫn từ gốc repo `DEVTRAN07/JOHNTRAN-RS`.
  - Bot đọc bằng `include_str!("../../../assets/vi_dict.tsv")`
    trong `crates/games/src/local_dict.rs`.
  - Service riêng `apps/jt-api` đọc **cùng file này** — từ
    `apps/jt-api/src/` cũng là `../../assets/vi_dict.tsv`, hoặc dùng
    trực tiếp crate `games::local_dict` (`lookup` / `suggest` /
    `random_playable`). Không copy file sang chỗ khác (1 nguồn duy nhất).
- **Generator: `assets/gen_vi_dict.py`** (xác định, chạy lại được).
- **README này: `assets/vi_dict.README.md`**.

## Định dạng

TSV UTF-8, 1 mục / dòng, đã sắp theo khóa (ABC), không header:

```
từ<TAB>nghĩa<TAB>nguồn
```

- `nguồn` = `vntk` (vntk/dictionary, MIT) hoặc `local` (1 mục viết tay).
- Nghĩa đã gộp khoảng trắng, cắt tối đa 200 ký tự, không tab/xuống dòng.
- Khóa đã chuẩn hóa như `games::ghepchu::normalize_phrase`
  (thường hóa, chỉ chữ cái + 1 khoảng trắng giữa các từ).

## Nguồn + giấy phép

- `vntk/dictionary` @ `2408c9d2c7e6908d166a773b60fd216492326d97`,
  repo MIT: `data/dictionary.json` (31.327 mục, nghĩa tiếng Việt)
  + `data/Viet11K.txt` (11.373 từ/cụm thông dụng nhất)
  + `data/Viet22K.txt` (22.426 từ/cụm thông dụng nhất).
  - Repo vntk công bố MIT. Dữ liệu gốc của nó là wordlist Hồ Ngọc Đức
    + Wiktionary (xem `duyet/vietnamese-wordlist`, GPL-2.0).
  - Cùng dữ liệu này cũng là nguồn của API `dict.minhqnd.com` mà bot
    dùng trước đây (minhqnd liệt kê `vntk/dictionary` là MIT) — nên
    nghĩa trả ra gần như giống hệt API cũ (vd `học sinh` →
    "người học ở bậc phổ thông", khớp mẫu JSON của API).
  - Ghi công hiển thị: `vntk/dictionary (MIT)` (caption ván `gc`,
    `nt check`, `nt words`).
- 1 mục viết tay (`local`): `xin chào` → "Lời chào khi gặp nhau."
  (từ điển gốc không có cụm này).

## Quy tắc lọc (trong `gen_vi_dict.py`)

- Cụm chơi được cho `/ghepchu` (2–3 từ, 5–14 chữ cái, mỗi từ 1–9 chữ)
  **chỉ khi** có mặt verbatim trong Viet11K (cụm thông dụng).
- Từ đơn (1 từ, 2–9 chữ cái) **chỉ khi** có mặt verbatim trong Viet22K.
- Bổ sung: `cảm ơn`, `tạm biệt`, `chúc mừng`, `làm ơn`, `xin lỗi`
  (lấy nghĩa trực tiếp từ `dictionary.json`, bị bộ lọc trên loại mất)
  + `xin chào` (viết tay).
- Nghĩa = nghĩa tiếng Việt đầu tiên không rỗng của mục từ.

## Số liệu (tạo ngày 2026-12-05)

- Tổng: **9.905 mục** — 5.839 cụm chơi được + 4.066 từ đơn.
- Dung lượng: **927.325 byte** UTF-8, sha256
  `83aca4bc401e3029c24307bd274d6333fbc0d5543fba8f1fc6e383cb056e39d2`.
- Phủ tiếng đầu cho bot solo: **2.152 tiếng đầu khác nhau**.
- Tạo lại:
  `python3 assets/gen_vi_dict.py <dictionary.json> <Viet11K.txt> <Viet22K.txt> assets/vi_dict.tsv`
  (tải 3 file nguồn từ `vntk/dictionary` @ commit trên; test
  `local_dict` assert đúng 9.905 mục / 5.839 cụm — đổi dataset thì
  cập nhật cả test đó).

## Nguồn đã kiểm tra mà KHÔNG dùng

- **Full DB `minhqnd/dictionary` (`dictionary.db`, SQLite, Releases)**:
  357.729+ từ / 443.116+ nghĩa, CC BY-SA 4.0 — file nhị phân
  (push-files chỉ nhận text UTF-8), ~749MB (bản mirror trên
  Hugging Face `thinhdevvn/global-dict-db`), cần dep SQLite mới
  (đổi `Cargo.lock`). Chỉ dùng làm nguồn tham khảo, không ship.
- **kaikki.org / Wiktionary dump (vi.wiktionary, JSONL ~1GB)**:
  nghĩa bằng tiếng Anh (không phải nghĩa tiếng Việt mà game cần),
  quá lớn, CC BY-SA.
- **`undertheseanlp/dictionary` (GPL-3.0)**: 79.226 từ có nghĩa —
  copyleft GPL-3.0, không chọn khi đã có nguồn MIT tương đương.
- **`duyet/vietnamese-wordlist` (GPL-2.0)** + **Hunspell `vi_VN.dic`**:
  chỉ có từ, KHÔNG có nghĩa — không thay được lookup.
- **Tải file data 1 lần lúc chạy (runtime download)**: không làm —
  bot phải chạy offline hoàn toàn, không thêm bước tải/caching.

## Hành vi sau khi đổi (giữ format trả lời)

- `/ghepchu` (`nt gc`): câu đố lấy từ pool local (tối đa 160 mục,
  nạp ngẫu nhiên từ 5.839 cụm) rồi rơi về kho dự phòng 30 từ như cũ.
- `nt check <từ>`: tra TSV → kho nghĩa curated (88) → kho dự phòng
  (30). Từ hiếm không có trong 9.905 mục → "Không tìm thấy nghĩa
  tiếng Việt cho: …" (như API trả `exists: false` trước đây).
- Bot solo bí: gợi ý theo tiếng cần nối trên TSV, trả cụm đầu tiên
  có nghĩa, chưa dùng, chơi được; không có thì người thắng như cũ.
- `nt words`: báo số từ local đã nạp /160 + kho dự phòng + nguồn.
- `/checkapi`: gỡ probe "Từ điển" (22 → 21 defs, + Zalo Core = 22
  check lúc chạy). `config.toml` gỡ host `dict.minhqnd.com`
  khỏi `allowed_hosts` (51 → 50 host).
- Nguồn hiển thị đổi: `dict.minhqnd.com (@minhqnd) · CC BY-SA 4.0`
  → `vntk/dictionary (MIT)` (caption ván, `nt check`, `nt words`).
