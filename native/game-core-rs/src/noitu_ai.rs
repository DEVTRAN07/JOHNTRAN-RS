use serde_json::{json, Map, Value};
use std::collections::HashSet;

const OPENING_PHRASES: &[&str] = &[
    "học sinh", "bông hoa", "bầu trời", "trường học", "bóng đá",
    "nước biển", "cây xanh", "cá voi", "mưa rào", "bàn học",
];

const REPLY_BANK: &[(&str, &[&str])] = &[
    ("sinh", &["sinh viên", "sinh nhật", "sinh học"]),
    ("hoa", &["hoa hồng", "hoa quả", "hoa lá"]),
    ("troi", &["trời xanh", "trời mưa", "trời nắng"]),
    ("hoc", &["học tập", "học hành", "học phí"]),
    ("da", &["đá bóng", "đá cầu", "đá quý"]),
    ("bien", &["biển cả", "biển xanh", "biển đảo"]),
    ("xanh", &["xanh mát", "xanh tươi", "xanh biếc"]),
    ("voi", &["voi rừng", "voi con", "voi châu á"]),
    ("rao", &["rào chắn", "rào cản", "rào giậu"]),
    ("vien", &["viên chức", "viên mãn", "viên ngọc"]),
    ("chuc", &["chức năng", "chức vụ", "chức trách"]),
    ("nang", &["năng lượng", "năng suất", "năng động"]),
    ("luong", &["lượng tử", "lượng giác"]),
    ("tu", &["tử tế", "tử vi", "tử số"]),
    ("te", &["tế nhị", "tế bào"]),
    ("nhi", &["nhịp điệu", "nhị phân"]),
    ("dieu", &["điệu nhạc", "điệu bộ", "điệu nhảy"]),
    ("nhac", &["nhạc cụ", "nhạc sĩ"]),
    ("cu", &["cụ thể", "cụ già"]),
    ("the", &["thể thao", "thể chất"]),
    ("thao", &["thao trường", "thao tác"]),
    ("truong", &["trường đời", "trường học"]),
    ("tap", &["tập trung", "tập luyện"]),
    ("trung", &["trung tâm", "trung thực"]),
    ("tam", &["tâm lý", "tâm hồn"]),
    ("ly", &["lý tưởng", "lý do"]),
    ("tuong", &["tưởng tượng", "tượng trưng"]),
    ("thuc", &["thực tế", "thực hành"]),
    ("hanh", &["hành động", "hành trình"]),
    ("dong", &["đồng hồ", "đồng ý"]),
];

