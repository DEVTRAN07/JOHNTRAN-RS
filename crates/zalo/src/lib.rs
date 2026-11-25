// zalo — wrapper mỏng quanh crate upstream `zalo-rs` (git DEVTRAN07/Zalo-rs).
// Không bịa API: chỉ re-export và bọc API thật đã kiểm chứng từ source upstream.
//   client.rs — ZaloBot: listen / send_message / send_attachment / get_* / keep_alive,
//               parse_message_event, add_user_to_group / get_all_groups.
//   login.rs  — ZaloBot::login_cookie / login_qr (cookie → QR, lưu account+cookie).

pub mod client;
pub mod login;

pub use client::{
    build_sticker_url, expand_group_messages, is_zalo_media_url, parse_message_event,
    parse_recall_event, pick_sticker_cdn_url, AddUserToGroupResponse, DeleteMessageResponse,
    GetAllGroupsResponse, GetStickerCategoryDetailResponse, RecallInfo,
    RemoveUserFromGroupResponse, ScanUrlResponse, SendCardResponse, SendLinkResponse,
    SendMention, SendStickerResponse, SendVideoResponse, SendVoiceResponse, StickerEntry,
    UndoResponse, ZaloBot, ZaloEvent,
};
pub use login::LoginResult;
