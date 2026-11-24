use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

fn sam_deal_random_values(payload: &Value) -> Result<Vec<f64>, String> {
    if let Some(values) = payload.get("randomValues").and_then(Value::as_array) {
        return Ok(values.iter().map(|value| {
            value.as_f64()
                .or_else(|| value.as_i64().map(|number| number as f64))
                .filter(|number| number.is_finite())
                .unwrap_or(0.0)
        }).collect());
    }

    let mut samples = Vec::with_capacity(52);
    for _ in 0..52 {
        let mut bytes = [0_u8; 8];
        getrandom::getrandom(&mut bytes)
            .map_err(|error| format!("không thể tạo bộ bài Sâm an toàn: {error}"))?;
        // 53 random bits give a uniform finite sample in [0, 1).
        let value = u64::from_ne_bytes(bytes) >> 11;
        samples.push(value as f64 / 9_007_199_254_740_992.0);
    }
    Ok(samples)
}

#[derive(Default)]
pub struct SamServiceStore {
    rooms_by_thread: HashMap<String, Value>,
    threads_by_code: HashMap<String, String>,
    previous_winners: HashMap<String, String>,
}

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn integer(value: &Value, key: &str, fallback: i64) -> i64 {
    value.get(key)
        .and_then(|item| item.as_i64().or_else(|| item.as_f64().map(|number| number.floor() as i64)))
        .unwrap_or(fallback)
}

fn numeric_value(value: &Value) -> i64 {
    value.as_i64()
        .or_else(|| value.as_f64().map(|number| number.floor() as i64))
        .unwrap_or(0)
}

fn bool_value(value: &Value, key: &str) -> bool {
    match value.get(key) {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().unwrap_or(0.0) != 0.0,
        Some(Value::String(text)) => !text.is_empty(),
        Some(_) => true,
    }
}

fn array(value: &Value, key: &str) -> Vec<Value> {
    value.get(key).and_then(Value::as_array).cloned().unwrap_or_default()
}

fn card_from_value(value: &Value) -> Option<super::SamCard> {
    let rank = value.get("rank")?.as_f64()
        .or_else(|| value.get("rank")?.as_i64().map(|n| n as f64))?;
    let suit = value.get("suit")?.as_str()?.to_string();
    if !super::sam_valid_rank(rank) || super::sam_suit_weight(&suit) < 0 {
        return None;
    }
    let id = value.get("id").and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("{}{}", rank as u32, suit));
    Some(super::SamCard { rank, suit, id })
}

fn cards_from_value(value: &Value) -> Vec<super::SamCard> {
    value.as_array().map(|items| items.iter().filter_map(card_from_value).collect()).unwrap_or_default()
}

fn cards_value(cards: &[super::SamCard]) -> Value {
    Value::Array(cards.iter().map(|card| json!({
        "rank": card.rank,
        "suit": card.suit,
        "id": card.id
    })).collect())
}

fn combo_from_value(value: &Value) -> Option<super::SamCombo> {
    if value.is_null() || !value.is_object() { return None; }
    let combo_type = value.get("type").or_else(|| value.get("comboType"))
        .or_else(|| value.get("combo_type")).and_then(Value::as_str)?.to_string();
    let cards = cards_from_value(value.get("cards").unwrap_or(&Value::Null));
    if cards.is_empty() { return None; }
    let length = integer(value, "length", cards.len() as i64).max(0) as u32;
    let main_rank = value.get("mainRank").or_else(|| value.get("main_rank"))
        .and_then(Value::as_f64).or_else(|| value.get("mainRank").or_else(|| value.get("main_rank"))
            .and_then(Value::as_i64).map(|n| n as f64))
        .unwrap_or_else(|| cards.last().map(|card| card.rank).unwrap_or(0.0));
    let high_suit = value.get("highSuit").or_else(|| value.get("high_suit"))
        .and_then(Value::as_i64).unwrap_or_else(|| cards.iter().map(|card| super::sam_suit_weight(&card.suit) as i64).max().unwrap_or(-1)) as i32;
    let card_count = integer(value, "cardCount", cards.len() as i64).max(0) as u32;
    Some(super::SamCombo { combo_type, cards, length, main_rank, high_suit, card_count })
}

fn combo_value(combo: &super::SamCombo) -> Value {
    json!({
        "type": combo.combo_type,
        "cards": cards_value(&combo.cards),
        "length": combo.length,
        "mainRank": combo.main_rank,
        "highSuit": combo.high_suit,
        "cardCount": combo.card_count
    })
}

fn error(code: &str) -> Value {
    json!({ "ok": false, "code": code })
}

fn player_uid(player: &Value) -> String {
    text(player, "uid")
}

fn hand_for<'a>(room: &'a Value, uid: &str) -> Option<&'a Vec<Value>> {
    room.get("hands")?.get(uid)?.as_array()
}

fn room_is_busy(room: &Value) -> bool {
    let status = text(room, "status");
    !status.is_empty() && status != "finished" && status != "cancelled"
}

fn room_snapshot(room: &Value) -> Value {
    if room.is_null() { return Value::Null; }
    let players = array(room, "players");
    let finish_order = array(room, "finishOrder");
    let status = text(room, "status");
    let hands = room.get("hands");
    let display_players: Vec<Value> = players.iter().map(|player| {
        let uid = player_uid(player);
        let hand_count = hands.and_then(|all| all.get(&uid)).and_then(Value::as_array)
            .map(|items| json!(items.len()))
            .unwrap_or_else(|| if status == "waiting" { Value::Null } else { json!(10) });
        let place = finish_order.iter().position(|item| item.as_str() == Some(uid.as_str()))
            .map(|index| index + 1).unwrap_or(0);
        let mut output = player.clone();
        if let Some(object) = output.as_object_mut() {
            object.insert("handCount".to_string(), hand_count);
            object.insert("place".to_string(), json!(place));
        }
        output
    }).collect();

    let mut output = room.clone();
    if let Some(object) = output.as_object_mut() {
        object.insert("players".to_string(), json!(display_players));
        object.insert("playerCount".to_string(), json!(players.len()));
        object.insert("bet".to_string(), json!(integer(room, "stake", 300)));
        object.insert("samCallerHasPlayed".to_string(), json!(bool_value(room, "samCallerHasPlayed")));
    }
    output
}

fn success_room(room: &Value, extra: Value) -> Value {
    let mut output = extra.as_object().cloned().unwrap_or_default();
    output.entry("ok".to_string()).or_insert(json!(true));
    output.insert("room".to_string(), room_snapshot(room));
    output.insert("state".to_string(), room.clone());
    Value::Object(output)
}

fn set_string_array(room: &mut Value, key: &str, values: Vec<String>) {
    room[key] = Value::Array(values.into_iter().map(Value::String).collect());
}

fn passed_set(room: &Value) -> HashSet<String> {
    array(room, "passed").iter().filter_map(Value::as_str).map(str::to_string).collect()
}

fn finish_order(room: &Value) -> Vec<String> {
    array(room, "finishOrder").iter().filter_map(Value::as_str).map(str::to_string).collect()
}

fn next_player(room: &Value, uid: &str) -> Option<String> {
    let players = array(room, "players");
    if players.is_empty() { return None; }
    let index = players.iter().position(|player| player_uid(player) == uid).unwrap_or(0);
    let finished = finish_order(room);
    let passed = passed_set(room);
    for step in 1..=players.len() {
        let candidate = &players[(index + step) % players.len()];
        let candidate_uid = player_uid(candidate);
        if !candidate_uid.is_empty()
            && !finished.iter().any(|finished_uid| finished_uid == &candidate_uid)
            && !passed.contains(&candidate_uid)
        {
            return Some(candidate_uid);
        }
    }
    None
}

fn valid_room_code(code: &str) -> bool {
    code.len() == 5 && code.bytes().all(|byte| byte.is_ascii_digit())
}

fn generate_game_token() -> Result<String, String> {
    let mut bytes = [0_u8; 16];
    getrandom::getrandom(&mut bytes)
        .map_err(|error| format!("không thể tạo mã phiên Sâm: {error}"))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3],
        bytes[4], bytes[5], bytes[6], bytes[7],
        bytes[8], bytes[9], bytes[10], bytes[11],
        bytes[12], bytes[13], bytes[14], bytes[15]
    ))
}

fn make_player(player: &Value) -> Value {
    let uid = text(player, "uid");
    let name = {
        let raw = player.get("name").and_then(Value::as_str).unwrap_or("Người chơi");
        let cleaned = raw.replace(['\r', '\n', '\t'], " ");
        cleaned.chars().take(40).collect::<String>()
    };
    json!({ "uid": uid, "name": name })
}

fn now_value(payload: &Value) -> i64 {
    integer(payload, "now", 0)
}

fn cards_remove(hand: &[super::SamCard], played: &[super::SamCard]) -> Vec<super::SamCard> {
    let ids: HashSet<String> = played.iter().map(|card| card.id.clone()).collect();
    hand.iter().filter(|card| !ids.contains(&card.id)).cloned().collect()
}

