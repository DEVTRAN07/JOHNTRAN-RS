//! Lưu bền cho [`AntiState`] của pipeline Anti (`handle.rs`).
//!
//! ## Không có struct `AntiState` thứ hai
//! `AntiState` đã tồn tại trong [`crate::handle`] và đang được pipeline dùng
//! thật (`warnings` lồng theo từng `"<key>_warnings"`, `join_history` theo
//! uid, `join_warnings` theo uid). File này KHÔNG định nghĩa lại struct đó
//! (tránh 2 kiểu trùng tên/lệch nhau trong cùng crate) mà chỉ thêm lớp lưu
//! trữ xung quanh nó:
//! - Key store: [`anti_state_key`] = `anti_state:<thread_id>` (đúng như
//!   ghi chú đầu `handle.rs` đã hẹn).
//! - [`to_json`] / [`from_json`] (+ bản chuỗi [`to_json_string`] /
//!   [`from_json_str`], vì store thật lưu chuỗi).
//! - [`AntiStateStore`]: trait để router implement bằng store thật.
//! - Helper đổi state theo đúng ngữ nghĩa pipeline: [`record_warning`],
//!   [`clear_warning`], [`record_join`], [`clear_join`].
//!
//! ## Lệch so với brief gốc (ghi rõ, không giấu)
//! Brief ban đầu mô tả `AntiState` dạng phẳng (`warnings: uid → count`,
//! `join_history: Vec<(uid, timestamp)>`). Dạng đó KHÔNG khớp `handle.rs`:
//! pipeline đếm cảnh cáo theo từng key (`anti_link_warnings`,
//! `anti_nude_warnings`, ...) nên `warnings` phải lồng 2 cấp, và
//! `join_history` phải theo uid để cắt cửa sổ 10 phút từng người. File này
//! giữ nguyên shape của `handle.rs` (shape pipeline đang dùng thật) thay vì
//! tạo thêm 1 shape phẳng rồi phải convert qua lại.
//!
//! ## Lưu ý về `record_join`
//! Logic join trong `handle.rs` hiện đang viết inline (không gọi helper
//! này) vì file đó bị cấm sửa trong đợt này. [`record_join`] ở đây sao chép
//! y hệt ngữ nghĩa đó (cửa sổ 10 phút, lần đầu xóa cảnh cáo, cảnh cáo 1..3,
//! lần 4 kick, lịch sử cắt 10 mốc) để router/test dùng chung; khi nào được
//! sửa `handle.rs` thì nên cho pipeline gọi helper này để khỏi trùng logic.

use serde_json::Value;

use crate::handle::{
    register_violation, AntiState, ViolationOutcome, ANTI_JOIN_WINDOW_MS,
    ANTI_NUDE_WARNING_LIMIT,
};

/// Số mốc join tối đa giữ lại cho 1 uid (như `handle.rs` cắt `len > 10`).
pub const ANTI_JOIN_HISTORY_MAX: usize = 10;

/// Tiền tố key store cho state Anti của 1 nhóm.
pub const ANTI_STATE_KEY_PREFIX: &str = "anti_state:";

/// Key store của nhóm `thread_id`: `anti_state:<thread_id>`.
pub fn anti_state_key(thread_id: &str) -> String {
    format!("{ANTI_STATE_KEY_PREFIX}{thread_id}")
}

// ---------------------------------------------------------------------------
// JSON (lưu bền)
// ---------------------------------------------------------------------------

/// Serialize state thành JSON (shape đúng 3 field của [`AntiState`]).
/// Không bao giờ fail: lỗi serialize (thực tế không xảy ra với struct này)
/// thì trả `{}`.
pub fn to_json(state: &AntiState) -> Value {
    serde_json::to_value(state).unwrap_or(Value::Object(Default::default()))
}

