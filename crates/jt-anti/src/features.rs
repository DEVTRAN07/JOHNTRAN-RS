//! Bảng 22 tính năng Anti — port y hệt `FEATURES` trong
//! `src/application/moderation/antiToggle.js`.
//!
//! Mỗi lệnh toggle JS chỉ là một entry trong bảng này + gọi `runAntiToggle`.
//! Lưu ý: `antisex` và `antinude` chung một key `anti_nude` — bật/tắt lệnh
//! nào cũng đổi cùng một cờ, y hệt bản JS.

/// Một tính năng Anti có thể bật/tắt theo nhóm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AntiFeature {
    /// Tên lệnh, vd "antilink".
    pub name: &'static str,
    /// Key cờ lưu trong ThreadData, vd "anti_link".
    pub key: &'static str,
    /// Nhãn ngắn dùng trong text trạng thái, vd "chặn liên kết mạng".
    pub label: &'static str,
    /// Nhãn dùng trên thẻ thông báo, vd "Anti-Link".
    pub card_label: &'static str,
    /// Mô tả chi tiết hiển thị trên thẻ thông báo.
    pub detail: &'static str,
    /// Cách dùng, vd "antilink [on/off]".
    pub usage: &'static str,
    /// Role yêu cầu theo config lệnh JS (tất cả toggle đều role 0).
    pub role: u8,
    /// Cooldown theo config lệnh JS (giây).
    pub cooldown_secs: u64,
}

/// Đủ 22 lệnh toggle trong `plugins/commands/anti*.js`.
pub static FEATURES: [AntiFeature; 22] = [
    AntiFeature {
        name: "anticard",
        key: "anti_card",
        label: "chặn gửi danh thiếp",
        card_label: "Anti-Card",
        detail: "Chặn nội dung danh thiếp / chia sẻ hồ sơ.",
        usage: "anticard [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antidoodle",
        key: "anti_doodle",
        label: "chặn gửi nét vẽ doodle",
        card_label: "Anti-Doodle",
        detail: "Chặn payload doodle / bản vẽ được Zalo nhận diện.",
        usage: "antidoodle [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antifile",
        key: "anti_file",
        label: "chặn gửi tập tin",
        card_label: "Anti-File",
        detail: "Chặn tệp đính kèm dạng share.file.",
        usage: "antifile [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antigif",
        key: "anti_gif",
        label: "chặn gửi ảnh động GIF",
        card_label: "Anti-GIF",
        detail: "Chặn GIF có msgType hoặc MIME được nhận diện là GIF.",
        usage: "antigif [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antiinvite",
        key: "anti_danger_link",
        label: "chặn link mời nhóm khác",
        card_label: "Anti-Invite",
        detail: "Chặn link mời nhóm Zalo khác và URL không an toàn.",
        usage: "antiinvite [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antijoin",
        key: "anti_join",
        label: "chặn spam vào lại nhóm",
        card_label: "Anti-Join",
        detail: "Lần vào đầu tiên để lập mốc; 3 lần tái tham gia trong 10 phút bị cảnh cáo, lần tiếp theo sẽ kick.",
        usage: "antijoin [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antilink",
        key: "anti_link",
        label: "chặn liên kết mạng",
        card_label: "Anti-Link",
        detail: "Chặn mọi URL được gửi trong nhóm.",
        usage: "antilink [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antilocation",
        key: "anti_location",
        label: "chặn chia sẻ vị trí",
        card_label: "Anti-Location",
        detail: "Chặn tin nhắn vị trí/bản đồ khi payload Zalo có kiểu location hoặc tọa độ.",
        usage: "antilocation [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antinude",
        key: "anti_nude",
        label: "AI chặn nội dung nhạy cảm 18+",
        card_label: "Anti-Nude",
        detail: "AI kiểm tra ảnh; cảnh cáo 3 lần, tái phạm lần 4 sẽ kick.",
        usage: "antinude [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antiother",
        key: "anti_other",
        label: "chặn payload lỗi / không xác định",
        card_label: "Anti-Other",
        detail: "Chặn riêng payload Zalo được đánh dấu unknown, unsupported hoặc error; không chặn tin nhắn bình thường.",
        usage: "antiother [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antiphoto",
        key: "anti_photo",
        label: "chặn gửi hình ảnh",
        card_label: "Anti-Photo",
        detail: "Chặn ảnh chat.photo / chat.image.",
        usage: "antiphoto [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antiqr",
        key: "anti_qr",
        label: "chặn mã QR được nhận diện",
        card_label: "Anti-QR",
        detail: "Quét payload QR và giải mã QR trực tiếp từ ảnh thường; ảnh không chứa QR sẽ không bị chặn.",
        usage: "antiqr [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antireaction",
        key: "anti_reaction",
        label: "chống spam cảm xúc",
        card_label: "Anti-Reaction",
        detail: "Phát hiện hơn 5 reaction trong 10 giây; 3 lần cảnh cáo, tái phạm lần 4 sẽ kick. Zalo không hỗ trợ gỡ reaction của thành viên khác.",
        usage: "antireaction [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antirecall",
        key: "anti_undo",
        label: "chống thu hồi tin nhắn",
        card_label: "Anti-Recall",
        detail: "Lưu và khôi phục nội dung khi thành viên thu hồi tin nhắn.",
        usage: "antirecall [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antisex",
        key: "anti_nude",
        label: "AI chặn nội dung nhạy cảm 18+",
        card_label: "Anti-Sex",
        detail: "AI kiểm tra ảnh; cảnh cáo 3 lần, tái phạm lần 4 sẽ kick.",
        usage: "antisex [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antispam",
        key: "anti_spam",
        label: "chặn spam tin nhắn",
        card_label: "Anti-Spam",
        detail: "Phát hiện hơn 5 tin nhắn văn bản trong 5 giây; không tính ảnh, video, sticker hoặc voice.",
        usage: "antispam [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antistk",
        key: "anti_sticker",
        label: "chặn mọi sticker",
        card_label: "Anti-Sticker",
        detail: "Không cho gửi sticker trong nhóm.",
        usage: "antistk [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antistklag",
        key: "anti_sticker_spam",
        label: "chặn spam sticker gây lag",
        card_label: "Anti-Sticker-Lag",
        detail: "Phát hiện hơn 5 sticker trong 4 giây và xóa loạt sticker.",
        usage: "antistklag [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antitaghide",
        key: "anti_taghide",
        label: "chặn nhắc tên ẩn",
        card_label: "Anti-Tag-Hide",
        detail: "Chặn mention được payload đánh dấu hidden hoặc có vị trí/độ dài không hợp lệ.",
        usage: "antitaghide [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antivideo",
        key: "anti_video",
        label: "chặn gửi video",
        card_label: "Anti-Video",
        detail: "Chặn tin nhắn chat.video.msg.",
        usage: "antivideo [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antivoice",
        key: "anti_voice",
        label: "chặn tin nhắn thoại",
        card_label: "Anti-Voice",
        detail: "Chặn tin nhắn chat.voice.",
        usage: "antivoice [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
    AntiFeature {
        name: "antiword",
        key: "anti_word",
        label: "chặn từ ngữ thô tục / từ cấm",
        card_label: "Anti-Word",
        detail: "So khớp danh sách từ cấm tiếng Việt và assets/spam/badwords.txt.",
        usage: "antiword [on/off]",
        role: 0,
        cooldown_secs: 1,
    },
];

/// Tìm tính năng theo tên lệnh (vd "antilink"). Trả `None` nếu không phải
/// lệnh toggle anti.
pub fn feature(name: &str) -> Option<&'static AntiFeature> {
    FEATURES.iter().find(|f| f.name == name)
}