fn validation_output(validation: super::SamValidationResult) -> Value {
    if validation.ok {
        return json!({ "ok": true, "combo": validation.combo.map(|combo| json!({
            "type": combo.combo_type,
            "cards": cards_value(&combo.cards),
            "length": combo.length,
            "mainRank": combo.main_rank,
            "highSuit": combo.high_suit,
            "cardCount": combo.card_count
        })) });
    }
    let code = validation.code.unwrap_or_else(|| "INVALID_COMBINATION".to_string());
    if code == "CANNOT_BEAT" {
        let combo = validation.combo.map(|value| json!({
            "type": value.combo_type,
            "cards": cards_value(&value.cards),
            "length": value.length,
            "mainRank": value.main_rank,
            "highSuit": value.high_suit,
            "cardCount": value.card_count
        }));
        let current = validation.current_combo.map(|value| json!({
            "type": value.combo_type,
            "cards": cards_value(&value.cards),
            "length": value.length,
            "mainRank": value.main_rank,
            "highSuit": value.high_suit,
            "cardCount": value.card_count
        }));
        return json!({ "ok": false, "code": code, "combo": combo, "currentCombo": current });
    }
    json!({ "ok": false, "code": code })
}

fn stake_for_play(room: &Value) -> i64 {
    let raw = integer(room, "stake", 5_000);
    (if raw == 0 { 5_000 } else { raw }).max(1)
}

fn finish_room(room: &Value, winner_uid: &str, reason: &str, now: i64) -> Value {
    super::sam_settlement::finish_room(room, winner_uid, reason, now)
}

fn play_room(room: &mut Value, actor: &str, selected_cards: Vec<super::SamCard>, now: i64) -> Value {
    if text(room, "status") != "playing" { return error("NO_GAME"); }
    if bool_value(room, "cancelPending") { return error("CANCEL_PENDING"); }
    let Some(hand_values) = hand_for(room, actor).cloned() else { return error("NOT_PLAYER"); };
    let hand = cards_from_value(&Value::Array(hand_values));
    if text(room, "turnUid") != actor { return error("NOT_TURN"); }
    if passed_set(room).contains(actor) { return error("ALREADY_PASSED"); }

    let one_card_opponents: Vec<String> = array(room, "players").iter()
        .filter_map(|player| {
            let uid = player_uid(player);
            if uid == actor { return None; }
            (hand_for(room, &uid).map(|items| items.len()) == Some(1)).then_some(uid)
        }).collect();
    let highest_rank = hand.iter().map(|card| card.rank).fold(0.0_f64, f64::max);
    let ignores_highest = !one_card_opponents.is_empty()
        && highest_rank > 0.0
        && !selected_cards.iter().any(|card| card.rank == highest_rank);

    let current_combo = combo_from_value(room.get("currentCombo").unwrap_or(&Value::Null));
    let validation = super::sam_validate_play_inner(hand.clone(), selected_cards, current_combo, false);
    if !validation.ok {
        return validation_output(validation);
    }
    let combo = validation.combo.expect("successful Sâm validation has a combo");
    let remaining_hand = cards_remove(&hand, &combo.cards);
    if remaining_hand.len() == 1 && remaining_hand[0].rank == 15.0 {
        return error("CANNOT_LEAVE_TWO_LAST");
    }
    if remaining_hand.is_empty() && combo.cards.iter().any(|card| card.rank == 15.0) {
        return error("CANNOT_FINISH_WITH_TWO");
    }

    if ignores_highest {
        let total_cards: i64 = array(room, "players").iter().map(|player| {
            hand_for(room, &player_uid(player)).map(|cards| cards.len() as i64).unwrap_or(0)
        }).sum();
        let amount = total_cards.saturating_mul(stake_for_play(room));
        if !room.get("baoOneViolations").is_some_and(Value::is_array) {
            room["baoOneViolations"] = json!([]);
        }
        if let Some(violations) = room["baoOneViolations"].as_array_mut() {
            for target_uid in &one_card_opponents {
                violations.push(json!({
                    "from": actor, "to": target_uid, "amount": amount
                }));
            }
        }
    }

    let old_combo = combo_from_value(room.get("currentCombo").unwrap_or(&Value::Null));
    let last_player = text(room, "lastPlayerUid");
    if let Some(old_combo) = old_combo.as_ref() {
        if !last_player.is_empty()
            && combo.combo_type == "fourKind"
            && ((old_combo.combo_type == "single" && old_combo.main_rank == 15.0)
                || old_combo.combo_type == "fourKind")
        {
            if !room.get("chopEvents").is_some_and(Value::is_array) {
                room["chopEvents"] = json!([]);
            }
            let stake = stake_for_play(room);
            let events_len = array(room, "chopEvents").len();
            let chain = room.get("activeChopChain").cloned().unwrap_or(Value::Null);
            let event_index = integer(&chain, "eventIndex", -1);
            let last_event_target = room["chopEvents"].as_array()
                .and_then(|items| items.last())
                .map(|event| text(event, "to"))
                .unwrap_or_default();
            let is_chain = old_combo.combo_type == "fourKind"
                && !chain.is_null()
                && event_index == events_len as i64 - 1
                && last_event_target == last_player;
            if is_chain {
                let count = integer(&chain, "count", 0).saturating_add(1);
                if let Some(event) = room["chopEvents"].as_array_mut().and_then(|items| items.last_mut()) {
                    event["from"] = json!(last_player);
                    event["to"] = json!(actor);
                    event["amount"] = json!(15_i64.saturating_mul(stake).saturating_mul(count));
                    event["reason"] = json!("chop-chain");
                }
                room["activeChopChain"]["count"] = json!(count);
                room["activeChopChain"]["from"] = json!(last_player);
            } else {
                let reason = if old_combo.combo_type == "fourKind" { "chop-four-kind" } else { "chop-two" };
                room["chopEvents"].as_array_mut().expect("chop events array").push(json!({
                    "from": last_player,
                    "to": actor,
                    "amount": 15_i64.saturating_mul(stake),
                    "reason": reason
                }));
                let event_index = room["chopEvents"].as_array().map(|items| items.len() as i64 - 1).unwrap_or(0);
                room["activeChopChain"] = json!({
                    "eventIndex": event_index, "from": last_player, "count": 1
                });
            }
        } else {
            room["activeChopChain"] = Value::Null;
        }
    } else {
        room["activeChopChain"] = Value::Null;
    }

    room["hands"][actor] = cards_value(&remaining_hand);
    room["currentCombo"] = combo_value(&combo);
    room["lastPlayerUid"] = json!(actor);
    let player_name = array(room, "players").iter()
        .find(|player| player_uid(player) == actor)
        .map(|player| text(player, "name"))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| actor.to_string());
    room["lastPlay"] = json!({
        "uid": actor, "name": player_name, "cards": cards_value(&combo.cards)
    });
    room["playedCount"] = json!(integer(room, "playedCount", 0).saturating_add(1));
    if !room.get("playedByUid").is_some_and(Value::is_object) {
        room["playedByUid"] = json!({});
    }
    let played_before = room["playedByUid"].get(actor)
        .map(|value| numeric_value(value))
        .unwrap_or(0);
    room["playedByUid"][actor] = json!(played_before.saturating_add(combo.cards.len() as i64));

    let mut sam_lung = false;
    if text(room, "samStatus") == "called"
        && bool_value(room, "samCallerHasPlayed")
        && actor != text(room, "samCallerUid")
    {
        room["samStatus"] = json!("failed");
        room["samBlockedByUid"] = json!(actor);
        sam_lung = true;
    }
    if text(room, "samStatus") == "called" && actor == text(room, "samCallerUid") {
        room["samCallerHasPlayed"] = json!(true);
    }

    if remaining_hand.is_empty() {
        let finished = finish_room(room, actor, "normal", now);
        *room = finished["room"].clone();
        return success_room(room, json!({
            "finished": true,
            "samLung": sam_lung,
            "samSuccess": text(room, "samCallerUid") == actor && text(room, "samStatus") == "success",
            "combo": combo_value(&combo)
        }));
    }

    if let Some(next_uid) = next_player(room, actor) {
        room["turnUid"] = json!(next_uid);
    } else {
        room["currentCombo"] = Value::Null;
        room["lastPlay"] = Value::Null;
        room["lastPlayerUid"] = Value::Null;
        room["activeChopChain"] = Value::Null;
        set_string_array(room, "passed", Vec::new());
        room["turnUid"] = json!(actor);
        return success_room(room, json!({
            "finished": false, "roundCleared": true, "samLung": sam_lung,
            "combo": combo_value(&combo)
        }));
    }
    success_room(room, json!({
        "finished": false, "samLung": sam_lung, "combo": combo_value(&combo)
    }))
}