/// Deserialize state từ JSON. Đọc lỗi → state rỗng, không panic.
/// Tolerant theo từng field: field nào hỏng/sai kiểu thì field đó về mặc
/// định, các field còn tốt vẫn giữ (tránh mất toàn bộ vì 1 field hỏng).
pub fn from_json(value: &Value) -> AntiState {
    let warnings = value
        .get("warnings")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let join_history = value
        .get("join_history")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let join_warnings = value
        .get("join_warnings")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    AntiState {
        warnings,
        join_history,
        join_warnings,
    }
}

/// Serialize state thành chuỗi JSON để lưu vào store (store thật lưu chuỗi).
pub fn to_json_string(state: &AntiState) -> String {
    serde_json::to_string(state).unwrap_or_else(|_| "{}".to_string())
}

/// Deserialize state từ chuỗi JSON. Chuỗi hỏng/rỗng → state rỗng, không panic.
pub fn from_json_str(s: &str) -> AntiState {
    if s.trim().is_empty() {
        return AntiState::default();
    }
    match serde_json::from_str::<Value>(s) {
        Ok(v) => from_json(&v),
        Err(_) => AntiState::default(),
    }
}

// ---------------------------------------------------------------------------
// Trait store (router implement bằng store thật)
// ---------------------------------------------------------------------------

/// Nơi lưu bền [`AntiState`] theo nhóm. Router implement bằng store thật
/// (vd `jt-store`: `get`/`set` key [`anti_state_key`] với value là chuỗi
/// từ [`to_json_string`]).
///
/// Trait đồng bộ theo brief: store thật là async nên implementor tự bọc
/// (vd `tokio::task::block_in_place` + `Handle::block_on`) hoặc giữ 1
/// snapshot đồng bộ. `load` fail-open: lỗi/thiếu key → [`AntiState::default`]
/// (mất cảnh cáo còn hơn crash pipeline); `save` trả lỗi để router log.
pub trait AntiStateStore {
    /// Đọc state của nhóm; lỗi/thiếu key → state rỗng.
    fn load(&self, thread_id: &str) -> AntiState;
    /// Ghi state của nhóm. Lỗi → `Err` kèm message để router log.
    fn save(&self, thread_id: &str, state: &AntiState) -> Result<(), String>;
}

// ---------------------------------------------------------------------------
// Helper đổi state (đúng ngữ nghĩa pipeline trong handle.rs)
// ---------------------------------------------------------------------------

/// Kết quả ghi nhận 1 lần vào lại nhóm (như luồng anti-join trong handle.rs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinOutcome {
    /// Lần vào đầu tiên trong cửa sổ (đã xóa cảnh cáo join cũ nếu có).
    FirstJoin,
    /// Cảnh cáo lần thứ `n` (1..3).
    Warned(u8),
    /// Đã đủ 3 lần, lần này phải kick.
    ShouldKick,
}

/// Đăng ký 1 lần vi phạm cho `uid` vào map `warnings_key` của `state`
/// (vd `"anti_link_warnings"`). Trả [`ViolationOutcome::Warned(n)`]
/// (counter đã tăng) hoặc [`ViolationOutcome::ShouldKick`] ở lần vi phạm
/// thứ 4. Ủy quyền cho [`register_violation`] của pipeline.
pub fn record_warning(
    state: &mut AntiState,
    warnings_key: &str,
    uid: &str,
) -> ViolationOutcome {
    register_violation(state, warnings_key, uid)
}

/// Xóa bộ đếm cảnh cáo của `uid` trong map `warnings_key` — router gọi sau
/// khi kick thành công (tương ứng action `ClearWarning` của pipeline; kick
/// lỗi thì KHÔNG gọi, giữ counter = 3 để thử lại lần sau). Map rỗng thì bỏ
/// luôn key để JSON gọn.
pub fn clear_warning(state: &mut AntiState, warnings_key: &str, uid: &str) {
    if let Some(map) = state.warnings.get_mut(warnings_key) {
        map.remove(uid);
        if map.is_empty() {
            state.warnings.remove(warnings_key);
        }
    }
}

