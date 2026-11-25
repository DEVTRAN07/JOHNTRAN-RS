// Nối Từ domain engine: phrase rules and multiplayer turn state machine.
// The Node-facing compatibility layer stays in lib.rs; game rules live here.
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;
use crate::ParsedNoituPhrase;

fn is_js_whitespace(character: char) -> bool {
    matches!(
        character,
        '\u{0009}'..='\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

pub(crate) fn normalize_syllable_inner(value: &str) -> String {
    value
        .to_lowercase()
        .nfd()
        .filter(|character| !('\u{0300}'..='\u{036F}').contains(character))
        .map(|character| if character == 'đ' { 'd' } else { character })
        .collect()
}

fn clean_phrase_display(value: &str, normalize_before_lowercase: bool) -> String {
    let source = if normalize_before_lowercase {
        value.nfc().collect::<String>().to_lowercase()
    } else {
        value.to_lowercase().nfc().collect::<String>()
    };
    let mut cleaned = String::with_capacity(source.len());
    for character in source.chars() {
        if character.is_alphabetic() || is_js_whitespace(character) {
            cleaned.push(character);
        } else {
            cleaned.push(' ');
        }
    }
    cleaned
        .split(is_js_whitespace)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn normalize_phrase_inner(value: &str) -> String {
    let display = clean_phrase_display(value, false);
    display
        .split(' ')
        .filter(|word| !word.is_empty())
        .map(normalize_syllable_inner)
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn parse_phrase_inner(value: &str) -> Option<ParsedNoituPhrase> {
    let display = clean_phrase_display(value, true);
    if display.is_empty() {
        return None;
    }

    let words: Vec<&str> = display.split(' ').filter(|word| !word.is_empty()).collect();
    if !(2..=4).contains(&words.len()) {
        return None;
    }

    let syllables: Vec<String> = words.iter().map(|word| normalize_syllable_inner(word)).collect();
    if syllables.iter().any(|word| {
        word.is_empty() || !word.chars().all(|character| character.is_ascii_lowercase())
    }) {
        return None;
    }

    Some(ParsedNoituPhrase {
        display,
        normalized: syllables.join(" "),
        first: syllables.first()?.clone(),
        last: syllables.last()?.clone(),
        syllables,
    })
}

#[napi]
pub fn noitu_normalize_syllable(value: String) -> String {
    normalize_syllable_inner(&value)
}

#[napi]
pub fn noitu_normalize_phrase(value: String) -> String {
    normalize_phrase_inner(&value)
}

#[napi]
pub fn noitu_parse_phrase(value: String) -> Option<ParsedNoituPhrase> {
    parse_phrase_inner(&value)
}

#[cfg(test)]
mod noitu_tests {
    use super::*;

    #[test]
    fn normalizes_vietnamese_diacritics_punctuation_and_spacing() {
        assert_eq!(normalize_phrase_inner("  VIÊN   CHỨC! "), "vien chuc");
        assert_eq!(normalize_syllable_inner("ĐIỆN"), "dien");
    }

    #[test]
    fn parses_valid_vietnamese_phrases_and_rejects_invalid_word_counts() {
        let parsed = parse_phrase_inner("ĐIỆN-thoại").unwrap();
        assert_eq!(parsed.display, "điện thoại");
        assert_eq!(parsed.normalized, "dien thoai");
        assert_eq!(parsed.first, "dien");
        assert_eq!(parsed.last, "thoai");
        assert_eq!(parsed.syllables, vec!["dien", "thoai"]);

        assert!(parse_phrase_inner("sinh").is_none());
        assert!(parse_phrase_inner("mot hai ba bon nam").is_none());
    }

    #[test]
    fn handles_unicode_whitespace_and_combining_marks() {
        assert_eq!(normalize_phrase_inner("\u{FEFF}VIÊN\u{00A0}CHỨC"), "vien chuc");
        assert_eq!(parse_phrase_inner("a\u{0085}b c").unwrap().normalized, "a b c");
        assert_eq!(normalize_syllable_inner("a\u{0301}"), "a");
    }

    #[test]
    fn rejects_non_ascii_syllables_for_game_phrases() {
        assert!(parse_phrase_inner("猫 猫").is_none());
        assert_eq!(normalize_phrase_inner("猫 猫"), "猫 猫");
    }
}

// Nối Từ room state machine. The N-API boundary receives a compact JSON
// snapshot so the existing JavaScript Map/Set API remains backward compatible.
fn noitu_session_string(value: &Value, key: &str, default: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or(default).to_string()
}

fn noitu_session_players(session: &Value) -> Vec<Value> {
    session.get("players")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn noitu_find_player(players: &[Value], uid: &str) -> Option<usize> {
    players.iter().position(|player| {
        player.get("uid").and_then(Value::as_str) == Some(uid)
    })
}

fn noitu_player(uid: &str, name: &str, points: u64) -> Value {
    json!({ "uid": uid, "name": name, "points": points })
}

fn noitu_phrase_value(phrase: &ParsedNoituPhrase) -> Value {
    json!({
        "display": phrase.display,
        "normalized": phrase.normalized,
        "first": phrase.first,
        "last": phrase.last,
        "syllables": phrase.syllables
    })
}

fn noitu_session_error(session: Value, code: &str) -> Value {
    json!({
        "session": session,
        "result": { "ok": false, "code": code }
    })
}

fn noitu_rotate_turn(session: &mut Value) -> Option<Value> {
    let players = noitu_session_players(session);
    if players.is_empty() {
        session["turnUid"] = Value::Null;
        return None;
    }

    let current_uid = session.get("turnUid").and_then(Value::as_str).unwrap_or("");
    let current_index = noitu_find_player(&players, current_uid);
    let next_index = current_index.map(|index| (index + 1) % players.len()).unwrap_or(0);
    let next = players[next_index].clone();
    session["turnUid"] = next.get("uid").cloned().unwrap_or(Value::Null);
    Some(next)
}

fn noitu_find_successor(
    previous_players: &[Value],
    removed_index: usize,
    remaining_players: &[Value]
) -> Option<Value> {
    previous_players
        .iter()
        .skip(removed_index + 1)
        .find(|candidate| {
            candidate.get("uid")
                .and_then(Value::as_str)
                .is_some_and(|uid| noitu_find_player(remaining_players, uid).is_some())
        })
        .cloned()
        .or_else(|| remaining_players.first().cloned())
}


const NOITU_START_PHRASES: [&str; 15] = [
    "học sinh", "bông hoa", "bầu trời", "máy tính", "mặt trời",
    "đường phố", "trường học", "sách vở", "bóng đá", "điện thoại",
    "nước biển", "cây xanh", "cá voi", "mưa rào", "bàn học",
];

fn noitu_select_start_phrase(payload: &Value) -> Result<String, String> {
    if let Some(phrase) = payload
        .get("startPhrase")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|phrase| !phrase.is_empty())
    {
        return Ok(phrase.to_string());
    }

    if let Some(sample) = payload.get("randomValue").and_then(Value::as_f64) {
        if sample.is_finite() {
            let normalized = sample.clamp(0.0, 1.0 - f64::EPSILON);
            let index = (normalized * NOITU_START_PHRASES.len() as f64).floor() as usize;
            return Ok(NOITU_START_PHRASES[index].to_string());
        }
    }

    // Rejection sampling avoids modulo bias while keeping phrase selection in Rust.
    let phrase_count = NOITU_START_PHRASES.len() as u32;
    let accepted_limit = u32::MAX - (u32::MAX % phrase_count);
    loop {
        let mut bytes = [0_u8; 4];
        getrandom::getrandom(&mut bytes)
            .map_err(|error| format!("không thể chọn cụm từ Nối Từ ngẫu nhiên: {error}"))?;
        let sample = u32::from_ne_bytes(bytes);
        if sample < accepted_limit {
            let index = (sample % phrase_count) as usize;
            return Ok(NOITU_START_PHRASES[index].to_string());
        }
    }
}

pub(crate) fn noitu_session_operation_inner(operation: &str, payload: Value) -> Result<Value, String> {
    if operation == "create" {
        let start_phrase = noitu_select_start_phrase(&payload)?;
        let phrase = parse_phrase_inner(&start_phrase)
            .ok_or_else(|| "invalid Nối Từ starter phrase".to_string())?;
        let uid = noitu_session_string(&payload, "ownerId", "");
        let name = noitu_session_string(&payload, "ownerName", "Player");
        let thread_id = noitu_session_string(&payload, "threadId", "");
        let now = payload.get("now").cloned().unwrap_or_else(|| json!(0));
        let phrase_value = noitu_phrase_value(&phrase);
        let session = json!({
            "threadId": thread_id,
            "ownerId": uid,
            "ownerName": name,
            "players": [noitu_player(&uid, &name, 0)],
            "turnUid": uid,
            "currentPhrase": phrase_value,
            "used": [phrase.normalized],
            "history": [phrase.display],
            "moves": 0,
            "startedAt": now,
            "lastMoveAt": now,
            "status": "active"
        });
        return Ok(json!({ "session": session }));
    }

    let mut session = payload.get("session").cloned().unwrap_or(Value::Null);
    if !session.is_object()
        || session.get("status").and_then(Value::as_str) != Some("active")
    {
        return Ok(noitu_session_error(session, "NO_GAME"));
    }

    let uid = noitu_session_string(&payload, "uid", "");
    let mut players = noitu_session_players(&session);
    let player_index = noitu_find_player(&players, &uid);

    match operation {
        "join" => {
            if player_index.is_some() {
                return Ok(noitu_session_error(session, "ALREADY_JOINED"));
            }
            let name = noitu_session_string(&payload, "name", "Player");
            let player = noitu_player(&uid, &name, 0);
            players.push(player.clone());
            session["players"] = Value::Array(players.clone());
            Ok(json!({
                "session": session,
                "result": { "ok": true, "count": players.len(), "player": player }
            }))
        }
        "leave" => {
            let Some(index) = player_index else {
                return Ok(noitu_session_error(session, "NOT_JOINED"));
            };
            let previous_players = players.clone();
            let removed_player = players.remove(index);
            let successor = noitu_find_successor(&previous_players, index, &players);

            if session.get("ownerId").and_then(Value::as_str) == Some(uid.as_str()) {
                if let Some(next_owner) = successor.as_ref() {
                    session["ownerId"] = next_owner.get("uid").cloned().unwrap_or(Value::Null);
                    session["ownerName"] = next_owner.get("name").cloned().unwrap_or_else(|| json!(""));
                } else {
                    session["ownerId"] = Value::Null;
                    session["ownerName"] = json!("");
                }
            }

            if session.get("turnUid").and_then(Value::as_str) == Some(uid.as_str()) {
                session["turnUid"] = successor.as_ref()
                    .and_then(|player| player.get("uid").cloned())
                    .unwrap_or(Value::Null);
            }

            session["players"] = Value::Array(players.clone());
            let turn_uid = session.get("turnUid").and_then(Value::as_str);
            let next_player = turn_uid
                .and_then(|current| noitu_find_player(&players, current))
                .map(|index| players[index].clone())
                .unwrap_or(Value::Null);

            Ok(json!({
                "session": session,
                "result": {
                    "ok": true,
                    "empty": players.is_empty(),
                    "player": removed_player,
                    "nextPlayer": next_player
                }
            }))
        }
        "play" => {
            let Some(index) = player_index else {
                return Ok(noitu_session_error(session, "NOT_JOINED"));
            };
            let current_uid = session.get("turnUid").and_then(Value::as_str);
            if current_uid != Some(uid.as_str()) {
                return Ok(json!({
                    "session": session,
                    "result": {
                        "ok": false,
                        "code": "NOT_TURN",
                        "currentUid": session.get("turnUid").cloned().unwrap_or(Value::Null)
                    }
                }));
            }

            let value = noitu_session_string(&payload, "value", "");
            let Some(phrase) = parse_phrase_inner(&value) else {
                return Ok(noitu_session_error(session, "INVALID_PHRASE"));
            };
            let expected = session.get("currentPhrase")
                .and_then(|current| current.get("last"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if phrase.first != expected {
                return Ok(json!({
                    "session": session,
                    "result": { "ok": false, "code": "WRONG_LINK", "expected": expected }
                }));
            }

            let normalized = Value::String(phrase.normalized.clone());
            let mut used = session.get("used")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if used.contains(&normalized) {
                return Ok(noitu_session_error(session, "DUPLICATE"));
            }

            let points = players[index]
                .get("points")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .saturating_add(1);
            players[index]["points"] = json!(points);
            session["players"] = Value::Array(players);
            session["currentPhrase"] = noitu_phrase_value(&phrase);
            used.push(normalized);
            session["used"] = Value::Array(used);

            let mut history = session.get("history")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            history.push(json!(phrase.display));
            if history.len() > 100 {
                history.remove(0);
            }
            session["history"] = Value::Array(history);

            let moves = session.get("moves")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .saturating_add(1);
            session["moves"] = json!(moves);
            session["lastMoveAt"] = payload.get("now").cloned()
                .unwrap_or_else(|| session.get("lastMoveAt").cloned().unwrap_or_else(|| json!(0)));

            let next_player = noitu_rotate_turn(&mut session).unwrap_or(Value::Null);
            Ok(json!({
                "session": session,
                "result": {
                    "ok": true,
                    "phrase": noitu_phrase_value(&phrase),
                    "points": points,
                    "moves": moves,
                    "nextPlayer": next_player
                }
            }))
        }
        "pass" => {
            if player_index.is_none() {
                return Ok(noitu_session_error(session, "NOT_JOINED"));
            }
            if session.get("turnUid").and_then(Value::as_str) != Some(uid.as_str()) {
                return Ok(json!({
                    "session": session,
                    "result": {
                        "ok": false,
                        "code": "NOT_TURN",
                        "currentUid": session.get("turnUid").cloned().unwrap_or(Value::Null)
                    }
                }));
            }
            let next_player = noitu_rotate_turn(&mut session).unwrap_or(Value::Null);
            Ok(json!({
                "session": session,
                "result": { "ok": true, "nextPlayer": next_player }
            }))
        }
        _ => Err(format!("unknown Nối Từ session operation: {operation}"))
    }
}

#[cfg(test)]
mod noitu_session_tests {
    use super::*;

    fn create_test_session() -> Value {
        noitu_session_operation_inner("create", json!({
            "threadId": "group-1",
            "ownerId": "user-1",
            "ownerName": "A",
            "startPhrase": "học sinh",
            "now": 100
        }))
        .expect("session creation should succeed")["session"].clone()
    }

    #[test]
    fn starter_phrase_selection_is_owned_by_rust_and_supports_deterministic_injection() {
        assert_eq!(noitu_select_start_phrase(&json!({ "randomValue": 0.0 })).unwrap(), "học sinh");
        assert_eq!(noitu_select_start_phrase(&json!({ "randomValue": 1.0 })).unwrap(), "bàn học");
        assert_eq!(
            noitu_select_start_phrase(&json!({ "startPhrase": "  cụm từ thử  " })).unwrap(),
            "cụm từ thử"
        );

        let generated = noitu_select_start_phrase(&json!({})).unwrap();
        assert!(NOITU_START_PHRASES.contains(&generated.as_str()));
        assert!(parse_phrase_inner(&generated).is_some());
    }


    #[test]
    fn creates_session_and_rotates_turns_after_valid_moves() {
        let session = create_test_session();
        let joined = noitu_session_operation_inner("join", json!({
            "session": session, "uid": "user-2", "name": "B"
        })).unwrap();
        let session = joined["session"].clone();
        assert_eq!(joined["result"]["ok"], true);
        assert_eq!(joined["result"]["count"], 2);

        let first = noitu_session_operation_inner("play", json!({
            "session": session, "uid": "user-1", "value": "sinh viên", "now": 101
        })).unwrap();
        let session = first["session"].clone();
        assert_eq!(first["result"]["ok"], true);
        assert_eq!(first["result"]["nextPlayer"]["uid"], "user-2");
        assert_eq!(session["moves"], 1);
        assert_eq!(session["players"][0]["points"], 1);

        let second = noitu_session_operation_inner("play", json!({
            "session": session, "uid": "user-2", "value": "viên chức", "now": 102
        })).unwrap();
        assert_eq!(second["result"]["ok"], true);
        assert_eq!(second["result"]["nextPlayer"]["uid"], "user-1");
        assert_eq!(second["session"]["moves"], 2);
        assert_eq!(second["session"]["currentPhrase"]["normalized"], "vien chuc");
    }

    #[test]
    fn rejects_wrong_turn_invalid_link_and_duplicate_phrases() {
        let session = create_test_session();
        let joined = noitu_session_operation_inner("join", json!({
            "session": session, "uid": "user-2", "name": "B"
        })).unwrap();
        let session = joined["session"].clone();

        let wrong_turn = noitu_session_operation_inner("play", json!({
            "session": session, "uid": "user-2", "value": "sinh viên", "now": 101
        })).unwrap();
        assert_eq!(wrong_turn["result"]["code"], "NOT_TURN");

        let wrong_link = noitu_session_operation_inner("play", json!({
            "session": session, "uid": "user-1", "value": "bàn ghế", "now": 101
        })).unwrap();
        assert_eq!(wrong_link["result"]["code"], "WRONG_LINK");

        let invalid = noitu_session_operation_inner("play", json!({
            "session": session, "uid": "user-1", "value": "sinh", "now": 101
        })).unwrap();
        assert_eq!(invalid["result"]["code"], "INVALID_PHRASE");

        let mut duplicate_session = session;
        duplicate_session["used"] = json!(["hoc sinh", "sinh vien"]);
        let duplicate = noitu_session_operation_inner("play", json!({
            "session": duplicate_session, "uid": "user-1", "value": "sinh viên", "now": 101
        })).unwrap();
        assert_eq!(duplicate["result"]["code"], "DUPLICATE");
    }

    #[test]
    fn leaving_owner_hands_ownership_and_turn_to_next_remaining_player() {
        let session = create_test_session();
        let joined_2 = noitu_session_operation_inner("join", json!({
            "session": session, "uid": "user-2", "name": "B"
        })).unwrap();
        let joined_3 = noitu_session_operation_inner("join", json!({
            "session": joined_2["session"], "uid": "user-3", "name": "C"
        })).unwrap();

        let left = noitu_session_operation_inner("leave", json!({
            "session": joined_3["session"], "uid": "user-1"
        })).unwrap();
        assert_eq!(left["result"]["ok"], true);
        assert_eq!(left["session"]["ownerId"], "user-2");
        assert_eq!(left["session"]["ownerName"], "B");
        assert_eq!(left["session"]["turnUid"], "user-2");

        let passed = noitu_session_operation_inner("pass", json!({
            "session": left["session"], "uid": "user-2"
        })).unwrap();
        assert_eq!(passed["result"]["nextPlayer"]["uid"], "user-3");
        assert_eq!(passed["session"]["turnUid"], "user-3");
    }
}