/// 21 key cờ phân biệt (22 lệnh nhưng `antisex`/`antinude` chung `anti_nude`).
/// `ThreadData` cần có đủ các field này (hiện mới chỉ có `anti_spam`).
pub const ALL_KEYS: [&str; 21] = [
    "anti_card",
    "anti_doodle",
    "anti_file",
    "anti_gif",
    "anti_danger_link",
    "anti_join",
    "anti_link",
    "anti_location",
    "anti_nude",
    "anti_other",
    "anti_photo",
    "anti_qr",
    "anti_reaction",
    "anti_undo",
    "anti_spam",
    "anti_sticker",
    "anti_sticker_spam",
    "anti_taghide",
    "anti_video",
    "anti_voice",
    "anti_word",
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn du_22_lenh_toggle() {
        assert_eq!(FEATURES.len(), 22);
        for f in FEATURES {
            assert_eq!(f.role, 0);
            assert_eq!(f.cooldown_secs, 1);
            assert!(f.usage.starts_with(f.name));
        }
    }

    #[test]
    fn antisex_va_antinude_chung_key() {
        let sex = feature("antisex").unwrap();
        let nude = feature("antinude").unwrap();
        assert_eq!(sex.key, "anti_nude");
        assert_eq!(nude.key, "anti_nude");
        assert_ne!(sex.card_label, nude.card_label);
    }

    #[test]
    fn all_keys_khop_features() {
        let keys: HashSet<&str> = FEATURES.iter().map(|f| f.key).collect();
        assert_eq!(keys.len(), 21);
        for k in ALL_KEYS {
            assert!(keys.contains(k), "thiếu key {k}");
        }
    }

    #[test]
    fn tim_theo_ten() {
        assert_eq!(feature("antilink").unwrap().key, "anti_link");
        assert_eq!(feature("antirecall").unwrap().key, "anti_undo");
        assert_eq!(feature("antiinvite").unwrap().key, "anti_danger_link");
        assert!(feature("anti").is_none());
        assert!(feature("menu").is_none());
    }
}