const CURATED_MEANINGS: &[(&str, &str)] = &[
    ("từ chức", "Rời bỏ chức vụ hoặc vị trí công tác mà mình đang đảm nhiệm."),
    ("học sinh", "Người học tập tại trường phổ thông."),
    ("bông hoa", "Bộ phận của cây, thường có màu sắc và hương thơm, dùng để sinh sản."),
    ("bầu trời", "Khoảng không gian rộng lớn nhìn thấy phía trên mặt đất."),
    ("trường học", "Nơi tổ chức việc dạy và học."),
    ("bóng đá", "Môn thể thao mà hai đội dùng chân đưa bóng vào khung thành đối phương."),
    ("nước biển", "Nước mặn tạo thành biển và đại dương."),
    ("cây xanh", "Cây cối có lá chứa diệp lục và thường có màu xanh."),
    ("cá voi", "Động vật có vú sống ở biển, có thân hình lớn."),
    ("mưa rào", "Cơn mưa thường đến nhanh, hạt mưa lớn và kéo dài không lâu."),
    ("bàn học", "Chiếc bàn dùng để ngồi học hoặc làm việc."),
    ("sinh viên", "Người đang theo học tại trường cao đẳng hoặc đại học."),
    ("sinh nhật", "Ngày kỷ niệm ngày một người được sinh ra."),
    ("sinh học", "Ngành khoa học nghiên cứu về sự sống và sinh vật."),
    ("sinh giới", "Toàn bộ thế giới sinh vật, bao gồm các sinh vật sống trên Trái Đất."),
    ("hoa hồng", "Loài hoa có cánh mềm, thường có gai ở thân và nhiều màu sắc."),
    ("hoa quả", "Cách gọi chung các loại quả dùng làm thực phẩm."),
    ("hoa lá", "Cây cỏ, hoa và lá nói chung."),
    ("trời xanh", "Bầu trời có màu xanh khi thời tiết quang đãng."),
    ("trời mưa", "Hiện tượng nước từ khí quyển rơi xuống mặt đất."),
    ("trời nắng", "Thời tiết có ánh sáng và nhiệt từ Mặt Trời chiếu xuống."),
    ("học tập", "Quá trình tiếp thu kiến thức và rèn luyện kỹ năng."),
    ("học hành", "Việc học tập, trau dồi kiến thức."),
    ("học phí", "Khoản tiền phải nộp cho cơ sở giáo dục để được học."),
    ("đá bóng", "Hoạt động chơi bóng đá."),
    ("đá cầu", "Môn thể thao dùng chân tâng và chuyền quả cầu."),
    ("đá quý", "Khoáng vật hiếm có vẻ đẹp, thường dùng làm trang sức."),
    ("biển cả", "Vùng biển rộng lớn."),
    ("biển xanh", "Biển có màu xanh do ánh sáng và đặc điểm của nước biển."),
    ("biển đảo", "Các vùng biển và đảo thuộc một khu vực."),
    ("xanh mát", "Có màu xanh và tạo cảm giác dịu, dễ chịu."),
    ("xanh tươi", "Có màu xanh non, tràn đầy sức sống."),
    ("xanh biếc", "Có màu xanh đậm và trong."),
    ("voi rừng", "Voi sống trong môi trường tự nhiên."),
    ("voi con", "Voi còn nhỏ."),
    ("voi châu á", "Loài voi sinh sống chủ yếu ở Nam Á và Đông Nam Á."),
    ("rào chắn", "Vật hoặc kết cấu dùng để ngăn cách, bảo vệ."),
    ("rào cản", "Điều gây trở ngại cho một hoạt động hoặc quá trình."),
    ("rào giậu", "Hàng rào làm bằng cây, tre hoặc vật liệu khác để bao quanh."),
    ("viên chức", "Công dân được tuyển dụng vào vị trí việc làm tại đơn vị sự nghiệp công lập."),
    ("viên mãn", "Đầy đủ, trọn vẹn và đạt trạng thái như mong muốn."),
    ("viên ngọc", "Viên đá quý có giá trị, thường được chế tác làm trang sức."),
    ("chức năng", "Vai trò hoặc công dụng của một người, vật hay bộ phận."),
    ("chức vụ", "Vị trí hoặc vai trò được giao trong một tổ chức."),
    ("chức trách", "Nhiệm vụ và trách nhiệm gắn với một vị trí."),
    ("năng lượng", "Đại lượng vật lý đặc trưng cho khả năng sinh công."),
    ("năng suất", "Lượng sản phẩm hoặc kết quả tạo ra trong một đơn vị thời gian."),
    ("năng động", "Chủ động, linh hoạt và tích cực trong hoạt động."),
    ("lượng tử", "Một đơn vị rời rạc của đại lượng vật lý trong lý thuyết lượng tử."),
    ("lượng giác", "Nhánh toán học nghiên cứu quan hệ giữa góc và cạnh của tam giác."),
    ("tử tế", "Có cách cư xử tốt, biết quan tâm và tôn trọng người khác."),
    ("tử vi", "Hình thức luận đoán vận mệnh dựa trên ngày giờ sinh theo quan niệm dân gian."),
    ("tử số", "Số nằm ở phía trên của vạch phân số."),
    ("tế nhị", "Khéo léo, ý tứ trong cách cư xử."),
    ("tế bào", "Đơn vị cấu trúc và chức năng cơ bản của cơ thể sống."),
    ("nhịp điệu", "Sự lặp lại có quy luật của âm thanh hoặc chuyển động."),
    ("nhị phân", "Hệ đếm cơ số hai, chỉ sử dụng hai chữ số 0 và 1."),
    ("điệu nhạc", "Giai điệu hoặc nét nhạc có đặc điểm riêng."),
    ("điệu bộ", "Cử chỉ và dáng vẻ thể hiện qua hành động."),
    ("điệu nhảy", "Chuỗi động tác cơ thể theo nhạc."),
    ("nhạc cụ", "Dụng cụ dùng để tạo ra âm thanh trong âm nhạc."),
    ("nhạc sĩ", "Người sáng tác hoặc hoạt động chuyên môn về âm nhạc."),
    ("cụ thể", "Rõ ràng, xác định, không chung chung."),
    ("cụ già", "Người đã cao tuổi."),
    ("thể thao", "Hoạt động vận động có quy tắc nhằm rèn luyện sức khỏe hoặc thi đấu."),
    ("thể chất", "Những đặc điểm và năng lực về cơ thể của con người."),
    ("thao trường", "Nơi tổ chức luyện tập quân sự."),
    ("thao tác", "Động tác hoặc cách thực hiện một công việc."),
    ("trường đời", "Môi trường xã hội nơi con người trải nghiệm và học hỏi."),
    ("tập trung", "Dồn sự chú ý hoặc nguồn lực vào một việc."),
    ("tập luyện", "Thực hành lặp lại để nâng cao kỹ năng hoặc thể lực."),
    ("trung tâm", "Phần hoặc điểm ở giữa; nơi tập trung hoạt động."),
    ("trung thực", "Ngay thẳng, tôn trọng sự thật."),
    ("tâm lý", "Những hiện tượng và quá trình diễn ra trong đời sống tinh thần."),
    ("tâm hồn", "Đời sống tình cảm và tinh thần của con người."),
    ("lý tưởng", "Mục tiêu cao đẹp mà con người hướng tới."),
    ("lý do", "Điều giải thích nguyên nhân của một sự việc."),
    ("tưởng tượng", "Tạo ra hình ảnh hoặc ý tưởng trong trí óc."),
    ("tượng trưng", "Dùng hình ảnh hoặc sự vật để đại diện cho ý nghĩa khác."),
    ("thực tế", "Những gì tồn tại hoặc diễn ra trong đời sống thực."),
    ("thực hành", "Áp dụng kiến thức vào hoạt động hoặc công việc cụ thể."),
    ("hành động", "Việc làm có chủ ý của con người."),
    ("hành trình", "Quá trình di chuyển hoặc trải qua một chặng đường."),
];

