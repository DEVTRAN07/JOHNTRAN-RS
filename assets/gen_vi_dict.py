#!/usr/bin/env python3
"""Tao `vi_dict.tsv` (tu dien Viet local cho /ghepchu + dich vu `apps/jt-api`).

Nguon (da kiem tra 2026-12-05):
  - `vntk/dictionary` @ 2408c9d2c7e6908d166a773b60fd216492326d97, giay phep MIT
    (repo MIT; du lieu goc: wordlist Ho Ngoc Duc + Wiktionary; minhqnd/dictionary
    cung liet ke nguon nay la MIT — cung la nguon cua API dict.minhqnd.com
    ma bot dung truoc day, nen dinh nghia tra ra gan nhu giong het API cu).
  - `data/dictionary.json` (31.327 muc, moi muc co nghia tieng Viet)
  - `data/Viet11K.txt` (11.373 tu/cum thong dung nhat, sap theo ABC)

Quy tac loc (xac dinh, lap lai duoc):
  - Khoa = cum da chuan hoa nhu `games::ghepchu::normalize_phrase`
    (thuong hoa, bo dau to hop roi, chi giu chu cai + 1 khoang trang).
  - Giu cum choi duoc cho /ghepchu (2-3 tu, 5-14 chu cai, moi tu 1-9 chu)
    CHI KHI cum do co mat verbatim trong Viet11K (cum thong dung).
  - Giu tu don (1 tu, 2-9 chu cai) co mat verbatim trong Viet22K
    (22.426 tu/cum thong dung nhat — lay tu `data/Viet22K.txt`).
    (Tong ~9.900 muc, ~930KB UTF-8 — duoi 1MB de day qua push-files.)
  - Nghia = nghia tieng Viet dau tien khong rong, gon khoang trang,
    cat toi da 200 ky tu. Bo muc co ky tu khong phai chu cai/khoang trang.
  - Bo sung (`SUPPLEMENT`, dinh nghia lay tu dictionary.json, tru `xin chao`
    viet tay vi tu dien goc khong co): cac cum chao hoi/cam on thong dung
    ma bo loc tren loai mat.
  - Sap theo khoa (ABC), xuat TSV UTF-8 `tu<TAB>nghia<TAB>nguon`,
    nguon = `vntk` (vntk/dictionary, MIT) hoac `local` (viet tay).

Su dung lai (cho ca bot lan `apps/jt-api`):
  - File dataset dung chung: `assets/vi_dict.tsv` (duong dan tu goc repo).
  - Bot doc bang `include_str!("../../../assets/vi_dict.tsv")`
    trong `crates/games/src/local_dict.rs`.
  - Service `apps/jt-api` doc cung file do (duong dan tuong doi tu
    `apps/jt-api/src/` cung la `../../assets/vi_dict.tsv`)
    hoac dung truc tiep crate `games::local_dict`.

Chay lai:
  python3 assets/gen_vi_dict.py <dictionary.json> <Viet11K.txt> <Viet22K.txt> <vi_dict.tsv>
"""
import hashlib
import json
import sys
import unicodedata

# Cum lay dinh nghia TRUC TIEP tu dictionary.json (co trong dict, bi bo loc loai).
SUPPLEMENT_FROM_DICT = ["cảm ơn", "tạm biệt", "chúc mừng", "làm ơn", "xin lỗi"]
# Cum viet tay (khong co trong dictionary.json): tu -> nghia goc.
SUPPLEMENT_HANDWRITTEN = {"xin chào": "Lời chào khi gặp nhau."}

DEF_CAP = 200


def norm(s: str) -> str:
    out = []
    for c in s.lower():
        if unicodedata.combining(c):
            continue
        out.append(c if c.isalpha() else " ")
    return " ".join("".join(out).split())


def playable(s: str) -> bool:
    p = norm(s)
    w = p.split()
    if not 2 <= len(w) <= 3:
        return False
    letters = sum(1 for c in p if c.isalpha())
    return 5 <= letters <= 14 and all(1 <= len(x) <= 9 for x in w)


def first_def(senses) -> str:
    for s in senses:
        df = (s.get("definition") or "").strip()
        if df:
            return " ".join(df.replace("\t", " ").replace("\n", " ").split())[:DEF_CAP].rstrip()
    return ""


def main(dict_json_path: str, viet11k_path: str, viet22k_path: str, out_path: str) -> None:
    with open(dict_json_path, encoding="utf-8") as f:
        raw = json.load(f)
    common = set()
    for line in open(viet11k_path, encoding="utf-8"):
        n = norm(line)
        if n:
            common.add(n)
    common_single = set()
    for line in open(viet22k_path, encoding="utf-8"):
        n = norm(line)
        if n:
            common_single.add(n)

    entries: dict[str, tuple[str, str]] = {}
    n_playable = n_single = 0
    for key, senses in raw.items():
        nk = norm(key)
        if not nk or any(not (c.isalpha() or c == " ") for c in key):
            continue
        df = first_def(senses)
        if not df:
            continue
        words = nk.split()
        if playable(nk):
            if nk in common:
                entries[nk] = (df, "vntk")
                n_playable += 1
        elif len(words) == 1 and 2 <= len(nk) <= 9 and nk in common_single:
            entries[nk] = (df, "vntk")
            n_single += 1

    for key in SUPPLEMENT_FROM_DICT:
        nk = norm(key)
        if nk not in entries and key in raw:
            df = first_def(raw[key])
            if df:
                entries[nk] = (df, "vntk")
    for key, df in SUPPLEMENT_HANDWRITTEN.items():
        entries.setdefault(norm(key), (df, "local"))

    lines = [f"{k}\t{df}\t{src}" for k, (df, src) in sorted(entries.items())]
    text = "\n".join(lines) + "\n"
    with open(out_path, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    sha = hashlib.sha256(text.encode("utf-8")).hexdigest()
    print(f"entries={len(entries)} playable_in_common={n_playable} single={n_single}")
    print(f"bytes={len(text.encode('utf-8'))} sha256={sha} -> {out_path}")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4])
