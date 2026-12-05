use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub struct DashMap<K, V>(Mutex<HashMap<K, V>>);
impl<K, V> DashMap<K, V> where K: std::cmp::Eq + std::hash::Hash + Clone, V: Clone {
    pub fn new() -> Self { Self(Mutex::new(HashMap::new())) }
    pub fn insert(&self, k: K, v: V) { self.0.lock().unwrap().insert(k, v); }
    pub fn get(&self, k: &K) -> Option<V> { self.0.lock().unwrap().get(k).cloned() }
    pub fn remove(&self, k: &K) { self.0.lock().unwrap().remove(k); }
    pub fn clone_inner(&self) -> HashMap<K, V> { self.0.lock().unwrap().clone() }
}
impl<K,V> Default for DashMap<K,V> where K: std::cmp::Eq + std::hash::Hash + Clone, V: Clone {
    fn default() -> Self { Self::new() }
}

#[derive(Error, Debug)]
pub enum StoreError { #[error("io: {0}")] Io(#[from] std::io::Error), #[error("json: {0}")] Json(#[from] serde_json::Error), #[error("other: {0}")] Other(String) }

// Trước đây Supabase chỉ chạm mirror RAM và luôn Ok — dữ liệu mất khi
// restart mà không báo lỗi. Giờ SupabaseClient gọi PostgREST thật,
// set()/delete() chỉ Ok khi remote đã nhận.
pub enum StoreBackend {
    Json(Arc<json::JsonStore>),
    Supabase(Arc<supabase::SupabaseClient>),
}

pub struct Store { pub backend: StoreBackend }

impl Store {
    pub fn new_json(path: &str) -> Self {
        Self {
            backend: StoreBackend::Json(Arc::new(json::JsonStore::new(path))),
        }
    }
    pub fn new_supabase(url: &str, key: &str) -> Self {
        Self {
            backend: StoreBackend::Supabase(Arc::new(supabase::SupabaseClient::new(url, key))),
        }
    }

    /// Nạp toàn bộ các bảng Supabase vào mirror. Chỉ có tác dụng với
    /// backend Supabase; với Json thì không làm gì.
    /// Nên gọi 1 lần sau khi tạo Store, giống ready() bản JS.
    pub async fn sync(&self) -> Result<(), StoreError> {
        match &self.backend {
            StoreBackend::Json(_) => Ok(()),
            StoreBackend::Supabase(client) => client.sync().await,
        }
    }