fn curated_definition(normalized: &str) -> Option<&'static str> {
    CURATED_MEANINGS.iter()
        .find(|(phrase, _)| super::normalize_phrase_inner(phrase) == normalized)
        .map(|(_, definition)| *definition)
}

fn phrase_value(phrase: &super::ParsedNoituPhrase) -> Value {
    json!({
        "display": phrase.display,
        "normalized": phrase.normalized,
        "first": phrase.first,
        "last": phrase.last,
        "syllables": phrase.syllables
    })
}

fn random_index(length: usize, payload: &Value) -> Result<usize, String> {
    if length == 0 {
        return Err("không thể chọn phần tử từ danh sách rỗng".to_string());
    }
    if let Some(sample) = payload.get("randomValue").and_then(|value| {
        value.as_f64().or_else(|| value.as_i64().map(|number| number as f64))
    }).filter(|sample| sample.is_finite()) {
        let normalized = sample.clamp(0.0, 1.0 - f64::EPSILON);
        return Ok(((normalized * length as f64).floor() as usize).min(length - 1));
    }

    let count = u32::try_from(length).map_err(|_| "danh sách lựa chọn quá lớn".to_string())?;
    let accepted_limit = u32::MAX - (u32::MAX % count);
    loop {
        let mut bytes = [0_u8; 4];
        getrandom::getrandom(&mut bytes)
            .map_err(|error| format!("không thể chọn nước đi AI Nối Từ ngẫu nhiên: {error}"))?;
        let sample = u32::from_ne_bytes(bytes);
        if sample < accepted_limit {
            return Ok((sample % count) as usize);
        }
    }
}