/// Ghi nhận 1 lần `uid` vào lại nhóm tại `now_ms` — sao chép y hệt luồng
/// anti-join trong `handle.rs`: giữ lại mốc trong cửa sổ
/// [`ANTI_JOIN_WINDOW_MS`] (10 phút), thêm mốc mới, cắt lịch sử về tối đa
/// [`ANTI_JOIN_HISTORY_MAX`] mốc mới nhất; lần đầu → [`JoinOutcome::FirstJoin`]
/// (xóa cảnh cáo join cũ); sau đó cảnh cáo 1..3 → [`JoinOutcome::Warned`];
/// lần thứ 4 → [`JoinOutcome::ShouldKick`].
pub fn record_join(state: &mut AntiState, uid: &str, now_ms: u64) -> JoinOutcome {
    let history_len = {
        let history = state.join_history.entry(uid.to_string()).or_default();
        history.retain(|t| now_ms.saturating_sub(*t) <= ANTI_JOIN_WINDOW_MS);
        history.push(now_ms);
        history.len()
    };
    if history_len == 1 {
        // Lần vào đầu tiên: lập mốc, xóa cảnh cáo cũ (nếu có).
        state.join_warnings.remove(uid);
        return JoinOutcome::FirstJoin;
    }
    if let Some(history) = state.join_history.get_mut(uid) {
        let len = history.len();
        if len > ANTI_JOIN_HISTORY_MAX {
            history.drain(..len - ANTI_JOIN_HISTORY_MAX);
        }
    }
    let current = state
        .join_warnings
        .get(uid)
        .copied()
        .unwrap_or(0)
        .min(ANTI_NUDE_WARNING_LIMIT);
    if current < ANTI_NUDE_WARNING_LIMIT {
        let next = current + 1;
        state.join_warnings.insert(uid.to_string(), next);
        JoinOutcome::Warned(next)
    } else {
        state
            .join_warnings
            .insert(uid.to_string(), ANTI_NUDE_WARNING_LIMIT);
        JoinOutcome::ShouldKick
    }
}