    pub async fn get(&self, key: &str) -> Result<Option<String>, StoreError> {
        match &self.backend {
            StoreBackend::Json(p) => p.get(key).await,
            StoreBackend::Supabase(client) => client.get(key).await,
        }
    }
    pub async fn set(&self, key: &str, value: &str) -> Result<(), StoreError> {
        match &self.backend {
            StoreBackend::Json(p) => {
                p.set(key, value).await?;
                // Batch persist (mục 9): set() chỉ đổi RAM + đánh dirty,
                // flusher nền ghi gộp sau 1 chu kỳ — gọi ở đây để task
                // nền được khởi động (JsonStore chỉ giữ &self, không
                // spawn được; Store mới giữ Arc<JsonStore>).
                p.ensure_flusher();
                Ok(())
            }
            StoreBackend::Supabase(client) => client.set(key, value).await,
        }
    }
    pub async fn delete(&self, key: &str) -> Result<(), StoreError> {
        match &self.backend {
            StoreBackend::Json(p) => {
                p.delete(key).await?;
                p.ensure_flusher();
                Ok(())
            }
            StoreBackend::Supabase(client) => client.delete(key).await,
        }
    }
    /// Ghi ngay mọi thay đổi chưa flush ra đĩa (backend JSON; Supabase
    /// ghi remote ngay từng set() nên đây là no-op). Dùng ở đường quan
    /// trọng (rank lên level) và shutdown — xem `JsonStore::flush`.
    pub async fn flush(&self) -> Result<(), StoreError> {
        match &self.backend {
            StoreBackend::Json(p) => p.flush().await,
            StoreBackend::Supabase(_) => Ok(()),
        }
    }
    pub async fn all(&self) -> Result<HashMap<String, String>, StoreError> {
        match &self.backend {
            StoreBackend::Json(p) => p.all().await,
            StoreBackend::Supabase(client) => client.all().await,
        }
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct ThreadData {
    pub prefix: Option<String>,
    pub disabled_commands: Option<Vec<String>>,
    pub admin_only: Option<bool>,
    pub support_only: Option<bool>,
    pub box_only: Option<bool>,
    pub menu_page: Option<i64>,
    pub welcome: Option<bool>,
    pub anti_spam: Option<bool>,
    // 20 cờ anti còn lại — khớp đúng tên key trong
    // crates/anti/src/features.rs ALL_KEYS (21 key, trừ anti_spam
    // đã có ở trên). Toggle anti ghi 1 cờ on/off vào đây.
    // Option<bool>: thiếu field trong dữ liệu cũ → None (serde derive
    // tự coi field Option vắng mặt là None), không lỗi.
    pub anti_card: Option<bool>,
    pub anti_doodle: Option<bool>,
    pub anti_file: Option<bool>,
    pub anti_gif: Option<bool>,
    pub anti_danger_link: Option<bool>,
    pub anti_join: Option<bool>,
    pub anti_link: Option<bool>,
    pub anti_location: Option<bool>,
    pub anti_nude: Option<bool>,
    pub anti_other: Option<bool>,
    pub anti_photo: Option<bool>,
    pub anti_qr: Option<bool>,
    pub anti_reaction: Option<bool>,
    pub anti_undo: Option<bool>,
    pub anti_sticker: Option<bool>,
    pub anti_sticker_spam: Option<bool>,
    pub anti_taghide: Option<bool>,
    pub anti_video: Option<bool>,
    pub anti_voice: Option<bool>,
    pub anti_word: Option<bool>,
    pub bot_enabled: Option<bool>,
    // 3 cờ bật/tắt game theo nhóm (port caro.js / noitu.js / tlmn.js:
    // JS mặc định BẬT — cờ chỉ tắt khi `=== false`, tức `!== false`).
    // Option<bool>: thiếu field trong dữ liệu cũ → None = bật, không
    // lỗi deserialize (như các cờ anti ở trên). Sâm không có on/off
    // (JS cũng không có — xem fun.rs) nên không có cờ sam_enabled.
    pub caro_enabled: Option<bool>,
    pub noitu_enabled: Option<bool>,
    pub tlmn_enabled: Option<bool>,
    // Bàn Sâm/TLMN đang chơi, lưu bền để khôi phục sau restart
    // (port JS `Threads.data.sam_room` / `tlmn_room`). Option<Value>:
    // dữ liệu cũ thiếu field -> None, không lỗi deserialize.
    pub sam_room: Option<serde_json::Value>,
    pub tlmn_room: Option<serde_json::Value>,
    pub anti_flags: Option<HashMap<String, bool>>,
    // 4 cờ sự kiện tự động (plugins/commands/events.js) + danh sách host
    // guard được phép. Option: thiếu field trong dữ liệu cũ → None,
    // không lỗi deserialize (như các cờ anti ở trên).
    pub event_welcome: Option<bool>,
    pub event_bye: Option<bool>,
    pub event_rank: Option<bool>,
    pub event_guard: Option<bool>,
    pub guard_allowed_hosts: Option<Vec<String>>,
    // Đếm topchat theo ngày (plugins/commands/topchat.js +
    // core/topchat/stats.js): uid -> số tin nhắn trong ngày
    // `topchat_date` (khóa ngày Việt Nam YYYY-MM-DD, UTC+7).
    // Option: dữ liệu cũ thiếu field -> None, không lỗi deserialize
    // (như các cờ anti ở trên). Tên/avatar thành viên KHÔNG lưu ở
    // đây — router tra cứu khi chạy /topchat (xem syscmds.rs).
    pub topchat_counts: Option<HashMap<String, u64>>,
    pub topchat_date: Option<String>,
    // Trạng thái quét lịch sử topchat trong ngày — port
    // `topchatHistoryDate/Complete/Version/Pages/Reason` của JS
    // (`plugins/events/topchatCounter.js::markHistoryCoverage`):
    // pipeline backfill `old_messages` (listen.rs) ghi vào đây khi
    // một trang lịch sử chứng minh đã quét đủ tới 00:00
    // (`complete=true`, `version=2`) hoặc dừng giữa chừng
    // (`complete=false` + `reason`: "empty-page",
    // "missing-timestamps", "page-limit", "cursor-duplicate",
    // "request-error", "response-timeout", "missing-cursor").
    // Router đọc các field này để nhãn `/topchat` hiện
    // "ĐÃ QUÉT LỊCH SỬ TỪ 00:00" thay vì "ĐANG ĐỒNG BỘ LỊCH SỬ"
    // mãi mãi. Option: dữ liệu cũ thiếu field -> None.
    pub topchat_history_date: Option<String>,
    pub topchat_history_complete: Option<bool>,
    pub topchat_history_version: Option<u32>,
    pub topchat_history_pages: Option<u64>,
    pub topchat_history_reason: Option<String>,
    // ID tin đã đếm vào bảng topchat của ngày `topchat_date`
    // (cliMsgId/msgId) — port `topchatSeenMessageIds` của JS
    // (tối đa 10k, chỉ giữ mới nhất): backfill lịch sử bỏ qua tin
    // đã đếm (kể cả tin realtime đã đếm trước khi bot restart),
    // tránh một đợt replay `old_messages` làm phình bảng đếm.
    // Option: dữ liệu cũ thiếu field -> None.
    pub topchat_seen_message_ids: Option<Vec<String>>,
    // Trạng thái AFK của 1 admin trong nhóm (lệnh /afk, crates/commands
    // newcmds). 1 nhóm chỉ có 1 admin AFK tại 1 thời điểm (admin AFK là
    // chính acc bot — user tự gõ lệnh bằng acc đó). Option: dữ liệu cũ
    // thiếu field → None = không ai AFK, không lỗi deserialize.
    pub afk: Option<AfkState>,
    // Đếm lượt dùng khung /stk theo tuần (lệnh /stk top): bucket tuần
    // (Monday 00:00 UTC, xem autocmds::stk_week_bucket) + id khung →
    // số lần ghép thành công trong tuần đó. Sang tuần mới thì reset
    // (ghi lười lúc đếm). Option: dữ liệu cũ thiếu field → None.
    pub stk_top_week: Option<u64>,
    pub stk_top_counts: Option<HashMap<u32, u64>>,
    // Cờ migrate renumber khung 2026-12-03: đếm /stk top tuần hiện tại
    // đã đổi key id cũ → id mới (xem autocmds::stk_migrate_top_counts)
    // hay chưa. None = dữ liệu cũ (chưa migrate — router migrate lười
    // lúc đọc/ghi rồi ghi lại cờ); Some(true) = đã migrate, không đổi
    // nữa (tránh migrate 2 lần làm lệch id vì bảng renumber là song ánh
    // 1–200). Option: dữ liệu cũ thiếu field → None.
    pub stk_top_renumbered: Option<bool>,
    // Cờ migrate dedup khung trùng màu 2026-12-05: đếm /stk top tuần hiện
    // tại đã đổi key id cũ (1–200, sau renumber 2026-12-03) → id mới
    // 1–170 (xem autocmds::stk_migrate_top_counts) hay chưa. None =
    // chưa migrate — router migrate lười lúc đọc/ghi rồi ghi lại cờ;
    // Some(true) = đã migrate. BẮT BUỘC cờ riêng: bảng dedup KHÔNG
    // song ánh và KHÔNG idempotent (migrate 2 lần lệch id, vd 17→15→1)
    // nên không được dùng chung cờ `stk_top_renumbered` hay migrate lại.
    // Option: dữ liệu cũ thiếu field → None.
    pub stk_top_deduped: Option<bool>,
    // Cờ migrate dedup đợt 2 2026-12-05 (xoá thêm 2 khung trùng màu):
    // đếm /stk top tuần hiện tại đã đổi key id đợt 1 (1–170) → id mới
    // 1–168 (xem autocmds::stk_migrate_top_counts_v2) hay chưa. None =
    // chưa migrate — router migrate lười lúc đọc/ghi rồi ghi lại cờ;
    // Some(true) = đã migrate. BẮT BUỘC cờ riêng: bảng V2 KHÔNG song
    // ánh và KHÔNG idempotent (migrate 2 lần lệch id, vd 18→16→8)
    // nên không được dùng chung cờ `stk_top_deduped` hay migrate lại.
    // Option: dữ liệu cũ thiếu field → None.
    pub stk_top_deduped_v2: Option<bool>,
    // Công tắc random màu /stk của nhóm (`/stk random mau on|off`,
    // chỉ admin bot; mặc định TẮT để không đổi hành vi `/stk dis`
    // hiện tại — None = TẮT, KHÁC cờ game `!== false`). Chỉ chế độ
    // recolor bị ảnh hưởng; `/stk random` thường vẫn luôn chạy.
    pub stk_random_mau_enabled: Option<bool>,
}


/// Trạng thái báo vắng mặt (/afk) của 1 admin trong 1 nhóm.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
pub struct AfkState {
    /// UID admin đang AFK.
    pub uid: String,
    /// Tên hiển thị lúc đặt AFK (để thẻ thông báo tag không phải tra lại).
    pub name: String,
    /// Lý do admin gõ sau /afk (rỗng = không ghi lý do).
    pub reason: String,
    /// Thời điểm đặt AFK, mili-giây epoch (để thẻ hiện "AFK từ ...").
    pub since_ms: i64,
}

pub struct ThreadStore { pub store: Store }
impl ThreadStore {
    pub async fn get_data(&self, thread_id: &str) -> Result<ThreadData, StoreError> { crate::threads::get_data(&self.store, thread_id).await }
    pub async fn set_data(&self, thread_id: &str, data: &ThreadData) -> Result<(), StoreError> { crate::threads::set_data(&self.store, thread_id, data).await }
}
pub struct UserStore { pub store: Store }
impl UserStore {
    pub async fn is_admin(&self, uid: &str) -> bool { crate::users::is_admin(&self.store, uid).await }
    pub async fn is_support(&self, uid: &str) -> bool { crate::users::is_support(&self.store, uid).await }
}
pub struct Metrics { pub store: Store, pub buffer: DashMap<String, i64> }
impl Metrics {
    pub fn track(&self, event: &str, props: Option<&HashMap<String, String>>) { crate::metrics::track(&self.buffer, event, props); }
    pub async fn flush(&self) -> Result<(), StoreError> { crate::metrics::flush(&self.store, &self.buffer).await }
}

pub mod json;
pub mod supabase;
pub mod threads;
pub mod users;
pub mod metrics;
pub mod cache;

#[cfg(test)]
mod tests {
    use super::ThreadData;

    #[test]
    fn du_lieu_cu_thieu_field_moi_van_doc_duoc() {
        // JSON cũ chỉ có anti_spam + bot_enabled: các cờ mới phải là None,
        // không được lỗi deserialize.
        let old = r#"{"prefix": "/", "anti_spam": true, "bot_enabled": false}"#;
        let td: ThreadData = serde_json::from_str(old).unwrap();
        assert_eq!(td.prefix.as_deref(), Some("/"));
        assert_eq!(td.anti_spam, Some(true));
        assert_eq!(td.bot_enabled, Some(false));
        assert_eq!(td.anti_card, None);
        assert_eq!(td.anti_doodle, None);
        assert_eq!(td.anti_file, None);
        assert_eq!(td.anti_gif, None);
        assert_eq!(td.anti_danger_link, None);
        assert_eq!(td.anti_join, None);
        assert_eq!(td.anti_link, None);
        assert_eq!(td.anti_location, None);
        assert_eq!(td.anti_nude, None);
        assert_eq!(td.anti_other, None);
        assert_eq!(td.anti_photo, None);
        assert_eq!(td.anti_qr, None);
        assert_eq!(td.anti_reaction, None);
        assert_eq!(td.anti_undo, None);
        assert_eq!(td.anti_sticker, None);
        assert_eq!(td.anti_sticker_spam, None);
        assert_eq!(td.anti_taghide, None);
        assert_eq!(td.anti_video, None);
        assert_eq!(td.anti_voice, None);
        assert_eq!(td.anti_word, None);
    }

    #[test]
    fn co_game_moi_doc_duoc_tu_du_lieu_cu() {
        // JSON cũ không có 3 cờ game: phải là None (= BẬT, khớp JS
        // `caro_enabled !== false`), không lỗi deserialize.
        let old = r#"{"prefix": "/", "anti_spam": true}"#;
        let td: ThreadData = serde_json::from_str(old).unwrap();
        assert_eq!(td.caro_enabled, None);
        assert_eq!(td.noitu_enabled, None);
        assert_eq!(td.tlmn_enabled, None);
        // Bàn Sâm/TLMN lưu bền (đợt 3): dữ liệu cũ thiếu field -> None.
        assert_eq!(td.sam_room, None);
        assert_eq!(td.tlmn_room, None);
        // Đếm top /stk + công tắc random màu: dữ liệu cũ thiếu field
        // -> None (= chưa đếm / random màu TẮT), không lỗi deserialize.
        assert_eq!(td.stk_top_week, None);
        assert_eq!(td.stk_top_counts, None);
        assert_eq!(td.stk_top_renumbered, None);
        assert_eq!(td.stk_top_deduped_v2, None);
        assert_eq!(td.stk_random_mau_enabled, None);
        // Round-trip giữ nguyên giá trị (kể cả false).
        let mut td2 = ThreadData::default();
        td2.caro_enabled = Some(false);
        td2.noitu_enabled = Some(true);
        td2.tlmn_enabled = Some(false);
        td2.sam_room = Some(serde_json::json!({"id": "12345", "status": "waiting"}));
        td2.tlmn_room = Some(serde_json::json!({"id": "67890", "status": "playing"}));
        let json = serde_json::to_string(&td2).unwrap();
        let back: ThreadData = serde_json::from_str(&json).unwrap();
        assert_eq!(back.caro_enabled, Some(false));
        assert_eq!(back.noitu_enabled, Some(true));
        assert_eq!(back.tlmn_enabled, Some(false));
        assert_eq!(back.sam_room.as_ref().unwrap()["id"], "12345");
        assert_eq!(back.tlmn_room.as_ref().unwrap()["status"], "playing");
    }

    #[test]
    fn round_trip_giu_nguyen_co() {
        let mut td = ThreadData::default();
        td.anti_link = Some(true);
        td.anti_undo = Some(false);
        td.bot_enabled = Some(true);
        let json = serde_json::to_string(&td).unwrap();
        let back: ThreadData = serde_json::from_str(&json).unwrap();
        assert_eq!(back.anti_link, Some(true));
        assert_eq!(back.anti_undo, Some(false));
        assert_eq!(back.bot_enabled, Some(true));
        assert_eq!(back.anti_card, None);
    }

    #[test]
    fn co_su_kien_moi_doc_duoc_tu_du_lieu_cu() {
        // JSON cũ không có 4 cờ sự kiện + guard_allowed_hosts: phải là
        // None, không lỗi deserialize.
        let old = r#"{"prefix": "/", "anti_spam": true}"#;
        let td: ThreadData = serde_json::from_str(old).unwrap();
        assert_eq!(td.event_welcome, None);
        assert_eq!(td.event_bye, None);
        assert_eq!(td.event_rank, None);
        assert_eq!(td.event_guard, None);
        assert_eq!(td.guard_allowed_hosts, None);
        // Round-trip giữ nguyên giá trị.
        let mut td2 = ThreadData::default();
        td2.event_welcome = Some(true);
        td2.event_guard = Some(false);
        td2.guard_allowed_hosts = Some(vec!["example.com".to_string()]);
        let json = serde_json::to_string(&td2).unwrap();
        let back: ThreadData = serde_json::from_str(&json).unwrap();
        assert_eq!(back.event_welcome, Some(true));
        assert_eq!(back.event_guard, Some(false));
        assert_eq!(
            back.guard_allowed_hosts,
            Some(vec!["example.com".to_string()])
        );
    }

    #[test]
    fn dem_topchat_moi_doc_duoc_tu_du_lieu_cu() {
        // JSON cũ không có topchat_counts/topchat_date: phải là None,
        // không lỗi deserialize.
        let old = r#"{"prefix": "/", "anti_spam": true}"#;
        let td: ThreadData = serde_json::from_str(old).unwrap();
        assert_eq!(td.topchat_counts, None);
        assert_eq!(td.topchat_date, None);
        // Round-trip giữ nguyên bảng đếm + ngày.
        let mut td2 = ThreadData::default();
        td2.topchat_date = Some("2026-11-25".to_string());
        let mut counts = std::collections::HashMap::new();
        counts.insert("123".to_string(), 7u64);
        counts.insert("456".to_string(), 2u64);
        td2.topchat_counts = Some(counts);
        let json = serde_json::to_string(&td2).unwrap();
        let back: ThreadData = serde_json::from_str(&json).unwrap();
        assert_eq!(back.topchat_date.as_deref(), Some("2026-11-25"));
        let back_counts = back.topchat_counts.unwrap();
        assert_eq!(back_counts.get("123"), Some(&7));
        assert_eq!(back_counts.get("456"), Some(&2));
    }

    #[test]
    fn lich_su_topchat_va_seen_ids_moi_doc_duoc_tu_du_lieu_cu() {
        // JSON cũ không có các field lịch sử/seen-ids: phải là None,
        // không lỗi deserialize.
        let old = r#"{"prefix": "/", "anti_spam": true}"#;
        let td: ThreadData = serde_json::from_str(old).unwrap();
        assert_eq!(td.topchat_history_date, None);
        assert_eq!(td.topchat_history_complete, None);
        assert_eq!(td.topchat_history_version, None);
        assert_eq!(td.topchat_history_pages, None);
        assert_eq!(td.topchat_history_reason, None);
        assert_eq!(td.topchat_seen_message_ids, None);
        // Round-trip giữ nguyên trạng thái quét + seen-ids.
        let mut td2 = ThreadData::default();
        td2.topchat_history_date = Some("2026-11-27".to_string());
        td2.topchat_history_complete = Some(true);
        td2.topchat_history_version = Some(2);
        td2.topchat_history_pages = Some(3);
        td2.topchat_history_reason = Some("day-boundary-reached".to_string());
        td2.topchat_seen_message_ids =
            Some(vec!["c1".to_string(), "m2".to_string()]);
        let json = serde_json::to_string(&td2).unwrap();
        let back: ThreadData = serde_json::from_str(&json).unwrap();
        assert_eq!(back.topchat_history_date.as_deref(), Some("2026-11-27"));
        assert_eq!(back.topchat_history_complete, Some(true));
        assert_eq!(back.topchat_history_version, Some(2));
        assert_eq!(back.topchat_history_pages, Some(3));
        assert_eq!(
            back.topchat_history_reason.as_deref(),
            Some("day-boundary-reached")
        );
        assert_eq!(
            back.topchat_seen_message_ids.as_deref(),
            Some(vec!["c1".to_string(), "m2".to_string()].as_slice())
        );
    }
}