fn used_phrases(payload: &Value) -> HashSet<String> {
    payload.get("used")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(super::normalize_phrase_inner)
        .collect()
}

fn choose_reply(payload: &Value) -> Result<Value, String> {
    let required = payload.get("required")
        .and_then(Value::as_str)
        .or_else(|| payload.get("currentPhrase").and_then(|value| value.get("last")).and_then(Value::as_str))
        .unwrap_or("");
    if required.is_empty() {
        return Ok(Value::Null);
    }
    let used = used_phrases(payload);
    let mut candidates = Vec::new();
    if let Some((_, replies)) = REPLY_BANK.iter().find(|(key, _)| *key == required) {
        for value in *replies {
            if let Some(phrase) = super::parse_phrase_inner(value) {
                if phrase.first == required
                    && !used.contains(&phrase.normalized)
                    && curated_definition(&phrase.normalized).is_some()
                {
                    candidates.push(phrase);
                }
            }
        }
    }
    if candidates.is_empty() {
        return Ok(Value::Null);
    }
    let index = random_index(candidates.len(), payload)?;
    Ok(phrase_value(&candidates[index]))
}

fn filter_dynamic_suggestions(payload: &Value) -> Result<Value, String> {
    let required = payload.get("required").and_then(Value::as_str).unwrap_or("");
    if required.is_empty() {
        return Ok(Value::Null);
    }
    let used = used_phrases(payload);
    let mut seen = HashSet::new();
    let mut candidates = Vec::new();
    if let Some(suggestions) = payload.get("suggestions").and_then(Value::as_array) {
        for suggestion in suggestions.iter().filter_map(Value::as_str) {
            let Some(phrase) = super::parse_phrase_inner(suggestion) else { continue; };
            if phrase.first != required || used.contains(&phrase.normalized) || !seen.insert(phrase.normalized.clone()) {
                continue;
            }
            candidates.push(phrase);
        }
    }
    if candidates.is_empty() {
        return Ok(Value::Null);
    }
    let index = random_index(candidates.len(), payload)?;
    Ok(phrase_value(&candidates[index]))
}