fn pass_room(room: &mut Value, actor: &str) -> Value {
    if text(room, "status") != "playing" { return error("NO_GAME"); }
    if bool_value(room, "cancelPending") { return error("CANCEL_PENDING"); }
    if hand_for(room, actor).is_none() { return error("NOT_PLAYER"); }
    if text(room, "turnUid") != actor { return error("NOT_TURN"); }
    let Some(current_combo) = combo_from_value(room.get("currentCombo").unwrap_or(&Value::Null)) else {
        return error("CANNOT_PASS_ON_LEAD");
    };
    let last_player = text(room, "lastPlayerUid");
    if last_player.is_empty() { return error("CANNOT_PASS_ON_LEAD"); }
    if last_player == actor { return error("LEADER_CANNOT_PASS"); }

    if current_combo.combo_type == "single" {
        let finish = finish_order(room);
        let reported_one = array(room, "players").iter().find_map(|player| {
            let uid = player_uid(player);
            if uid == actor || finish.iter().any(|id| id == &uid) { return None; }
            (hand_for(room, &uid).map(|items| items.len()) == Some(1)).then_some(uid)
        });
        let hand = cards_from_value(&Value::Array(hand_for(room, actor).cloned().unwrap_or_default()));
        let highest = hand.iter().map(|card| card.rank).fold(0.0_f64, f64::max);
        if let Some(reported_uid) = reported_one {
            if highest > current_combo.main_rank {
                return json!({
                    "ok": false,
                    "code": "MUST_PLAY_HIGHEST_CARD",
                    "reportedUid": reported_uid
                });
            }
        }
    }

    let mut passed = passed_set(room);
    passed.insert(actor.to_string());
    set_string_array(room, "passed", passed.iter().cloned().collect());
    let players = array(room, "players");
    let finished = finish_order(room);
    let active_count = players.iter().filter(|player| {
        let uid = player_uid(player);
        !finished.iter().any(|id| id == &uid)
    }).count();
    let required_passes = active_count.saturating_sub(1);
    if passed.len() >= required_passes {
        room["currentCombo"] = Value::Null;
        room["lastPlay"] = Value::Null;
        room["activeChopChain"] = Value::Null;
        set_string_array(room, "passed", Vec::new());
        room["turnUid"] = json!(last_player);
        return success_room(room, json!({ "roundCleared": true }));
    }
    let Some(next_uid) = next_player(room, actor) else {
        return error("NO_TURN");
    };
    room["turnUid"] = json!(next_uid);
    success_room(room, json!({ "roundCleared": false }))
}

impl SamServiceStore {
    fn generate_room_code(&self) -> Result<String, String> {
        let range = (u32::MAX as u64) + 1;
        let upper = 90_000_u64;
        let accepted_limit = range - (range % upper);
        for _ in 0..256 {
            let mut bytes = [0_u8; 4];
            getrandom::getrandom(&mut bytes)
                .map_err(|error| format!("không thể tạo mã phòng Sâm: {error}"))?;
            let sample = u32::from_ne_bytes(bytes) as u64;
            if sample >= accepted_limit { continue; }
            let code = format!("{:05}", 10_000 + (sample % upper));
            if !self.threads_by_code.contains_key(&code) { return Ok(code); }
        }
        Err("không thể tạo mã phòng Sâm không trùng".to_string())
    }

    fn save_room(&mut self, mut room: Value) -> Value {
        let thread_id = text(&room, "threadId");
        let code = text(&room, "id");
        if !thread_id.is_empty() && !code.is_empty() {
            let version = if let Some(previous) = self.rooms_by_thread.get(&thread_id) {
                let previous_version = integer(previous, "_turnVersion", 0);
                let turn_changed = text(previous, "turnUid") != text(&room, "turnUid");
                let transitioned = previous_version.saturating_add(if turn_changed { 1 } else { 0 });
                transitioned.max(integer(&room, "_turnVersion", transitioned))
            } else {
                integer(&room, "_turnVersion", 0)
            };
            room["_turnVersion"] = json!(version);
            self.threads_by_code.insert(code, thread_id.clone());
            self.rooms_by_thread.insert(thread_id, room.clone());
        }
        room
    }

    fn do_finish(&mut self, room: &mut Value, winner_uid: &str, reason: &str, now: i64) -> Value {
        let finished = finish_room(room, winner_uid, reason, now);
        *room = finished["room"].clone();
        let thread_id = text(room, "threadId");
        if !winner_uid.is_empty() {
            self.previous_winners.insert(thread_id, winner_uid.to_string());
        }
        room.get("results").cloned().unwrap_or_else(|| json!([]))
    }

