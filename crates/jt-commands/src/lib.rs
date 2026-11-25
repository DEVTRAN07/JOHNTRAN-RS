//! jt-commands — registry 64 lệnh theo nhóm chức năng (sơ đồ §4).
//! KHUNG registry cho phase sau: mỗi module dưới đây sẽ chứa các lệnh
//! của nhóm đó dưới dạng hàm/module Rust gọi in-process (không spawn
//! binary mỗi lệnh — xem docs/ARCHITECTURE.md mục Hiệu năng).
//! Hiện tại chỉ có khung module để biên dịch được; logic lệnh là phase sau.
//! Các binary lệnh cũ (menu, card, autosend, upt) tạm thời giữ ở
//! src/bin/*.rs để router vẫn spawn được như cũ.

pub mod admin;
pub mod anti;
pub mod fun;
pub mod media;
pub mod music;
pub mod syscmds;
pub mod system;

// ── Quy ước gọi lệnh in-process (coordinator chốt — mọi module lệnh tuân theo) ──
// - Mỗi lệnh là `pub async fn <tên>(ctx: &CmdCtx<'_>) -> CmdReply`.
// - Router (jt-router) dựng CmdCtx từ dữ liệu nó có, gọi hàm lệnh, rồi chuyển
//   CmdReply sang Reply của nó để gửi đi. Không spawn binary cho mỗi lệnh.
// - `bot` là None khi router chưa được gắn ZaloBot đã login; lệnh nào cần gọi
//   API Zalo thì trả text lỗi rõ ràng khi bot là None (không panic, không unwrap).

/// Dữ liệu chung mọi lệnh in-process nhận được từ router.
pub struct CmdCtx<'a> {
    pub thread_id: &'a str,
    pub is_group: bool,
    pub uid_from: &'a str,
    pub args: Vec<String>,
    pub config: &'a jt_config::Config,
    pub thread_store: &'a jt_store::ThreadStore,
    pub bot: Option<&'a jt_zalo::ZaloBot>,
    pub started_at: std::time::Instant,
}

/// Kết quả trả về của một lệnh in-process; router chuyển thẳng sang Reply.
pub enum CmdReply {
    Text(String),
    Attachment {
        text: String,
        file: std::path::PathBuf,
    },
    None,
}