pub(crate) fn execute(operation: &str, payload: Value) -> Result<Value, String> {
    match operation {
        "opening_phrases" => Ok(json!({ "phrases": OPENING_PHRASES })),
        "reply_bank" => {
            let mut bank = Map::new();
            for (key, values) in REPLY_BANK {
                bank.insert((*key).to_string(), json!(values));
            }
            Ok(json!({ "bank": bank }))
        }
        "curated_dictionary" => {
            let mut meanings = Map::new();
            for (phrase, definition) in CURATED_MEANINGS {
                meanings.insert(super::normalize_phrase_inner(phrase), json!(definition));
            }
            Ok(json!({ "meanings": meanings }))
        }
        "choose_opening" => {
            let index = random_index(OPENING_PHRASES.len(), &payload)?;
            Ok(json!({ "phrase": OPENING_PHRASES[index] }))
        }
        "curated_meaning" => {
            let value = payload.get("phrase").and_then(Value::as_str).unwrap_or("");
            let Some(phrase) = super::parse_phrase_inner(value) else {
                return Ok(Value::Null);
            };
            let Some(definition) = curated_definition(&phrase.normalized) else {
                return Ok(Value::Null);
            };
            Ok(json!({
                "answer": phrase.display,
                "definition": definition,
                "dictionarySource": "Kho ngữ nghĩa JOHNTRAN",
                "source": "curated"
            }))
        }
        "choose_reply_with_meaning" => {
            let reply = choose_reply(&payload)?;
            if reply.is_null() {
                return Ok(Value::Null);
            }
            let normalized = reply.get("normalized").and_then(Value::as_str).unwrap_or("");
            let Some(definition) = curated_definition(normalized) else {
                return Ok(Value::Null);
            };
            let answer = reply.get("display").cloned().unwrap_or(Value::Null);
            Ok(json!({
                "reply": reply,
                "meaning": {
                    "answer": answer,
                    "definition": definition,
                    "dictionarySource": "Kho ngữ nghĩa JOHNTRAN",
                    "source": "curated"
                }
            }))
        }
        "choose_reply" => choose_reply(&payload),
        "filter_dynamic_suggestions" => filter_dynamic_suggestions(&payload),
        _ => Err(format!("unknown Rust Nối Từ AI operation: {operation}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_the_existing_opening_order_and_injected_random_selection() {
        assert_eq!(execute("choose_opening", json!({"randomValue":0.0})).unwrap()["phrase"], "học sinh");
        assert_eq!(execute("choose_opening", json!({"randomValue":1.0})).unwrap()["phrase"], "bàn học");
        assert_eq!(execute("opening_phrases", json!({})).unwrap()["phrases"].as_array().unwrap().len(), 10);
    }

    #[test]
    fn curated_meanings_are_accent_insensitive_and_keep_existing_source_metadata() {
        let result = execute("curated_meaning", json!({"phrase":"HỌC SINH!"})).unwrap();
        assert_eq!(result["answer"], "học sinh");
        assert_eq!(result["definition"], "Người học tập tại trường phổ thông.");
        assert_eq!(result["dictionarySource"], "Kho ngữ nghĩa JOHNTRAN");
        assert_eq!(result["source"], "curated");
        assert!(execute("curated_meaning", json!({"phrase":"sinh blabla"})).unwrap().is_null());
    }

    #[test]
    fn offline_reply_selection_uses_normalized_keys_and_excludes_used_phrases() {
        let selected = execute("choose_reply", json!({
            "required":"troi",
            "used":["bau troi"],
            "randomValue":0.0
        })).unwrap();
        assert_eq!(selected["display"], "trời xanh");
        assert_eq!(selected["first"], "troi");

        let none = execute("choose_reply", json!({
            "required":"sinh",
            "used":["sinh vien","sinh nhat","sinh hoc"],
            "randomValue":0.0
        })).unwrap();
        assert!(none.is_null());
    }

    #[test]
    fn chooses_offline_reply_and_curated_meaning_together() {
        let selected = execute("choose_reply_with_meaning", json!({
            "required": "troi",
            "used": ["bau troi"],
            "randomValue": 0.0
        })).unwrap();

        assert_eq!(selected["reply"]["display"], "trời xanh");
        assert_eq!(selected["reply"]["normalized"], "troi xanh");
        assert_eq!(selected["reply"]["first"], "troi");
        assert_eq!(selected["meaning"]["answer"], "trời xanh");
        assert_eq!(selected["meaning"]["definition"], curated_definition("troi xanh").unwrap());
        assert_eq!(selected["meaning"]["dictionarySource"], "Kho ngữ nghĩa JOHNTRAN");
        assert_eq!(selected["meaning"]["source"], "curated");

        let none = execute("choose_reply_with_meaning", json!({
            "required": "sinh",
            "used": ["sinh vien", "sinh nhat", "sinh hoc"],
            "randomValue": 0.0
        })).unwrap();
        assert!(none.is_null());
    }

    #[test]
    fn dynamic_suggestions_are_parsed_deduplicated_and_filtered_in_rust() {
        let selected = execute("filter_dynamic_suggestions", json!({
            "required":"ngoc",
            "used":["ngoc trai"],
            "suggestions":["mặt trời","ngọc trai","ngọc quý","NGỌC QUÝ!"],
            "randomValue":0.0
        })).unwrap();
        assert_eq!(selected["display"], "ngọc quý");
        assert_eq!(selected["first"], "ngoc");

        let none = execute("filter_dynamic_suggestions", json!({
            "required":"ngoc",
            "used":["ngoc trai","ngoc quy"],
            "suggestions":["ngọc trai","ngọc quý"]
        })).unwrap();
        assert!(none.is_null());
    }

    #[test]
    fn rejects_unknown_operations() {
        assert!(execute("not-an-operation", json!({})).is_err());
    }
}