    pub fn execute(&mut self, operation: &str, payload: Value) -> Result<Value, String> {
        let thread_id = text(&payload, "threadId");
        match operation {
            "deal_and_start" => {
                let Some(room) = self.rooms_by_thread.get(&thread_id).cloned() else {
                    return Ok(error("NO_ROOM"));
                };
                if text(&room, "status") != "waiting" {
                    return Ok(error("ALREADY_STARTED"));
                }
                if integer(&room, "startCountdownAt", 0) > 0 {
                    return Ok(error("STARTING"));
                }
                let uid = text(&payload, "uid");
                if text(&room, "ownerId") != uid {
                    return Ok(error("NOT_OWNER"));
                }
                let players = array(&room, "players");
                if players.len() < 2 {
                    return Ok(error("NEED_TWO_PLAYERS"));
                }
                if players.len() > 4 {
                    return Ok(error("FULL"));
                }

                let player_ids: Vec<String> = players.iter().map(player_uid).collect();
                let samples = match sam_deal_random_values(&payload) {
                    Ok(samples) => samples,
                    Err(_) => return Ok(error("RANDOM_GENERATION_FAILED")),
                };
                let dealt = match super::sam_deal_cards_inner(&player_ids, &samples) {
                    Ok(dealt) => dealt,
                    Err(_) => return Ok(error("INVALID_DEAL")),
                };

                // Reuse the Rust start transition so previous-winner selection,
                // white-hand priority and the final room state stay in one runtime.
                self.execute("start", json!({
                    "threadId": thread_id,
                    "uid": uid,
                    "hands": dealt.get("hands").cloned().unwrap_or(Value::Null),
                    "firstPlayerId": dealt.get("firstPlayerId").cloned().unwrap_or(Value::Null),
                    "now": payload.get("now").cloned().unwrap_or_else(|| json!(0))
                }))
            }

            "create" => {
                let owner = payload.get("owner").cloned().unwrap_or(Value::Null);
                let owner_player = make_player(&owner);
                if thread_id.is_empty() || text(&owner_player, "uid").is_empty() {
                    return Ok(error("INVALID_INPUT"));
                }
                if let Some(existing) = self.rooms_by_thread.get(&thread_id) {
                    if room_is_busy(existing) {
                        return Ok(json!({
                            "ok": false, "code": "ROOM_EXISTS", "room": room_snapshot(existing)
                        }));
                    }
                }
                if self.rooms_by_thread.contains_key(&thread_id) {
                    self.remove_room(&thread_id);
                }
                let requested_id = text(&payload, "id").trim().to_string();
                let id = if requested_id.is_empty() {
                    match self.generate_room_code() {
                        Ok(code) => code,
                        Err(_) => return Ok(error("RANDOM_GENERATION_FAILED")),
                    }
                } else {
                    requested_id
                };
                if !valid_room_code(&id) || self.threads_by_code.contains_key(&id) {
                    return Ok(error("CODE_COLLISION"));
                }
                let requested_token = text(&payload, "gameToken").trim().to_string();
                let game_token = if requested_token.is_empty() {
                    match generate_game_token() {
                        Ok(token) => token,
                        Err(_) => return Ok(error("RANDOM_GENERATION_FAILED")),
                    }
                } else {
                    requested_token
                };
                let mut previous = text(&payload, "previousWinnerUid");
                if previous.is_empty() {
                    previous = self.previous_winners.get(&thread_id).cloned().unwrap_or_default();
                }
                let raw_stake = integer(&payload, "stake", 300);
                let stake = (if raw_stake == 0 { 300 } else { raw_stake }).max(100);
                let room = json!({
                    "id": id,
                    "gameToken": game_token,
                    "threadId": thread_id,
                    "ownerId": text(&owner_player, "uid"),
                    "ownerName": text(&owner_player, "name"),
                    "previousWinnerUid": if previous.is_empty() { Value::Null } else { json!(previous) },
                    "status": "waiting",
                    "players": [owner_player],
                    "hands": Value::Null,
                    "turnUid": Value::Null,
                    "firstPlayerUid": Value::Null,
                    "lastPlayerUid": Value::Null,
                    "lastPlay": Value::Null,
                    "currentCombo": Value::Null,
                    "passed": [],
                    "playedCount": 0,
                    "finishOrder": [],
                    "results": Value::Null,
                    "winnerUid": Value::Null,
                    "whiteHand": Value::Null,
                    "samCallerUid": Value::Null,
                    "samCallerHasPlayed": false,
                    "samStatus": Value::Null,
                    "samBlockedByUid": Value::Null,
                    "stake": stake,
                    "startCountdownAt": Value::Null,
                    "startCountdownBy": Value::Null,
                    "startCountdownMessage": Value::Null,
                    "playedByUid": {},
                    "chopEvents": [],
                    "activeChopChain": Value::Null,
                    "baoOneViolations": [],
                    "settlement": Value::Null,
                    "settled": false,
                    "createdAt": integer(&payload, "now", 0),
                    "startedAt": Value::Null,
                    "finishedAt": Value::Null,
                    "turnDeadlineAt": Value::Null,
                    "_turnTimeoutToken": 0,
                    "lobbyDeadlineAt": Value::Null,
                    "_lobbyTimeoutToken": 0
                });
                self.save_room(room.clone());
                Ok(json!({
                    "ok": true,
                    "room": room_snapshot(&room),
                    "state": room
                }))
            }
            "join" | "join_waiting" => {
                let code = if operation == "join_waiting" {
                    self.rooms_by_thread.get(&thread_id).map(|room| text(room, "id")).unwrap_or_default()
                } else {
                    text(&payload, "code")
                };
                let Some(owner_thread) = self.threads_by_code.get(&code).cloned() else {
                    return Ok(error(if operation == "join_waiting" { "NO_ROOM" } else { "ROOM_NOT_FOUND" }));
                };
                if owner_thread != thread_id { return Ok(error("WRONG_GROUP")); }
                let Some(mut room) = self.rooms_by_thread.get(&thread_id).cloned() else {
                    return Ok(error("NO_ROOM"));
                };
                if text(&room, "status") != "waiting" { return Ok(error("NOT_WAITING")); }
                if integer(&room, "startCountdownAt", 0) > 0 { return Ok(error("STARTING")); }
                let player = make_player(payload.get("player").unwrap_or(&Value::Null));
                let uid = text(&player, "uid");
                if uid.is_empty() { return Ok(error("INVALID_INPUT")); }
                let players = array(&room, "players");
                if let Some(existing) = players.iter().find(|item| player_uid(item) == uid) {
                    return Ok(json!({
                        "ok": true, "alreadyJoined": true, "player": existing,
                        "room": room_snapshot(&room), "state": room
                    }));
                }
                if players.len() >= 4 { return Ok(error("FULL")); }
                room["players"].as_array_mut().expect("players array").push(player.clone());
                self.save_room(room.clone());
                Ok(json!({
                    "ok": true, "player": player, "room": room_snapshot(&room), "state": room
                }))
            }
            "start" => {
                let Some(mut room) = self.rooms_by_thread.get(&thread_id).cloned() else {
                    return Ok(error("NO_ROOM"));
                };
                if text(&room, "status") != "waiting" { return Ok(error("ALREADY_STARTED")); }
                if integer(&room, "startCountdownAt", 0) > 0 { return Ok(error("STARTING")); }
                let uid = text(&payload, "uid");
                if text(&room, "ownerId") != uid { return Ok(error("NOT_OWNER")); }
                let players = array(&room, "players");
                if players.len() < 2 { return Ok(error("NEED_TWO_PLAYERS")); }
                if players.len() > 4 { return Ok(error("FULL")); }
                let Some(hands) = payload.get("hands").filter(|value| value.is_object()).cloned() else {
                    return Ok(error("INVALID_DEAL"));
                };
                let player_ids: Vec<String> = players.iter().map(player_uid).collect();
                if player_ids.iter().any(|id| hands.get(id).and_then(Value::as_array).map(|items| items.len()) != Some(10)) {
                    return Ok(error("INVALID_DEAL"));
                }
                let previous_winner = {
                    let saved = text(&room, "previousWinnerUid");
                    if !saved.is_empty() { saved } else {
                        self.previous_winners.get(&thread_id).cloned().unwrap_or_default()
                    }
                };
                let valid_previous = !previous_winner.is_empty() && player_ids.iter().any(|id| id == &previous_winner);
                let first_from_deal = text(&payload, "firstPlayerId");
                let first = if valid_previous { previous_winner.clone() } else { first_from_deal };
                if !player_ids.iter().any(|id| id == &first) { return Ok(error("INVALID_DEAL")); }
                room["hands"] = hands;
                room["firstPlayerUid"] = json!(first);
                room["turnUid"] = json!(first);
                room["previousWinnerUid"] = if valid_previous { json!(previous_winner) } else { Value::Null };
                room["lastPlayerUid"] = Value::Null;
                room["lastPlay"] = Value::Null;
                room["currentCombo"] = Value::Null;
                room["passed"] = json!([]);
                room["playedCount"] = json!(0);
                room["finishOrder"] = json!([]);
                room["startedAt"] = json!(now_value(&payload));
                room["status"] = json!("playing");
                room["lobbyDeadlineAt"] = Value::Null;
                room["turnDeadlineAt"] = Value::Null;
                room["startCountdownAt"] = Value::Null;
                room["startCountdownBy"] = Value::Null;
                room["startCountdownMessage"] = Value::Null;

                let candidates_provided = payload.get("whiteHandCandidatesProvided")
                    .and_then(Value::as_bool) == Some(true);
                let mut best: Option<(usize, String, String, Vec<super::SamCard>)> = None;
                if candidates_provided {
                    if let Some(override_value) = payload.get("whiteHandOverride").filter(|value| value.is_object()) {
                        let winner_uid = text(override_value, "uid");
                        let kind = text(override_value, "type");
                        if let Some(index) = players.iter().position(|player| player_uid(player) == winner_uid) {
                            let hand = cards_from_value(room["hands"].get(&winner_uid).unwrap_or(&Value::Null));
                            if !kind.is_empty() {
                                best = Some((index, winner_uid, kind, hand));
                            }
                        }
                    }
                } else {
                    for (index, player) in players.iter().enumerate() {
                        let player_id = player_uid(player);
                        let hand = cards_from_value(room["hands"].get(&player_id).unwrap_or(&Value::Null));
                        if let Some(kind) = super::sam_detect_white_hand_inner(hand.clone()) {
                            let replace = if let Some((best_index, _, best_kind, best_hand)) = best.as_ref() {
                                super::sam_compare_white_hands(
                                    hand.clone(), kind.clone(),
                                    best_hand.clone(), best_kind.clone()
                                ) < 0 || (
                                    super::sam_compare_white_hands(
                                        hand.clone(), kind.clone(),
                                        best_hand.clone(), best_kind.clone()
                                    ) == 0 && index < *best_index
                                )
                            } else { true };
                            if replace { best = Some((index, player_id, kind, hand)); }
                        }
                    }
                }
                if let Some((_index, winner_uid, kind, _hand)) = best {
                    room["whiteHand"] = json!({ "uid": winner_uid, "type": kind });
                    let finished = finish_room(&room, &winner_uid, "white-hand", now_value(&payload));
                    room = finished["room"].clone();
                    self.previous_winners.insert(thread_id.clone(), winner_uid);
                    self.save_room(room.clone());
                    return Ok(success_room(&room, json!({ "ok": true, "finished": true, "whiteHand": room["whiteHand"] })));
                }
                self.save_room(room.clone());
                Ok(success_room(&room, json!({
                    "ok": true, "finished": false, "firstPlayerId": first
                })))
            }
            "play" => {
                let Some(mut room) = self.rooms_by_thread.get(&thread_id).cloned() else {
                    return Ok(error("NO_GAME"));
                };
                let actor = text(&payload, "uid");
                let selected = if payload.get("cards").and_then(Value::as_array).is_some() {
                    cards_from_value(payload.get("cards").unwrap_or(&Value::Null))
                } else if let Some(input) = payload.get("input").and_then(Value::as_str) {
                    let hand = cards_from_value(
                        room.get("hands").and_then(|hands| hands.get(&actor)).unwrap_or(&Value::Null)
                    );
                    let parsed = super::sam_parse_play_text_inner(&hand, input);
                    if parsed.get("ok").and_then(Value::as_bool) != Some(true) {
                        return Ok(parsed);
                    }
                    cards_from_value(parsed.get("cards").unwrap_or(&Value::Null))
                } else {
                    return Ok(error("EMPTY_PLAY"));
                };
                if selected.is_empty() { return Ok(error("EMPTY_PLAY")); }
                let result = play_room(&mut room, &actor, selected, now_value(&payload));
                if result.get("ok").and_then(Value::as_bool) == Some(true) && text(&room, "status") == "finished" {
                    let winner = text(&room, "winnerUid");
                    if !winner.is_empty() { self.previous_winners.insert(thread_id.clone(), winner); }
                }
                if text(&room, "status") == "playing" || text(&room, "status") == "finished" {
                    self.save_room(room);
                }
                Ok(result)
            }
            "pass" => {
                let Some(mut room) = self.rooms_by_thread.get(&thread_id).cloned() else {
                    return Ok(error("NO_GAME"));
                };
                let result = pass_room(&mut room, &text(&payload, "uid"));
                if result.get("ok").and_then(Value::as_bool) == Some(true) {
                    self.save_room(room);
                }
                Ok(result)
            }
            "call_sam" => {
                let Some(mut room) = self.rooms_by_thread.get(&thread_id).cloned() else {
                    return Ok(error("NO_GAME"));
                };
                let uid = text(&payload, "uid");
                if text(&room, "status") != "playing" { return Ok(error("NO_GAME")); }
                if bool_value(&room, "cancelPending") { return Ok(error("CANCEL_PENDING")); }
                if hand_for(&room, &uid).is_none() { return Ok(error("NOT_PLAYER")); }
                if integer(&room, "playedCount", 0) != 0 || !room.get("samStatus").unwrap_or(&Value::Null).is_null() {
                    return Ok(error("TOO_LATE"));
                }
                room["samCallerUid"] = json!(uid);
                room["samCallerHasPlayed"] = json!(false);
                room["samStatus"] = json!("called");
                room["turnUid"] = json!(uid);
                room["_turnVersion"] = json!(integer(&room, "_turnVersion", 0).saturating_add(1));
                room["currentCombo"] = Value::Null;
                room["lastPlayerUid"] = Value::Null;
                room["lastPlay"] = Value::Null;
                room["passed"] = json!([]);
                self.save_room(room.clone());
                Ok(success_room(&room, json!({ "ok": true })))
            }
            "schedule_turn_timeout" => {
                let Some(mut room) = self.rooms_by_thread.get(&thread_id).cloned() else {
                    return Ok(Value::Null);
                };
                if text(&room, "status") != "playing" {
                    return Ok(Value::Null);
                }
                let uid = text(&room, "turnUid");
                let room_id = text(&room, "id");
                let game_token = text(&room, "gameToken");
                if uid.is_empty() || room_id.is_empty() || game_token.is_empty() {
                    return Ok(Value::Null);
                }

                let now = integer(&payload, "now", 0);
                let timeout_ms = integer(&payload, "timeoutMs", 60_000).clamp(1, 3_600_000);
                let deadline_at = now.saturating_add(timeout_ms);
                let timeout_token = integer(&room, "_turnTimeoutToken", 0).saturating_add(1);
                let turn_version = integer(&room, "_turnVersion", 0);
                let played_count = integer(&room, "playedCount", 0);

                room["turnDeadlineAt"] = json!(deadline_at);
                room["_turnTimeoutToken"] = json!(timeout_token);
                let saved = self.save_room(room);
                Ok(json!({
                    "room": saved,
                    "expectedTurnUid": uid,
                    "expectedRoomId": room_id,
                    "expectedGameToken": game_token,
                    "expectedTurnVersion": turn_version,
                    "expectedPlayedCount": played_count,
                    "deadlineAt": deadline_at,
                    "timeoutToken": timeout_token
                }))
            }
            "validate_turn_timeout" => {
                let Some(room) = self.rooms_by_thread.get(&thread_id) else {
                    return Ok(Value::Null);
                };
                let expected_version = integer(&payload, "expectedTurnVersion", -1);
                let expected_played = integer(&payload, "expectedPlayedCount", -1);
                let valid = text(room, "status") == "playing" &&
                    expected_version >= 0 &&
                    integer(room, "_turnVersion", -2) == expected_version &&
                    integer(room, "playedCount", -1) == expected_played &&
                    text(room, "turnUid") == text(&payload, "expectedTurnUid") &&
                    text(room, "id") == text(&payload, "expectedRoomId") &&
                    text(room, "gameToken") == text(&payload, "expectedGameToken");
                if !valid {
                    return Ok(Value::Null);
                }
                if let Some(deadline) = payload.get("expectedDeadlineAt").and_then(Value::as_i64) {
                    let actual_deadline = integer(room, "turnDeadlineAt", -1);
                    let expected_token = integer(&payload, "expectedTimeoutToken", -1);
                    let actual_token = integer(room, "_turnTimeoutToken", -2);
                    if actual_deadline != deadline || expected_token < 0 ||
                        actual_token != expected_token || integer(&payload, "now", 0) < deadline
                    {
                        return Ok(Value::Null);
                    }
                }
                Ok(room.clone())
            }
            "schedule_lobby_timeout" => {
                let Some(mut room) = self.rooms_by_thread.get(&thread_id).cloned() else {
                    return Ok(Value::Null);
                };
                if text(&room, "status") != "waiting" {
                    return Ok(Value::Null);
                }
                let room_id = text(&room, "id");
                let game_token = text(&room, "gameToken");
                let created_at = integer(&room, "createdAt", 0);
                if room_id.is_empty() || game_token.is_empty() {
                    return Ok(Value::Null);
                }

                let now = integer(&payload, "now", 0);
                let timeout_ms = integer(&payload, "timeoutMs", 300_000).clamp(1, 86_400_000);
                let deadline_at = now.saturating_add(timeout_ms);
                let timeout_token = integer(&room, "_lobbyTimeoutToken", 0).saturating_add(1);
                room["lobbyDeadlineAt"] = json!(deadline_at);
                room["_lobbyTimeoutToken"] = json!(timeout_token);
                let saved = self.save_room(room);
                Ok(json!({
                    "room": saved,
                    "expectedRoomId": room_id,
                    "expectedGameToken": game_token,
                    "expectedCreatedAt": created_at,
                    "deadlineAt": deadline_at,
                    "timeoutToken": timeout_token
                }))
            }
            "validate_lobby_timeout" => {
                let Some(room) = self.rooms_by_thread.get(&thread_id) else {
                    return Ok(Value::Null);
                };
                let valid = text(room, "status") == "waiting" &&
                    text(room, "id") == text(&payload, "expectedRoomId") &&
                    text(room, "gameToken") == text(&payload, "expectedGameToken") &&
                    integer(room, "createdAt", 0) == integer(&payload, "expectedCreatedAt", -1);
                if !valid {
                    return Ok(Value::Null);
                }
                if let Some(deadline) = payload.get("expectedDeadlineAt").and_then(Value::as_i64) {
                    let actual_deadline = integer(room, "lobbyDeadlineAt", -1);
                    let expected_token = integer(&payload, "expectedTimeoutToken", -1);
                    let actual_token = integer(room, "_lobbyTimeoutToken", -2);
                    if actual_deadline != deadline || expected_token < 0 ||
                        actual_token != expected_token || integer(&payload, "now", 0) < deadline
                    {
                        return Ok(Value::Null);
                    }
                }
                Ok(room.clone())
            }
            "timeout_turn" => {
                let Some(mut room) = self.rooms_by_thread.get(&thread_id).cloned() else {
                    return Ok(error("NO_TURN"));
                };
                let uid = text(&payload, "uid");
                if text(&room, "status") != "playing" || text(&room, "turnUid") != uid {
                    return Ok(error("NO_TURN"));
                }
                if payload.get("expectedTurnVersion").is_some() {
                    let expected_version = integer(&payload, "expectedTurnVersion", -1);
                    let expected_played = integer(&payload, "expectedPlayedCount", -1);
                    if expected_version < 0 ||
                        integer(&room, "_turnVersion", -2) != expected_version ||
                        integer(&room, "playedCount", -1) != expected_played ||
                        text(&room, "id") != text(&payload, "expectedRoomId") ||
                        text(&room, "gameToken") != text(&payload, "expectedGameToken")
                    {
                        return Ok(error("NO_TURN"));
                    }
                }
                let old_combo = combo_from_value(room.get("currentCombo").unwrap_or(&Value::Null));
                let last_player = text(&room, "lastPlayerUid");
                if old_combo.is_some() && last_player != uid {
                    let passed = pass_room(&mut room, &uid);
                    if passed.get("code").and_then(Value::as_str) == Some("MUST_PLAY_HIGHEST_CARD") {
                        let mut hand = cards_from_value(&Value::Array(hand_for(&room, &uid).cloned().unwrap_or_default()));
                        hand = super::sam_sort_hand_inner(hand);
                        if let Some(highest) = hand.last().cloned() {
                            let mut result = play_room(&mut room, &uid, vec![highest], now_value(&payload));
                            if let Some(object) = result.as_object_mut() {
                                object.insert("timedOut".to_string(), json!(true));
                                object.insert("action".to_string(), json!("play"));
                                object.insert("forcedByBaoOne".to_string(), json!(true));
                            }
                            self.save_room(room);
                            return Ok(result);
                        }
                    }
                    if passed.get("ok").and_then(Value::as_bool) == Some(true) {
                        self.save_room(room);
                    }
                    let mut result = passed;
                    if let Some(object) = result.as_object_mut() {
                        object.insert("timedOut".to_string(), json!(true));
                        object.insert("action".to_string(), json!("pass"));
                    }
                    return Ok(result);
                }
                let hand = super::sam_sort_hand_inner(cards_from_value(&Value::Array(
                    hand_for(&room, &uid).cloned().unwrap_or_default()
                )));
                let Some(first) = hand.first().cloned() else { return Ok(error("NO_CARD")); };
                let mut result = play_room(&mut room, &uid, vec![first], now_value(&payload));
                if result.get("ok").and_then(Value::as_bool) == Some(true) {
                    self.save_room(room);
                }
                if let Some(object) = result.as_object_mut() {
                    object.insert("timedOut".to_string(), json!(true));
                    object.insert("action".to_string(), json!("play"));
                }
                Ok(result)
            }
            "leave" => {
                let Some(mut room) = self.rooms_by_thread.get(&thread_id).cloned() else {
                    return Ok(error("NO_GAME"));
                };
                let actor = text(&payload, "uid");
                if text(&room, "status") == "finished" { return Ok(error("NO_GAME")); }
                let players = array(&room, "players");
                if !players.iter().any(|player| player_uid(player) == actor) {
                    return Ok(error("NOT_PLAYER"));
                }
                if text(&room, "status") == "waiting" {
                    if text(&room, "ownerId") != actor {
                        let remaining: Vec<Value> = players.into_iter()
                            .filter(|player| player_uid(player) != actor).collect();
                        room["players"] = json!(remaining);
                        self.save_room(room.clone());
                        return Ok(success_room(&room, json!({ "ok": true })));
                    }
                    room["status"] = json!("cancelled");
                    self.save_room(room.clone());
                    return Ok(success_room(&room, json!({ "ok": true, "cancelled": true })));
                }

                let mut passed = passed_set(&room);
                passed.remove(&actor);
                set_string_array(&mut room, "passed", passed.iter().cloned().collect());
                let was_leader = text(&room, "lastPlayerUid") == actor;
                let was_turn = text(&room, "turnUid") == actor;
                let finished = finish_order(&room);
                let remaining: Vec<String> = players.iter().map(player_uid)
                    .filter(|uid| uid != &actor && !finished.iter().any(|done| done == uid))
                    .collect();
                if remaining.len() == 1 {
                    let completed = finish_room(&room, &remaining[0], "forfeit", now_value(&payload));
                    room = completed["room"].clone();
                    self.previous_winners.insert(thread_id.clone(), remaining[0].clone());
                } else {
                    let mut next_finish = finished;
                    next_finish.push(actor.clone());
                    set_string_array(&mut room, "finishOrder", next_finish.clone());
                    if was_leader {
                        room["currentCombo"] = Value::Null;
                        room["lastPlay"] = Value::Null;
                        room["lastPlayerUid"] = Value::Null;
                        room["activeChopChain"] = Value::Null;
                        set_string_array(&mut room, "passed", Vec::new());
                        room["turnUid"] = next_player(&room, &actor).map(Value::String).unwrap_or(Value::Null);
                    } else if !room.get("currentCombo").unwrap_or(&Value::Null).is_null()
                        && !text(&room, "lastPlayerUid").is_empty()
                    {
                        let active_count = players.iter().filter(|player| {
                            let uid = player_uid(player);
                            !next_finish.iter().any(|done| done == &uid)
                        }).count();
                        let required = active_count.saturating_sub(1);
                        if passed_set(&room).len() >= required {
                            let leader = text(&room, "lastPlayerUid");
                            room["currentCombo"] = Value::Null;
                            room["lastPlay"] = Value::Null;
                            room["activeChopChain"] = Value::Null;
                            set_string_array(&mut room, "passed", Vec::new());
                            room["turnUid"] = if next_finish.iter().any(|done| done == &leader) {
                                next_player(&room, &actor).map(Value::String).unwrap_or(Value::Null)
                            } else { json!(leader) };
                        } else if was_turn {
                            room["turnUid"] = next_player(&room, &actor).map(Value::String).unwrap_or(Value::Null);
                        }
                    } else if was_turn {
                        room["turnUid"] = next_player(&room, &actor).map(Value::String).unwrap_or(Value::Null);
                    }
                    if text(&room, "samStatus") == "called" && text(&room, "samCallerUid") == actor {
                        room["samStatus"] = json!("failed");
                    }
                }
                self.save_room(room.clone());
                Ok(success_room(&room, json!({
                    "ok": true, "forfeited": true
                })))
            }
            "stop" => {
                let Some(mut room) = self.rooms_by_thread.get(&thread_id).cloned() else {
                    return Ok(error("NO_ROOM"));
                };
                if text(&room, "ownerId") != text(&payload, "uid") { return Ok(error("NOT_OWNER")); }
                room["status"] = json!("cancelled");
                self.save_room(room.clone());
                Ok(success_room(&room, json!({ "ok": true })))
            }
            "finish" => {
                let Some(mut room) = self.rooms_by_thread.get(&thread_id).cloned() else {
                    return Ok(error("NO_ROOM"));
                };
                let results = self.do_finish(&mut room, &text(&payload, "winnerUid"), &text(&payload, "reason"), now_value(&payload));
                self.save_room(room.clone());
                Ok(success_room(&room, json!({ "ok": true, "results": results })))
            }
            "calculate_settlement" => {
                let room = payload.get("room").cloned().unwrap_or(Value::Null);
                Ok(super::sam_settlement::calculate_settlement(&room, now_value(&payload)))
            }
            "get" => Ok(self.rooms_by_thread.get(&thread_id).cloned().unwrap_or(Value::Null)),
            "get_by_code" => {
                let code = text(&payload, "code");
                let owner = self.threads_by_code.get(&code).cloned();
                Ok(owner.and_then(|thread| self.rooms_by_thread.get(&thread).cloned()).unwrap_or(Value::Null))
            }
            "is_busy" => Ok(json!(self.rooms_by_thread.get(&thread_id).is_some_and(room_is_busy))),
            "snapshot" => Ok(room_snapshot(self.rooms_by_thread.get(&thread_id).unwrap_or(&Value::Null))),
            "serialize" => Ok(self.rooms_by_thread.get(&thread_id).cloned().unwrap_or(Value::Null)),
            "replace" => {
                let Some(room) = payload.get("room").cloned() else {
                    return Err("Sâm room replace is missing a room".to_string());
                };
                let key = text(&room, "threadId");
                let code = text(&room, "id");
                if key.is_empty() || key != thread_id || !valid_room_code(&code) {
                    return Err("Sâm room replace has an invalid identity".to_string());
                }
                if let Some(owner) = self.threads_by_code.get(&code) {
                    if owner != &thread_id { return Err("Sâm room code collision during replace".to_string()); }
                }
                if let Some(old) = self.rooms_by_thread.get(&thread_id) {
                    let old_code = text(old, "id");
                    if old_code != code { self.threads_by_code.remove(&old_code); }
                }
                self.save_room(room.clone());
                Ok(json!({ "ok": true, "room": room }))
            }
            "restore" => {
                let Some(mut room) = payload.get("room").cloned() else { return Ok(Value::Null); };
                let key = text(&room, "threadId");
                let code = text(&room, "id");
                let status = text(&room, "status");
                let players = array(&room, "players");
                if key.is_empty() || !valid_room_code(&code) || players.is_empty() || players.len() > 4
                    || !["waiting", "playing", "finished", "cancelled"].contains(&status.as_str())
                {
                    return Ok(Value::Null);
                }
                let player_ids: Vec<String> = players.iter().map(player_uid).collect();
                let unique: HashSet<String> = player_ids.iter().cloned().collect();
                if unique.len() != players.len() || player_ids.iter().any(String::is_empty)
                    || !unique.contains(&text(&room, "ownerId"))
                {
                    return Ok(Value::Null);
                }
                if status == "playing" {
                    let hands_valid = room.get("hands").is_some_and(Value::is_object)
                        && player_ids.iter().all(|uid| hand_for(&room, uid).is_some())
                        && unique.contains(&text(&room, "turnUid"));
                    if !hands_valid { return Ok(Value::Null); }
                }
                if let Some(existing) = self.rooms_by_thread.get(&key) {
                    if text(existing, "id") != code { self.threads_by_code.remove(&text(existing, "id")); }
                }
                if let Some(owner) = self.threads_by_code.get(&code) {
                    if owner != &key { return Ok(Value::Null); }
                }
                room["players"] = json!(players.iter().map(make_player).collect::<Vec<_>>());
                if !room.get("_turnVersion").is_some_and(Value::is_number) {
                    room["_turnVersion"] = json!(0);
                }
                if !room.get("passed").is_some_and(Value::is_array) { room["passed"] = json!([]); }
                if !room.get("finishOrder").is_some_and(Value::is_array) { room["finishOrder"] = json!([]); }
                if !room.get("chopEvents").is_some_and(Value::is_array) { room["chopEvents"] = json!([]); }
                if !room.get("baoOneViolations").is_some_and(Value::is_array) { room["baoOneViolations"] = json!([]); }
                if !room.get("playedByUid").is_some_and(Value::is_object) { room["playedByUid"] = json!({}); }
                if !room.get("gameToken").is_some_and(Value::is_string) {
                    room["gameToken"] = json!(if text(&room, "lockTransactionId").is_empty() { code.clone() } else { text(&room, "lockTransactionId") });
                }
                if status == "finished" {
                    let winner = {
                        let direct = text(&room, "winnerUid");
                        if direct.is_empty() {
                            text(room.get("settlement").unwrap_or(&Value::Null), "winnerUid")
                        } else {
                            direct
                        }
                    };
                    if !winner.is_empty() {
                        self.previous_winners.insert(key.clone(), winner);
                    }
                }
                self.threads_by_code.insert(code, key.clone());
                self.rooms_by_thread.insert(key, room.clone());
                Ok(room)
            }
            "remove" => Ok(json!(self.remove_room(&thread_id))),
            "clear" => {
                let count = self.rooms_by_thread.len();
                self.rooms_by_thread.clear();
                self.threads_by_code.clear();
                Ok(json!(count))
            }
            "list" => Ok(Value::Array(self.rooms_by_thread.values().cloned().collect())),
            _ => Err(format!("unknown Rust Sâm service operation: {operation}"))
        }
    }

