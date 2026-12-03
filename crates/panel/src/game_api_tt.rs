//! API web cho /tt (DESIGN §2/§5): gọi THẲNG engine `tutien_store()`
//! như `fun.rs::tutien` — JSON action của web map thành mảng args cũ.
//! Không viết lại logic game, không reset state.
//!
//! - `POST /game/api/tt/action` — body `{"t","action","args":[]}`,
//!   trả `{"ok":true,"spec":{...}}` (đúng JSON spec `TuTienReply::Card`).
//! - `GET /game/api/tt/state?t=...` — tóm tắt hoso + trạng thái
//!   boss/tm + danh sách người chơi (cho picker PK).
//! - Sự kiện (§2b) trích từ spec rồi gửi riêng qua `post_game_event_card`.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use serde_json::{json, Value};

use crate::game_api::{post_game_event_card, validate_game_token};
use crate::routes::{query_param, Response};
use crate::PanelState;

/// Trích danh sách sự kiện cần gửi riêng từ 1 spec Tu Tiên (§2b).
/// 1 action → tối đa 1 tin cho mỗi loại sự kiện; thẻ sự kiện đã mang
/// đủ nội dung nên chỉ gửi đúng thẻ đó (không gửi thêm thẻ lên cấp
/// riêng khi thẻ gốc đã nhắc lên cấp).
pub fn extract_tt_events(spec: &Value) -> Vec<Value> {
    let kind = spec.get("kind").and_then(|v| v.as_str()).unwrap_or("");
    let caption = spec.get("caption").and_then(|v| v.as_str()).unwrap_or("");
    match kind {
        // Độ kiếp thành/bại, kết quả PK, đại chiến Tông Môn: luôn 1 tin.
        "dk" | "pk" | "daichien" => vec![spec.clone()],
        // Săn boss: chỉ khi hạ boss (caption "HẠ BOSS ..."), không gửi
        // cho từng đòn đánh thường.
        "boss" if caption.starts_with("HẠ BOSS") => vec![spec.clone()],
        // Lên cấp: caption mang "Lên cấp" (diemdanh/va/van/tinhtoa/
        // luyen...) mà kind chưa phải sự kiện riêng ở trên.
        _ => {
            if caption.contains("Lên cấp") {
                vec![spec.clone()]
            } else {
                vec![]
            }
        }
    }
}

fn err(status: u16, msg: &str) -> Response {
    Response::json(status, json!({"ok": false, "error": msg}))
}

/// Quyền bật/tắt trên web: đúng mẫu `fun.rs::tutien` — chỉ xác minh
/// khi args là on/off/reset/boss on|off/tm auto on|off; admin bot
/// (theo `admin_uids`) hoặc QTV nhóm (tra Zalo API).
async fn can_toggle(ps: &PanelState, thread_id: &str, uid: &str, args: &[String]) -> bool {
    if !commands::fun::needs_toggle_check(args) {
        return false;
    }
    if ps.is_admin_uid(uid) {
        return true;
    }
    ps.is_group_admin(thread_id, uid).await
}

/// Tên hiển thị cho engine: tên hồ sơ đã có > tên Zalo tra được > uid.
async fn display_name_for(
    ps: &PanelState,
    thread_id: &str,
    uid: &str,
) -> String {
    {
        let store = games::tutien_cmd::tutien_store()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(p) = store.state().get(thread_id, uid) {
            return p.name.clone();
        }
    }
    if let Some(name) = ps.resolve_display_name(uid).await {
        return name;
    }
    uid.to_string()
}

pub async fn handle_action(body: &[u8], ps: &Arc<PanelState>) -> Response {
    let value: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return err(400, "JSON không hợp lệ"),
    };
    let token = value.get("t").and_then(|v| v.as_str()).unwrap_or("");
    let rec = match validate_game_token(token, "tt") {
        Some(r) => r,
        None => return err(401, "Link hết hạn — gõ lại /tt trong nhóm để lấy link mới"),
    };
    let action = value
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if action.is_empty() {
        return err(400, "Thiếu action");
    }
    // Body < 7KB (health server đọc 1 lần 8KB); args tối đa 12 từ.
    let mut args: Vec<String> = vec![action.clone()];
    if let Some(arr) = value.get("args").and_then(|v| v.as_array()) {
        for a in arr.iter().take(12) {
            if let Some(s) = a.as_str() {
                let s = s.trim();
                if !s.is_empty() && s.chars().count() <= 80 {
                    args.push(s.to_string());
                }
            }
        }
    }
    // on/off/reset chạy cả khi game tắt (điều khiển admin, như chat).
    let can_toggle = can_toggle(ps, &rec.thread_id, &rec.uid, &args).await;
    let name = display_name_for(ps, &rec.thread_id, &rec.uid).await;
    let out = {
        let mut store = games::tutien_cmd::tutien_store()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        store.handle(games::tutien_cmd::TuTienInput {
            thread_id: &rec.thread_id,
            uid: &rec.uid,
            name: &name,
            args,
            can_toggle,
            now_ms: games::now_ms(),
        })
    };
    let spec = match out.reply {
        games::tutien_cmd::TuTienReply::None => {
            return err(
                200,
                "Game Tu Tiên đang tắt trong nhóm — QTV gõ /tt on để bật.",
            );
        }
        games::tutien_cmd::TuTienReply::Card(spec) => spec,
    };
    // Sự kiện → gửi riêng từng tin về nhóm (§2b), không chặn response.
    // Key dedup = hash (thread + kind + caption): 1 sự kiện chỉ 1 tin.
    for event_spec in extract_tt_events(&spec) {
        let caption_text = event_spec
            .get("caption")
            .and_then(|v| v.as_str())
            .unwrap_or("Phi Thăng Tiên Giới")
            .to_string();
        let kind = event_spec
            .get("kind")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let mut hasher = DefaultHasher::new();
        format!("{}:{}:{}", rec.thread_id, kind, caption_text).hash(&mut hasher);
        let key = format!("tt-event:{}:{:x}", rec.thread_id, hasher.finish());
        let name = ps
            .resolve_display_name(&rec.uid)
            .await
            .unwrap_or_else(|| rec.uid.clone());
        let tag = format!("@{name}");
        let caption = format!("{tag}\nJOHNTRAN\n{caption_text}");
        let mentions = vec![zalo::SendMention {
            uid: rec.uid.clone(),
            pos: 0,
            len: tag.encode_utf16().count() as i64,
        }];
        post_game_event_card(ps, &key, &rec.thread_id, event_spec, caption, mentions);
    }
    Response::json(200, json!({"ok": true, "spec": spec}))
}