/// Xóa lịch sử + cảnh cáo anti-join của `uid` — router gọi sau khi kick
/// thành công (tương ứng action `ClearJoinRecord` của pipeline).
pub fn clear_join(state: &mut AntiState, uid: &str) {
    state.join_history.remove(uid);
    state.join_warnings.remove(uid);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    fn sample_state() -> AntiState {
        let mut s = AntiState::default();
        s.warnings.insert(
            "anti_link_warnings".to_string(),
            HashMap::from([("U1".to_string(), 2u8), ("U2".to_string(), 1u8)]),
        );
        s.join_history
            .insert("U9".to_string(), vec![1_000, 2_000, 3_000]);
        s.join_warnings.insert("U9".to_string(), 1u8);
        s
    }

    #[test]
    fn key_dung_dinh_dang() {
        assert_eq!(anti_state_key("123"), "anti_state:123");
        assert!(anti_state_key("123").starts_with(ANTI_STATE_KEY_PREFIX));
    }

    #[test]
    fn json_round_trip_giu_nguyen_du_lieu() {
        let s = sample_state();
        let back = from_json(&to_json(&s));
        assert_eq!(back, s);
        let back_str = from_json_str(&to_json_string(&s));
        assert_eq!(back_str, s);
    }

    #[test]
    fn to_json_dung_shape_3_field() {
        let v = to_json(&sample_state());
        assert!(v.get("warnings").is_some());
        assert!(v.get("join_history").is_some());
        assert!(v.get("join_warnings").is_some());
        assert_eq!(v["warnings"]["anti_link_warnings"]["U1"], 2);
        assert_eq!(v["join_history"]["U9"], serde_json::json!([1_000, 2_000, 3_000]));
    }

    #[test]
    fn json_hong_ve_rong_khong_panic() {
        assert_eq!(from_json_str(""), AntiState::default());
        assert_eq!(from_json_str("   "), AntiState::default());
        assert_eq!(from_json_str("khong-phai-json"), AntiState::default());
        assert_eq!(from_json_str("[1,2,3]"), AntiState::default());
        assert_eq!(from_json(&Value::Null), AntiState::default());
        assert_eq!(from_json(&serde_json::json!({"warnings": "sai-kieu"})), AntiState::default());
    }

    #[test]
    fn json_hong_1_field_giu_field_khac() {
        // warnings sai kiểu → field đó về rỗng, join_warnings còn tốt vẫn giữ.
        let v = serde_json::json!({
            "warnings": "sai-kieu",
            "join_warnings": { "U9": 2 },
        });
        let s = from_json(&v);
        assert!(s.warnings.is_empty());
        assert_eq!(s.join_warnings.get("U9").copied(), Some(2));
        assert!(s.join_history.is_empty());
        // Count vượt u8 (300) → field đó về rỗng, không panic.
        let v2 = serde_json::json!({ "join_warnings": { "U9": 300 } });
        assert_eq!(from_json(&v2), AntiState::default());
        // Thiếu field → field đó mặc định, field có vẫn giữ.
        let v3 = serde_json::json!({ "join_history": { "U9": [5] } });
        let s3 = from_json(&v3);
        assert!(s3.warnings.is_empty());
        assert_eq!(s3.join_history.get("U9").map(|v| v.len()), Some(1));
    }

    #[test]
    fn warnings_tang_3_lan_roi_kick() {
        let mut s = AntiState::default();
        assert_eq!(
            record_warning(&mut s, "anti_link_warnings", "U1"),
            ViolationOutcome::Warned(1)
        );
        assert_eq!(
            record_warning(&mut s, "anti_link_warnings", "U1"),
            ViolationOutcome::Warned(2)
        );
        assert_eq!(
            record_warning(&mut s, "anti_link_warnings", "U1"),
            ViolationOutcome::Warned(3)
        );
        // Lần thứ 4 → kick, counter giữ 3.
        assert_eq!(
            record_warning(&mut s, "anti_link_warnings", "U1"),
            ViolationOutcome::ShouldKick
        );
        assert_eq!(s.warnings["anti_link_warnings"]["U1"], 3);
        // Key khác đếm riêng.
        assert_eq!(
            record_warning(&mut s, "anti_word_warnings", "U1"),
            ViolationOutcome::Warned(1)
        );
    }

    #[test]
    fn clear_warning_xoa_va_dem_lai_tu_dau() {
        let mut s = AntiState::default();
        record_warning(&mut s, "anti_link_warnings", "U1");
        record_warning(&mut s, "anti_link_warnings", "U1");
        clear_warning(&mut s, "anti_link_warnings", "U1");
        // Map rỗng thì bỏ luôn key.
        assert!(!s.warnings.contains_key("anti_link_warnings"));
        // Đếm lại từ đầu.
        assert_eq!(
            record_warning(&mut s, "anti_link_warnings", "U1"),
            ViolationOutcome::Warned(1)
        );
        // Xóa uid/key không tồn tại → không panic, không đổi gì.
        clear_warning(&mut s, "anti_link_warnings", "U-KHONG-CO");
        clear_warning(&mut s, "key-khong-co", "U1");
        assert_eq!(s.warnings["anti_link_warnings"]["U1"], 1);
    }

    #[test]
    fn join_lan_dau_warn_3_lan_roi_kick() {
        let mut s = AntiState::default();
        assert_eq!(record_join(&mut s, "U9", 1_000), JoinOutcome::FirstJoin);
        assert_eq!(record_join(&mut s, "U9", 2_000), JoinOutcome::Warned(1));
        assert_eq!(record_join(&mut s, "U9", 3_000), JoinOutcome::Warned(2));
        assert_eq!(record_join(&mut s, "U9", 4_000), JoinOutcome::Warned(3));
        assert_eq!(record_join(&mut s, "U9", 5_000), JoinOutcome::ShouldKick);
        // Kick xong mà chưa clear thì lần sau vẫn kick (counter giữ 3).
        assert_eq!(record_join(&mut s, "U9", 6_000), JoinOutcome::ShouldKick);
        assert_eq!(s.join_warnings.get("U9").copied(), Some(3));
    }

    #[test]
    fn join_history_cat_10_moc_moi_nhat() {
        let mut s = AntiState::default();
        // 12 lần vào trong cửa sổ 10 phút (mốc cách nhau 1s).
        for i in 0..12u64 {
            record_join(&mut s, "U9", 1_000 + i * 1_000);
        }
        let h = &s.join_history["U9"];
        assert_eq!(h.len(), 10);
        // Chỉ giữ 10 mốc mới nhất: mốc đầu còn lại là lần vào thứ 3.
        assert_eq!(h[0], 3_000);
        assert_eq!(*h.last().unwrap(), 12_000);
    }

    #[test]
    fn join_qua_cua_so_10_phut_tinh_lai_tu_dau() {
        let mut s = AntiState::default();
        record_join(&mut s, "U9", 1_000);
        record_join(&mut s, "U9", 2_000);
        assert_eq!(s.join_warnings.get("U9").copied(), Some(1));
        // Vào lại sau 11 phút: mốc cũ ngoài cửa sổ bị bỏ → tính như lần đầu.
        assert_eq!(
            record_join(&mut s, "U9", 1_000 + 11 * 60 * 1_000),
            JoinOutcome::FirstJoin
        );
        assert_eq!(s.join_history["U9"].len(), 1);
        assert!(!s.join_warnings.contains_key("U9"));
    }

    #[test]
    fn clear_join_xoa_lich_su_va_canh_cao() {
        let mut s = AntiState::default();
        record_join(&mut s, "U9", 1_000);
        record_join(&mut s, "U9", 2_000);
        clear_join(&mut s, "U9");
        assert!(!s.join_history.contains_key("U9"));
        assert!(!s.join_warnings.contains_key("U9"));
        // Vào lại sau clear → lần đầu.
        assert_eq!(record_join(&mut s, "U9", 3_000), JoinOutcome::FirstJoin);
        // Clear uid không tồn tại → không panic.
        clear_join(&mut s, "U-KHONG-CO");
    }

    /// Store trong bộ nhớ để test trait (router implement thật bằng jt-store).
    struct MemStore {
        map: Mutex<HashMap<String, String>>,
    }

    impl MemStore {
        fn new() -> Self {
            Self {
                map: Mutex::new(HashMap::new()),
            }
        }
    }

    impl AntiStateStore for MemStore {
        fn load(&self, thread_id: &str) -> AntiState {
            let map = self.map.lock().unwrap();
            map.get(&anti_state_key(thread_id))
                .map(|s| from_json_str(s))
                .unwrap_or_default()
        }

        fn save(&self, thread_id: &str, state: &AntiState) -> Result<(), String> {
            let mut map = self.map.lock().unwrap();
            map.insert(anti_state_key(thread_id), to_json_string(state));
            Ok(())
        }
    }

    #[test]
    fn store_trait_save_load_round_trip() {
        let store = MemStore::new();
        // Chưa có gì → state rỗng.
        assert_eq!(store.load("T1"), AntiState::default());
        let mut s = sample_state();
        record_warning(&mut s, "anti_spam_warnings", "U5");
        store.save("T1", &s).unwrap();
        assert_eq!(store.load("T1"), s);
        // Nhóm khác không lẫn.
        assert_eq!(store.load("T2"), AntiState::default());
        // Ghi đè nhóm khác không ảnh hưởng nhóm cũ.
        store.save("T2", &AntiState::default()).unwrap();
        assert_eq!(store.load("T1"), s);
    }
}