    fn remove_room(&mut self, thread_id: &str) -> bool {
        if let Some(room) = self.rooms_by_thread.remove(thread_id) {
            self.threads_by_code.remove(&text(&room, "id"));
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(rank: f64, suit: &str) -> Value {
        json!({ "rank": rank, "suit": suit, "id": format!("{}{}", rank as u32, suit) })
    }

    fn create_room(store: &mut SamServiceStore, thread: &str, id: &str) -> Value {
        store.execute("create", json!({
            "threadId": thread,
            "id": id,
            "gameToken": format!("token-{thread}"),
            "owner": { "uid":"p1", "name":"Player 1" },
            "now": 1_000
        })).unwrap()
    }

    fn hands() -> Value {
        json!({
            "p1": [
                card(3.0,"b"), card(6.0,"r"), card(7.0,"b"), card(8.0,"r"), card(9.0,"b"),
                card(10.0,"r"), card(11.0,"b"), card(12.0,"r"), card(13.0,"b"), card(14.0,"r")
            ],
            "p2": [
                card(4.0,"r"), card(5.0,"b"), card(7.0,"r"), card(8.0,"b"), card(9.0,"r"),
                card(10.0,"b"), card(11.0,"r"), card(12.0,"b"), card(13.0,"r"), card(14.0,"b")
            ]
        })
    }

    fn start_room(store: &mut SamServiceStore, thread: &str, id: &str) -> Value {
        create_room(store, thread, id);
        store.execute("join", json!({
            "threadId":thread,"code":id,"player":{"uid":"p2","name":"Player 2"}
        })).unwrap();
        store.execute("start", json!({
            "threadId":thread,"uid":"p1","hands":hands(),"firstPlayerId":"p1","now":2_000
        })).unwrap()
    }

    #[test]
    fn deal_and_start_performs_dealing_and_white_hand_resolution_in_rust() {
        let mut store = SamServiceStore::default();
        create_room(&mut store, "sam-deal-and-start", "12340");
        store.execute("join", json!({
            "threadId":"sam-deal-and-start",
            "code":"12340",
            "player":{"uid":"p2","name":"Player 2"}
        })).unwrap();

        let samples: Vec<f64> = (0..52)
            .map(|index| {
                let value = ((index as u64 * 1_664_525 + 1_013_904_223) % 4_294_967_296_u64) as f64;
                value / 4_294_967_296.0
            })
            .collect();
        let result = store.execute("deal_and_start", json!({
            "threadId":"sam-deal-and-start",
            "uid":"p1",
            "randomValues":samples,
            "now":2_000
        })).unwrap();

        assert_eq!(result["ok"], true);
        let state = store.execute("get", json!({"threadId":"sam-deal-and-start"})).unwrap();
        let hands = state["hands"].as_object().unwrap();
        assert_eq!(hands.len(), 2);
        let mut ids = HashSet::new();
        for uid in ["p1", "p2"] {
            let hand = hands.get(uid).unwrap().as_array().unwrap();
            assert_eq!(hand.len(), 10);
            for dealt_card in hand {
                assert!(ids.insert(text(dealt_card, "id")));
            }
        }
        assert_eq!(ids.len(), 20);
        assert!(["p1", "p2"].contains(&text(&state, "firstPlayerUid").as_str()));
        assert!(["playing", "finished"].contains(&text(&state, "status").as_str()));
        if text(&state, "status") == "finished" {
            assert!(!state["whiteHand"].is_null());
        }
    }

    #[test]
    fn deal_and_start_rejects_non_owner_and_insufficient_lobbies_without_mutating_state() {
        let mut store = SamServiceStore::default();
        create_room(&mut store, "sam-deal-guard", "12341");
        assert_eq!(store.execute("deal_and_start", json!({
            "threadId":"sam-deal-guard","uid":"stranger"
        })).unwrap()["code"], "NOT_OWNER");
        assert_eq!(store.execute("deal_and_start", json!({
            "threadId":"sam-deal-guard","uid":"p1"
        })).unwrap()["code"], "NEED_TWO_PLAYERS");
        assert_eq!(
            store.execute("get", json!({"threadId":"sam-deal-guard"})).unwrap()["status"],
            "waiting"
        );
    }

    #[test]
    fn turn_timeout_ticket_rejects_early_and_replaced_callbacks() {
        let mut store = SamServiceStore::default();
        start_room(&mut store, "sam-timeout-ticket", "12346");

        let first = store.execute("schedule_turn_timeout", json!({
            "threadId":"sam-timeout-ticket",
            "now":10_000,
            "timeoutMs":60_000
        })).unwrap();
        assert_eq!(first["deadlineAt"], 70_000);
        let early = store.execute("validate_turn_timeout", json!({
            "threadId":"sam-timeout-ticket",
            "expectedTurnUid":first["expectedTurnUid"],
            "expectedRoomId":first["expectedRoomId"],
            "expectedGameToken":first["expectedGameToken"],
            "expectedTurnVersion":first["expectedTurnVersion"],
            "expectedPlayedCount":first["expectedPlayedCount"],
            "expectedDeadlineAt":first["deadlineAt"],
            "expectedTimeoutToken":first["timeoutToken"],
            "now":69_999
        })).unwrap();
        assert!(early.is_null());

        let second = store.execute("schedule_turn_timeout", json!({
            "threadId":"sam-timeout-ticket",
            "now":20_000,
            "timeoutMs":60_000
        })).unwrap();
        assert_ne!(first["timeoutToken"], second["timeoutToken"]);
        let stale = store.execute("validate_turn_timeout", json!({
            "threadId":"sam-timeout-ticket",
            "expectedTurnUid":first["expectedTurnUid"],
            "expectedRoomId":first["expectedRoomId"],
            "expectedGameToken":first["expectedGameToken"],
            "expectedTurnVersion":first["expectedTurnVersion"],
            "expectedPlayedCount":first["expectedPlayedCount"],
            "expectedDeadlineAt":first["deadlineAt"],
            "expectedTimeoutToken":first["timeoutToken"],
            "now":70_000
        })).unwrap();
        assert!(stale.is_null());

        let valid = store.execute("validate_turn_timeout", json!({
            "threadId":"sam-timeout-ticket",
            "expectedTurnUid":second["expectedTurnUid"],
            "expectedRoomId":second["expectedRoomId"],
            "expectedGameToken":second["expectedGameToken"],
            "expectedTurnVersion":second["expectedTurnVersion"],
            "expectedPlayedCount":second["expectedPlayedCount"],
            "expectedDeadlineAt":second["deadlineAt"],
            "expectedTimeoutToken":second["timeoutToken"],
            "now":80_000
        })).unwrap();
        assert_eq!(valid["status"], "playing");
    }

    #[test]
    fn lobby_timeout_ticket_rejects_early_and_replaced_callbacks() {
        let mut store = SamServiceStore::default();
        create_room(&mut store, "sam-lobby-timeout-ticket", "12347");

        let first = store.execute("schedule_lobby_timeout", json!({
            "threadId":"sam-lobby-timeout-ticket",
            "now":10_000,
            "timeoutMs":60_000
        })).unwrap();
        assert_eq!(first["deadlineAt"], 70_000);
        let early = store.execute("validate_lobby_timeout", json!({
            "threadId":"sam-lobby-timeout-ticket",
            "expectedRoomId":first["expectedRoomId"],
            "expectedGameToken":first["expectedGameToken"],
            "expectedCreatedAt":first["expectedCreatedAt"],
            "expectedDeadlineAt":first["deadlineAt"],
            "expectedTimeoutToken":first["timeoutToken"],
            "now":69_999
        })).unwrap();
        assert!(early.is_null());

        let second = store.execute("schedule_lobby_timeout", json!({
            "threadId":"sam-lobby-timeout-ticket",
            "now":20_000,
            "timeoutMs":60_000
        })).unwrap();
        assert_ne!(first["timeoutToken"], second["timeoutToken"]);
        let stale = store.execute("validate_lobby_timeout", json!({
            "threadId":"sam-lobby-timeout-ticket",
            "expectedRoomId":first["expectedRoomId"],
            "expectedGameToken":first["expectedGameToken"],
            "expectedCreatedAt":first["expectedCreatedAt"],
            "expectedDeadlineAt":first["deadlineAt"],
            "expectedTimeoutToken":first["timeoutToken"],
            "now":70_000
        })).unwrap();
        assert!(stale.is_null());

        let valid = store.execute("validate_lobby_timeout", json!({
            "threadId":"sam-lobby-timeout-ticket",
            "expectedRoomId":second["expectedRoomId"],
            "expectedGameToken":second["expectedGameToken"],
            "expectedCreatedAt":second["expectedCreatedAt"],
            "expectedDeadlineAt":second["deadlineAt"],
            "expectedTimeoutToken":second["timeoutToken"],
            "now":80_000
        })).unwrap();
        assert_eq!(valid["status"], "waiting");
    }

    #[test]
    fn turn_timeout_version_rejects_an_old_turn_after_turn_returns_to_same_player() {
        let mut store = SamServiceStore::default();
        start_room(&mut store, "sam-timeout-version", "12345");
        let room = store.execute("get", json!({"threadId":"sam-timeout-version"})).unwrap();
        let uid = text(&room, "turnUid");
        let old_version = integer(&room, "_turnVersion", -1);
        let played_count = integer(&room, "playedCount", -1);
        assert!(old_version >= 0);

        let old_snapshot = json!({
            "threadId": "sam-timeout-version",
            "expectedTurnUid": uid,
            "expectedRoomId": "12345",
            "expectedGameToken": "token-sam-timeout-version",
            "expectedTurnVersion": old_version,
            "expectedPlayedCount": played_count
        });
        assert!(!store.execute("validate_turn_timeout", old_snapshot.clone()).unwrap().is_null());

        let mut changed = store.execute("get", json!({"threadId":"sam-timeout-version"})).unwrap();
        changed["turnUid"] = json!("p2");
        store.execute("replace", json!({"threadId":"sam-timeout-version","room":changed})).unwrap();
        let mut returned = store.execute("get", json!({"threadId":"sam-timeout-version"})).unwrap();
        returned["turnUid"] = json!(uid);
        store.execute("replace", json!({"threadId":"sam-timeout-version","room":returned})).unwrap();

        let current = store.execute("get", json!({"threadId":"sam-timeout-version"})).unwrap();
        assert_eq!(text(&current, "turnUid"), uid);
        assert_eq!(integer(&current, "playedCount", -1), played_count);
        assert!(integer(&current, "_turnVersion", -1) > old_version);
        assert!(store.execute("validate_turn_timeout", old_snapshot.clone()).unwrap().is_null());

        let stale_action = store.execute("timeout_turn", json!({
            "threadId": "sam-timeout-version",
            "uid": uid,
            "now": 3_000,
            "expectedRoomId": "12345",
            "expectedGameToken": "token-sam-timeout-version",
            "expectedTurnVersion": old_version,
            "expectedPlayedCount": played_count
        })).unwrap();
        assert_eq!(stale_action["code"], "NO_TURN");
    }

    #[test]
    fn lobby_timeout_rejects_a_recreated_room_even_when_the_room_code_is_reused() {
        let mut store = SamServiceStore::default();
        create_room(&mut store, "sam-lobby-generation", "12345");
        let old = store.execute("get", json!({"threadId":"sam-lobby-generation"})).unwrap();
        let old_snapshot = json!({
            "threadId": "sam-lobby-generation",
            "expectedRoomId": "12345",
            "expectedGameToken": text(&old, "gameToken"),
            "expectedCreatedAt": integer(&old, "createdAt", 0)
        });
        assert!(!store.execute("validate_lobby_timeout", old_snapshot.clone()).unwrap().is_null());

        store.execute("remove", json!({"threadId":"sam-lobby-generation"})).unwrap();
        store.execute("create", json!({
            "threadId":"sam-lobby-generation",
            "id":"12345",
            "gameToken":"fresh-room-token",
            "owner":{"uid":"p1","name":"Player 1"},
            "now":2_000
        })).unwrap();

        assert!(store.execute("validate_lobby_timeout", old_snapshot).unwrap().is_null());
        let fresh = store.execute("get", json!({"threadId":"sam-lobby-generation"})).unwrap();
        let valid = store.execute("validate_lobby_timeout", json!({
            "threadId":"sam-lobby-generation",
            "expectedRoomId":"12345",
            "expectedGameToken":"fresh-room-token",
            "expectedCreatedAt":2_000
        })).unwrap();
        assert_eq!(valid["gameToken"], fresh["gameToken"]);
    }

    #[test]
    fn creates_unique_room_codes_and_uuid_tokens_inside_rust() {
        let mut store = SamServiceStore::default();
        let mut codes = HashSet::new();
        let mut tokens = HashSet::new();
        for index in 0..32 {
            let thread_id = format!("sam-generated-{index}");
            let result = store.execute("create", json!({
                "threadId": thread_id,
                "owner": {"uid": format!("owner-{index}"), "name": "Owner"},
                "now": 1_000_i64 + index as i64
            })).unwrap();
            assert_eq!(result["ok"], true);
            let room = &result["state"];
            let code = text(room, "id");
            let token = text(room, "gameToken");
            assert!(valid_room_code(&code));
            assert!(codes.insert(code));
            assert_eq!(token.len(), 36);
            assert_eq!(&token[8..9], "-");
            assert_eq!(&token[13..14], "-");
            assert_eq!(&token[18..19], "-");
            assert_eq!(&token[23..24], "-");
            assert_eq!(&token[14..15], "4");
            assert!(matches!(&token[19..20], "8" | "9" | "a" | "b"));
            assert!(tokens.insert(token));
        }
    }

    #[test]
    fn creates_joins_isolates_and_restores_room_metadata() {
        let mut store = SamServiceStore::default();
        let created = create_room(&mut store, "g1", "12345");
        assert_eq!(created["ok"], true);
        assert_eq!(created["state"]["status"], "waiting");
        let joined = store.execute("join", json!({
            "threadId":"g1","code":"12345","player":{"uid":"p2","name":"Player 2"}
        })).unwrap();
        assert_eq!(joined["ok"], true);
        assert_eq!(joined["state"]["players"].as_array().unwrap().len(), 2);
        assert_eq!(store.execute("is_busy", json!({"threadId":"g1"})).unwrap(), true);
        let mut room = store.execute("get", json!({"threadId":"g1"})).unwrap();
        room["reservePerPlayer"] = json!(25000);
        room["lockPending"] = json!({"p1":{"amount":25000,"transactionId":"x"}});
        store.execute("replace", json!({"threadId":"g1","room":room})).unwrap();
        let saved = store.execute("serialize", json!({"threadId":"g1"})).unwrap();
        store.execute("remove", json!({"threadId":"g1"})).unwrap();
        let restored = store.execute("restore", json!({"threadId":"g1","room":saved})).unwrap();
        assert_eq!(restored["reservePerPlayer"], 25000);
        assert_eq!(restored["lockPending"]["p1"]["transactionId"], "x");
        assert_eq!(store.execute("get_by_code", json!({"code":"12345"})).unwrap()["threadId"], "g1");
    }

    #[test]
    fn restoring_finished_room_rehydrates_previous_winner_for_the_next_round() {
        let mut original = SamServiceStore::default();
        start_room(&mut original, "sam-restore-winner", "12350");
        let mut room = original.execute("get", json!({
            "threadId":"sam-restore-winner"
        })).unwrap();
        room["hands"] = json!({
            "p1": [],
            "p2": [card(15.0, "b"), card(3.0, "b")]
        });
        room["playedByUid"] = json!({ "p2": 1 });
        room["stake"] = json!(10);
        original.execute("replace", json!({
            "threadId":"sam-restore-winner", "room":room
        })).unwrap();
        let finished = original.execute("finish", json!({
            "threadId":"sam-restore-winner",
            "winnerUid":"p1",
            "reason":"normal",
            "now":9_000
        })).unwrap();
        assert_eq!(finished["room"]["status"], "finished");

        // Simulate a process restart: new Rust store receives only the persisted room.
        let saved = original.execute("serialize", json!({
            "threadId":"sam-restore-winner"
        })).unwrap();
        let mut restarted = SamServiceStore::default();
        let restored = restarted.execute("restore", json!({
            "threadId":"sam-restore-winner", "room":saved
        })).unwrap();
        assert_eq!(restored["winnerUid"], "p1");

        let next = restarted.execute("create", json!({
            "threadId":"sam-restore-winner",
            "id":"12351",
            "gameToken":"next-round",
            "owner":{"uid":"p1","name":"Player 1"},
            "now":10_000
        })).unwrap();
        assert_eq!(next["state"]["previousWinnerUid"], "p1");

        restarted.execute("join", json!({
            "threadId":"sam-restore-winner",
            "code":"12351",
            "player":{"uid":"p2","name":"Player 2"}
        })).unwrap();
        let started = restarted.execute("start", json!({
            "threadId":"sam-restore-winner",
            "uid":"p1",
            "hands":hands(),
            "firstPlayerId":"p2",
            "now":11_000
        })).unwrap();
        assert_eq!(started["state"]["firstPlayerUid"], "p1");
    }

    #[test]
    fn pass_cycle_round_clear_and_bao_sam_are_rust_state_transitions() {
        let mut store = SamServiceStore::default();
        start_room(&mut store, "g2", "12346");
        let called = store.execute("call_sam", json!({"threadId":"g2","uid":"p1"})).unwrap();
        assert_eq!(called["ok"], true);
        let open = store.execute("play", json!({
            "threadId":"g2","uid":"p1","cards":[card(3.0,"b")],"now":3_000
        })).unwrap();
        assert_eq!(open["ok"], true);
        assert_eq!(open["state"]["turnUid"], "p2");
        let passed = store.execute("pass", json!({"threadId":"g2","uid":"p2"})).unwrap();
        assert_eq!(passed["ok"], true);
        assert_eq!(passed["roundCleared"], true);
        assert_eq!(passed["state"]["turnUid"], "p1");
        let after = store.execute("get", json!({"threadId":"g2"})).unwrap();
        assert_eq!(after["currentCombo"], Value::Null);
        assert_eq!(after["passed"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn rejects_cancel_pending_and_preserves_bao_one_penalty_state() {
        let mut store = SamServiceStore::default();
        start_room(&mut store, "g3", "12347");
        let mut room = store.execute("get", json!({"threadId":"g3"})).unwrap();
        room["hands"] = json!({
            "p1":[card(4.0,"b"),card(9.0,"b")],
            "p2":[card(7.0,"b")]
        });
        room["turnUid"] = json!("p1");
        room["playedByUid"] = json!({"p1":1});
        room["stake"] = json!(100);
        room["cancelPending"] = json!(true);
        store.execute("replace", json!({"threadId":"g3","room":room})).unwrap();
        let rejected = store.execute("play", json!({
            "threadId":"g3","uid":"p1","cards":[card(4.0,"b")],"now":5_000
        })).unwrap();
        assert_eq!(rejected["code"], "CANCEL_PENDING");

        let mut room = store.execute("get", json!({"threadId":"g3"})).unwrap();
        room["cancelPending"] = json!(false);
        store.execute("replace", json!({"threadId":"g3","room":room})).unwrap();
        let played = store.execute("play", json!({
            "threadId":"g3","uid":"p1","cards":[card(4.0,"b")],"now":6_000
        })).unwrap();
        assert_eq!(played["ok"], true);
        assert_eq!(played["state"]["baoOneViolations"][0]["amount"], 300);
    }

    #[test]
    fn finish_runs_rust_settlement_and_tracks_previous_winner() {
        let mut store = SamServiceStore::default();
        start_room(&mut store, "g4", "12348");
        let mut room = store.execute("get", json!({"threadId":"g4"})).unwrap();
        room["hands"] = json!({"p1": [], "p2":[card(15.0,"b"),card(3.0,"b")]});
        room["playedByUid"] = json!({"p2":1});
        room["stake"] = json!(10);
        room["winnerUid"] = json!("p1");
        store.execute("replace", json!({"threadId":"g4","room":room})).unwrap();
        let result = store.execute("finish", json!({
            "threadId":"g4","winnerUid":"p1","reason":"normal","now":9_000
        })).unwrap();
        assert_eq!(result["room"]["status"], "finished");
        assert_eq!(result["room"]["settlement"]["transfers"][0]["amount"], 160);
        let next = store.execute("create", json!({
            "threadId":"g4","id":"12349","gameToken":"new","owner":{"uid":"p1"},"now":10_000
        })).unwrap();
        assert_eq!(next["state"]["previousWinnerUid"], "p1");
    }
}