pub async fn handle_state(query: &str, ps: &Arc<PanelState>) -> Response {
    let token = query_param(query, "t").unwrap_or("");
    let rec = match validate_game_token(token, "tt") {
        Some(r) => r,
        None => return err(401, "Link hết hạn — gõ lại /tt trong nhóm để lấy link mới"),
    };
    // Hoso qua đúng engine (handle ["hoso"]) để số liệu khớp chat.
    let hoso_spec = {
        let name = display_name_for(ps, &rec.thread_id, &rec.uid).await;
        let mut store = games::tutien_cmd::tutien_store()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        store.handle(games::tutien_cmd::TuTienInput {
            thread_id: &rec.thread_id,
            uid: &rec.uid,
            name: &name,
            args: vec!["hoso".to_string()],
            can_toggle: false,
            now_ms: games::now_ms(),
        })
    };
    let (joined, hoso) = match hoso_spec.reply {
        games::tutien_cmd::TuTienReply::Card(spec) => {
            let joined = spec.get("kind").and_then(|v| v.as_str()) == Some("hoso");
            let data = if joined {
                spec.get("data").cloned().unwrap_or(Value::Null)
            } else {
                Value::Null
            };
            (joined, data)
        }
        games::tutien_cmd::TuTienReply::None => (false, Value::Null),
    };
    let (game_on, boss_auto, tm_auto, players) = {
        let store = games::tutien_cmd::tutien_store()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let state = store.state();
        let prefix = format!("{}:", rec.thread_id);
        let mut players: Vec<Value> = state
            .players
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix))
            .map(|(_, p)| {
                json!({"uid": p.uid, "name": p.name, "lc": p.power()})
            })
            .collect();
        players.sort_by(|a, b| {
            b.get("lc")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                .cmp(&a.get("lc").and_then(|v| v.as_i64()).unwrap_or(0))
        });
        (
            state.is_enabled(&rec.thread_id),
            state.is_boss_auto(&rec.thread_id),
            state.is_tm_auto(&rec.thread_id),
            players,
        )
    };
    Response::json(
        200,
        json!({"ok": true, "state": {
            "uid": rec.uid,
            "game_on": game_on,
            "joined": joined,
            "hoso": hoso,
            "boss_auto": boss_auto,
            "tm_auto": tm_auto,
            "players": players,
        }}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(kind: &str, caption: &str) -> Value {
        json!({"kind": kind, "caption": caption})
    }

    #[test]
    fn extract_tt_events_chi_gui_dung_loai() {
        // Độ kiếp (cả thành lẫn bại), PK, đại chiến: luôn 1 tin.
        assert_eq!(extract_tt_events(&spec("dk", "Độ kiếp thành công!")).len(), 1);
        assert_eq!(extract_tt_events(&spec("dk", "Độ kiếp thất bại")).len(), 1);
        assert_eq!(extract_tt_events(&spec("pk", "PK: A vs B — A thắng!")).len(), 1);
        assert_eq!(extract_tt_events(&spec("daichien", "Đại chiến xong")).len(), 1);
        // Săn boss: chỉ khi hạ boss, không gửi cho đòn đánh thường.
        assert_eq!(extract_tt_events(&spec("boss", "HẠ BOSS Hắc Long!")).len(), 1);
        assert!(extract_tt_events(&spec("boss", "Đánh boss Hắc Long — gây 100 sát thương")).is_empty());
        // Lên cấp qua caption (diemdanh/va/van...): 1 tin.
        assert_eq!(extract_tt_events(&spec("diemdanh", "Điểm danh ngày 3 liên tiếp! Lên cấp 5!")).len(), 1);
        // Hành động thường: không gửi.
        for kind in ["luyen", "an", "ch", "pet", "shop", "choden", "tui", "hoso", "bxh", "tm", "menu", "hd", "notice"] {
            assert!(
                extract_tt_events(&spec(kind, "xem/làm thường, không sự kiện")).is_empty(),
                "{kind} khong duoc gui su kien"
            );
        }
    }
}
