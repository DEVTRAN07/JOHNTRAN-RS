use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

fn tlmn_deal_random_values(payload: &Value, count: usize) -> Result<Vec<f64>, String> {
    if let Some(values) = payload.get("randomValues").and_then(Value::as_array) {
        return Ok((0..count).map(|index| {
            values.get(index)
                .and_then(|value| value.as_f64().or_else(|| value.as_i64().map(|number| number as f64)))
                .filter(|number| number.is_finite())
                .unwrap_or(0.0)
        }).collect());
    }

    let mut samples = Vec::with_capacity(count);
    for _ in 0..count {
        let mut bytes = [0_u8; 8];
        getrandom::getrandom(&mut bytes)
            .map_err(|error| format!("không thể tạo bộ bài Tiến Lên an toàn: {error}"))?;
        let value = u64::from_ne_bytes(bytes) >> 11;
        samples.push(value as f64 / 9_007_199_254_740_992.0);
    }
    Ok(samples)
}

fn tlmn_practice_deal_cards_inner(
    player_ids: &[String],
    winner_uid: &str,
    random_values: &[f64],
) -> Result<Value, String> {
    if player_ids.len() < 2 || player_ids.len() > 4 ||
        !player_ids.iter().any(|uid| uid == winner_uid) {
        return Err("bàn practice Tiến Lên không hợp lệ".to_string());
    }

    let deck = super::tlmn_create_deck_inner();
    let three_spades = deck.iter()
        .find(|card| card.id == "3b")
        .cloned()
        .ok_or_else(|| "không tìm thấy 3 bích trong bộ bài".to_string())?;
    let mut practice_hand = vec![three_spades];

    // Match the historic practice hand: 3 twos, 3 aces, 2 kings,
    // 2 queens and 2 jacks, taking the highest suits for each rank.
    for (rank, count) in [(15.0, 3usize), (14.0, 3), (13.0, 2), (12.0, 2), (11.0, 2)] {
        let cards = super::tlmn_sort_hand_inner(
            deck.iter().filter(|card| card.rank == rank).cloned().collect()
        );
        if cards.len() < count {
            return Err("bộ bài practice thiếu lá".to_string());
        }
        practice_hand.extend(cards.into_iter().skip(4usize.saturating_sub(count)));
    }
    let practice_hand = super::tlmn_sort_hand_inner(practice_hand);
    if practice_hand.len() != 13 {
        return Err("tay bài practice không đủ 13 lá".to_string());
    }
    let used_ids: HashSet<String> = practice_hand.iter().map(|card| card.id.clone()).collect();

    // The legacy JS path shuffled a fresh deck after the initial random deal;
    // those 51 samples start at offset 52 to preserve deterministic injection.
    let shuffled = super::tlmn_shuffle_deck_with_samples(
        super::tlmn_create_deck_inner(),
        random_values.get(52..103).unwrap_or(&[])
    );
    let mut remaining: Vec<super::SamCard> = shuffled.into_iter()
        .filter(|card| !used_ids.contains(&card.id))
        .collect();

    let opponents: Vec<String> = player_ids.iter()
        .filter(|uid| uid.as_str() != winner_uid)
        .cloned()
        .collect();
    let opponent_deal_count = opponents.len() * 13;
    if remaining.len() < opponent_deal_count {
        return Err("không đủ bài cho các đối thủ practice".to_string());
    }
    let deck_left = remaining.split_off(opponent_deal_count);
    let mut opponent_hands: Vec<Vec<super::SamCard>> =
        (0..opponents.len()).map(|_| Vec::with_capacity(13)).collect();
    for (index, card) in remaining.into_iter().enumerate() {
        opponent_hands[index % opponents.len()].push(card);
    }

    let mut hands = serde_json::Map::new();
    hands.insert(winner_uid.to_string(), super::sam_cards_to_value(&practice_hand));
    for (uid, hand) in opponents.iter().zip(opponent_hands.into_iter()) {
        let sorted = super::tlmn_sort_hand_inner(hand);
        hands.insert(uid.clone(), super::sam_cards_to_value(&sorted));
    }

    Ok(json!({
        "hands": Value::Object(hands),
        "firstPlayerId": winner_uid,
        "remainingDeck": super::sam_cards_to_value(&deck_left)
    }))
}

#[derive(Default)]
pub struct TlmnServiceStore {
    rooms_by_group: HashMap<String, Value>,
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

fn boolean(value: &Value, key: &str) -> bool {
    match value.get(key) {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().unwrap_or(0.0) != 0.0,
        Some(Value::String(string)) => !string.is_empty(),
        Some(_) => true,
    }
}

fn list(value: &Value, key: &str) -> Vec<Value> {
    value.get(key).and_then(Value::as_array).cloned().unwrap_or_default()
}

fn valid_code(code: &str) -> bool {
    code.len() == 5 && code.bytes().all(|byte| byte.is_ascii_digit())
}

fn generate_game_token() -> Result<String, String> {
    let mut bytes = [0_u8; 16];
    getrandom::getrandom(&mut bytes)
        .map_err(|error| format!("không thể tạo mã phiên Tiến Lên: {error}"))?;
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

fn clean_name(value: &Value, fallback: &str) -> String {
    let raw = value.as_str().unwrap_or(fallback);
    raw.chars()
        .map(|character| if matches!(character, '\r' | '\n' | '\t') { ' ' } else { character })
        .take(40)
        .collect()
}

fn player_from_value(value: &Value) -> Value {
    json!({
        "uid": text(value, "uid"),
        "name": clean_name(value.get("name").unwrap_or(&Value::Null), "Người chơi"),
        "ai": boolean(value, "ai")
    })
}

fn player_uid(value: &Value) -> String {
    text(value, "uid")
}

fn room_busy(room: &Value) -> bool {
    text(room, "status") != "finished"
}

fn room_snapshot(room: &Value) -> Value {
    if room.is_null() { return Value::Null; }
    let players = list(room, "players");
    let hands = room.get("hands");
    let status = text(room, "status");
    let finish_order = list(room, "finishOrder");
    let display: Vec<Value> = players.iter().map(|player| {
        let uid = player_uid(player);
        let hand_count = hands.and_then(|all| all.get(&uid)).and_then(Value::as_array)
            .map(|hand| json!(hand.len()))
            .unwrap_or_else(|| if status == "waiting" { Value::Null } else { json!(13) });
        let place = finish_order.iter().position(|value| value.as_str() == Some(uid.as_str()))
            .map(|index| index + 1).unwrap_or(0);
        let mut result = player.clone();
        if let Some(object) = result.as_object_mut() {
            object.insert("handCount".to_string(), hand_count);
            object.insert("place".to_string(), json!(place));
        }
        result
    }).collect();

    let mut result = room.clone();
    if let Some(object) = result.as_object_mut() {
        object.insert("players".to_string(), json!(display));
        object.insert("playerCount".to_string(), json!(players.len()));
        object.insert("maxPlayers".to_string(), json!(4));
        let previous = text(room, "previousWinnerUid");
        object.insert("previousWinnerUid".to_string(),
            if previous.is_empty() { Value::Null } else { json!(previous) });
    }
    result
}

fn success_room(room: &Value, mut extra: serde_json::Map<String, Value>) -> Value {
    extra.entry("ok".to_string()).or_insert(json!(true));
    extra.insert("room".to_string(), room_snapshot(room));
    extra.insert("state".to_string(), room.clone());
    Value::Object(extra)
}

fn fail(code: &str) -> Value {
    json!({ "ok": false, "code": code })
}

fn valid_room_identity(room: &Value, expected_thread: &str) -> bool {
    let thread_id = text(room, "threadId");
    let code = text(room, "id");
    !thread_id.is_empty() && thread_id == expected_thread && valid_code(&code)
}

fn string_values(room: &Value, key: &str) -> Vec<String> {
    list(room, key).iter().filter_map(Value::as_str).map(str::to_string).collect()
}

fn set_string_values(room: &mut Value, key: &str, values: Vec<String>) {
    room[key] = Value::Array(values.into_iter().map(Value::String).collect());
}

fn next_active(room: &Value, uid: &str) -> Option<String> {
    let players = list(room, "players");
    if players.is_empty() { return None; }
    let active: HashSet<String> = string_values(room, "activeUids").into_iter().collect();
    let start = players.iter().position(|player| player_uid(player) == uid).unwrap_or(0);
    for step in 1..=players.len() {
        let candidate = &players[(start + step) % players.len()];
        let candidate_uid = player_uid(candidate);
        if active.contains(&candidate_uid) { return Some(candidate_uid); }
    }
    None
}

fn add_three_spades_block_participant(room: &mut Value, uid: &str) {
    let from = text(room, "threeSpadesAttemptUid");
    let blocked_by = text(room, "threeSpadesBlockedByUid");
    if from.is_empty() || blocked_by.is_empty() || uid.is_empty() || from == uid {
        return;
    }
    if !room.get("threeSpadesBlockEvents").is_some_and(Value::is_array) {
        room["threeSpadesBlockEvents"] = json!([]);
    }
    let already_added = list(room, "threeSpadesBlockEvents").iter().any(|event| {
        text(event, "from") == from && text(event, "to") == uid
    });
    if !already_added {
        let bet = integer(room, "bet", 5_000).max(1);
        room["threeSpadesBlockEvents"].as_array_mut()
            .expect("three-spades block events array")
            .push(json!({
                "from": from,
                "to": uid,
                "amount": 26_i64.saturating_mul(bet)
            }));
    }
}

fn pass_room(room: &mut Value, actor: &str) -> Value {
    if boolean(room, "cancelPending") { return fail("CANCEL_PENDING"); }
    if text(room, "status") != "playing" { return fail("NO_GAME"); }

    let active_uids = string_values(room, "activeUids");
    if !active_uids.iter().any(|uid| uid == actor) { return fail("NOT_PLAYER"); }
    if text(room, "turnUid") != actor {
        return json!({ "ok": false, "code": "NOT_TURN", "currentUid": room["turnUid"] });
    }

    let current_combo = room.get("currentCombo").filter(|value| !value.is_null());
    let previous_leader = text(room, "lastPlayerUid");
    if current_combo.is_none() || previous_leader.is_empty() {
        return fail("CANNOT_PASS_ON_LEAD");
    }
    if previous_leader == actor { return fail("LEADER_CANNOT_PASS"); }

    if !room.get("trickParticipants").is_some_and(Value::is_array) {
        room["trickParticipants"] = json!([]);
    }
    let participants = string_values(room, "trickParticipants");
    if !participants.iter().any(|uid| uid == actor) {
        room["trickParticipants"].as_array_mut()
            .expect("trick participants array")
            .push(json!(actor));
    }
    add_three_spades_block_participant(room, actor);

    let mut passed = string_values(room, "passed");
    if !passed.iter().any(|uid| uid == actor) {
        passed.push(actor.to_string());
    }
    let leader_still_playing = active_uids.iter().any(|uid| uid == &previous_leader);
    let required_passes = active_uids.len().saturating_sub(if leader_still_playing { 1 } else { 0 });
    set_string_values(room, "passed", passed.clone());

    if passed.len() >= required_passes {
        let finisher = text(room, "threeSpadesFinisherUid");
        let blocked_by = text(room, "threeSpadesBlockedByUid");
        if !finisher.is_empty() && blocked_by.is_empty() {
            return success_room(room, json!({
                "roundCleared": true,
                "finished": true,
                "finishThreeSpades": true
            }).as_object().cloned().unwrap_or_default());
        }

        room["currentCombo"] = Value::Null;
        room["trickParticipants"] = json!([]);
        room["trickTwoUnits"] = json!(0);
        room["chopChainUnits"] = json!(0);
        room["chopChainEventIndex"] = Value::Null;
        if !blocked_by.is_empty() {
            room["threeSpadesBlockedByUid"] = Value::Null;
            room["threeSpadesAttemptUid"] = Value::Null;
        }
        room["lastPlay"] = Value::Null;
        room["passed"] = json!([]);
        let next_turn = if active_uids.iter().any(|uid| uid == &previous_leader) {
            Some(previous_leader.clone())
        } else {
            next_active(room, &previous_leader)
        };
        room["turnUid"] = next_turn.map(Value::String).unwrap_or(Value::Null);
        return success_room(room, json!({ "roundCleared": true })
            .as_object().cloned().unwrap_or_default());
    }

    room["turnUid"] = next_active(room, actor).map(Value::String).unwrap_or(Value::Null);
    success_room(room, json!({ "roundCleared": false })
        .as_object().cloned().unwrap_or_default())
}



fn leave_room(room: &mut Value, actor: &str, now: i64) -> Value {
    let mut players = list(room, "players");
    if !players.iter().any(|player| player_uid(player) == actor) {
        return fail("NOT_PLAYER");
    }
    let status = text(room, "status");

    if status == "waiting" {
        players.retain(|player| player_uid(player) != actor);
        room["players"] = Value::Array(players.clone());
        if text(room, "ownerId") == actor {
            let next_owner = players.first();
            room["ownerId"] = next_owner
                .map(|player| Value::String(player_uid(player)))
                .unwrap_or(Value::Null);
            room["ownerName"] = next_owner
                .map(|player| json!(text(player, "name")))
                .unwrap_or_else(|| json!(""));
        }
        if players.is_empty() {
            return json!({
                "ok": true, "empty": true, "forfeited": false,
                "room": Value::Null, "state": Value::Null, "finished": false
            });
        }
        return success_room(room, json!({
            "forfeited": false, "finished": false
        }).as_object().cloned().unwrap_or_default());
    }

    if status != "playing" { return fail("NOT_PLAYING"); }

    let mut active = string_values(room, "activeUids");
    active.retain(|uid| uid != actor);
    set_string_values(room, "activeUids", active.clone());

    let mut passed = string_values(room, "passed");
    passed.retain(|uid| uid != actor);
    set_string_values(room, "passed", passed.clone());

    if !room.get("forfeitUids").is_some_and(Value::is_array) {
        room["forfeitUids"] = json!([]);
    }
    let mut forfeits = string_values(room, "forfeitUids");
    if !forfeits.iter().any(|uid| uid == actor) {
        forfeits.push(actor.to_string());
    }
    set_string_values(room, "forfeitUids", forfeits);

    if text(room, "ownerId") == actor && !active.is_empty() {
        let successor = players.iter().find(|player| {
            let uid = player_uid(player);
            active.iter().any(|active_uid| active_uid == &uid)
        });
        room["ownerId"] = successor
            .map(|player| Value::String(player_uid(player)))
            .unwrap_or(Value::Null);
        room["ownerName"] = successor
            .map(|player| json!(text(player, "name")))
            .unwrap_or_else(|| json!(""));
    }

    if active.len() <= 1 {
        let finished = finish_room(room, now);
        if let Some(object) = finished.as_object() {
            let mut result = object.clone();
            result.insert("forfeited".to_string(), json!(true));
            return Value::Object(result);
        }
        return finished;
    }

    let last_player = text(room, "lastPlayerUid");
    if last_player == actor {
        room["currentCombo"] = Value::Null;
        room["lastPlay"] = Value::Null;
        room["lastPlayerUid"] = Value::Null;
        room["passed"] = json!([]);
        room["turnUid"] = next_active(room, actor).map(Value::String).unwrap_or(Value::Null);
    } else if !room.get("currentCombo").unwrap_or(&Value::Null).is_null() {
        let leader_still_playing = active.iter().any(|uid| uid == &last_player);
        let required_passes = active.len().saturating_sub(if leader_still_playing { 1 } else { 0 });
        if passed.len() >= required_passes {
            let previous_leader = last_player.clone();
            room["currentCombo"] = Value::Null;
            room["lastPlay"] = Value::Null;
            room["passed"] = json!([]);
            room["trickTwoUnits"] = json!(0);
            room["chopChainUnits"] = json!(0);
            room["chopChainEventIndex"] = Value::Null;
            room["turnUid"] = if leader_still_playing {
                json!(previous_leader)
            } else {
                next_active(room, &previous_leader).map(Value::String).unwrap_or(Value::Null)
            };
        } else if text(room, "turnUid") == actor {
            room["turnUid"] = next_active(room, actor).map(Value::String).unwrap_or(Value::Null);
        }
    } else if text(room, "turnUid") == actor {
        room["turnUid"] = next_active(room, actor).map(Value::String).unwrap_or(Value::Null);
    }

    success_room(room, json!({
        "forfeited": true, "finished": false
    }).as_object().cloned().unwrap_or_default())
}

fn timeout_room(room: &mut Value, actor: &str) -> Value {
    if boolean(room, "cancelPending") { return fail("CANCEL_PENDING"); }
    if text(room, "status") != "playing" { return fail("NO_GAME"); }

    let pass_result = pass_room(room, actor);
    if pass_result.get("ok").and_then(Value::as_bool) == Some(true) {
        let mut result = pass_result;
        if let Some(object) = result.as_object_mut() {
            object.insert("action".to_string(), json!("pass"));
            object.insert("timedOut".to_string(), json!(true));
        }
        return result;
    }
    if pass_result.get("code").and_then(Value::as_str) != Some("CANNOT_PASS_ON_LEAD") {
        return pass_result;
    }
    if text(room, "turnUid") != actor {
        return fail("NO_GAME");
    }

    let hand = cards_from_value(
        room.get("hands").and_then(|hands| hands.get(actor)).unwrap_or(&Value::Null)
    );
    let sorted = super::tlmn_sort_hand_inner(hand);
    let Some(card) = sorted.first().cloned() else {
        return fail("NO_VALID_CARD");
    };
    let played = play_room(room, actor, vec![card]);
    if played.get("ok").and_then(Value::as_bool) != Some(true) {
        return played;
    }
    let mut result = played;
    if let Some(object) = result.as_object_mut() {
        object.insert("action".to_string(), json!("play"));
        object.insert("timedOut".to_string(), json!(true));
    }
    result
}

fn cards_from_value(value: &Value) -> Vec<super::SamCard> {
    value.as_array().map(|cards| cards.iter().filter_map(|card| {
        Some(super::SamCard {
            rank: card.get("rank")?.as_f64()?,
            suit: card.get("suit")?.as_str()?.to_string(),
            id: card.get("id")?.as_str()?.to_string()
        })
    }).collect()).unwrap_or_default()
}

fn combo_from_value(value: &Value) -> Option<super::SamCombo> {
    if value.is_null() { return None; }
    let cards = cards_from_value(value.get("cards").unwrap_or(&Value::Null));
    if cards.is_empty() { return None; }
    let top = cards.last()?;
    let combo_type = value.get("type").or_else(|| value.get("combo_type"))
        .and_then(Value::as_str)?.to_string();
    let length = value.get("length").and_then(Value::as_u64).unwrap_or(cards.len() as u64) as u32;
    let main_rank = value.get("mainRank").or_else(|| value.get("main_rank"))
        .and_then(Value::as_f64).unwrap_or(top.rank);
    let high_suit = value.get("highSuit").or_else(|| value.get("high_suit"))
        .and_then(Value::as_i64).unwrap_or_else(|| super::tlmn_suit_weight(&top.suit).unwrap_or(-1) as i64) as i32;
    Some(super::SamCombo {
        combo_type,
        card_count: cards.len() as u32,
        cards,
        length,
        main_rank,
        high_suit
    })
}

fn combo_to_value(combo: &super::SamCombo) -> Value {
    json!({
        "type": combo.combo_type,
        "cards": super::sam_cards_to_value(&combo.cards),
        "length": combo.length,
        "mainRank": combo.main_rank,
        "highSuit": combo.high_suit,
        "cardCount": combo.card_count
    })
}

fn chop_target_units(combo: Option<&super::SamCombo>) -> i64 {
    let Some(combo) = combo else { return 0; };
    if combo.combo_type == "single" && combo.main_rank == 15.0 {
        let suit = combo.cards.first().map(|card| card.suit.as_str()).unwrap_or("");
        return if suit == "b" || suit == "ch" { 3 } else { 6 };
    }
    if combo.combo_type == "pair" && combo.main_rank == 15.0 {
        let red_count = combo.cards.iter().filter(|card| card.suit == "r" || card.suit == "c").count();
        return match red_count { 0 => 6, 2 => 12, _ => 9 };
    }
    if combo.combo_type == "pairRun" && combo.length == 3 { return 9; }
    if combo.combo_type == "fourKind" { return 8; }
    if combo.combo_type == "pairRun" && combo.length >= 4 { return 12; }
    0
}

fn play_room(room: &mut Value, actor: &str, selected_cards: Vec<super::SamCard>) -> Value {
    if boolean(room, "cancelPending") { return fail("CANCEL_PENDING"); }
    if text(room, "status") != "playing" { return fail("NO_GAME"); }
    let active_uids = string_values(room, "activeUids");
    if !active_uids.iter().any(|uid| uid == actor) { return fail("NOT_PLAYER"); }
    if text(room, "turnUid") != actor {
        return json!({ "ok": false, "code": "NOT_TURN", "currentUid": room["turnUid"] });
    }

    let hand = cards_from_value(room.get("hands").and_then(|hands| hands.get(actor)).unwrap_or(&Value::Null));
    let current_combo = combo_from_value(room.get("currentCombo").unwrap_or(&Value::Null));
    let validation = super::tlmn_validate_play_inner(hand.clone(), selected_cards, current_combo.clone(), false);
    let Some(combo) = validation.combo.clone() else {
        return json!({
            "ok": false,
            "code": validation.code.unwrap_or_else(|| "INVALID_COMBINATION".to_string())
        });
    };

    let was_passed = string_values(room, "passed").iter().any(|uid| uid == actor);
    if was_passed && !(combo.combo_type == "pairRun" && combo.length >= 4) {
        return fail("ALREADY_PASSED");
    }
    if !validation.ok {
        return json!({
            "ok": false,
            "code": validation.code.unwrap_or_else(|| "INVALID_PLAY".to_string()),
            "combo": combo_to_value(&combo)
        });
    }

    let previous_combo = current_combo;
    let previous_leader = text(room, "lastPlayerUid");
    let previous_leader_hand = cards_from_value(
        room.get("hands").and_then(|hands| hands.get(&previous_leader)).unwrap_or(&Value::Null)
    );
    let three_spades_thoi_uid = if previous_combo.is_some() && !previous_leader.is_empty()
        && previous_leader != actor
        && previous_leader_hand.len() == 1
        && previous_leader_hand[0].id == "3b"
    {
        Some(previous_leader.clone())
    } else { None };

    if previous_combo.is_none() {
        room["trickParticipants"] = json!([]);
        room["trickTwoUnits"] = json!(0);
        room["chopChainTwoUnits"] = json!(0);
        room["chopChainUnits"] = json!(0);
        room["chopChainEventIndex"] = Value::Null;
    }
    if !room.get("trickParticipants").is_some_and(Value::is_array) {
        room["trickParticipants"] = json!([]);
    }
    if !string_values(room, "trickParticipants").iter().any(|uid| uid == actor) {
        room["trickParticipants"].as_array_mut().expect("trick participants array")
            .push(json!(actor));
    }
    add_three_spades_block_participant(room, actor);

    let played_two_units: i64 = combo.cards.iter().map(|card| {
        if card.rank == 15.0 {
            if card.suit == "b" || card.suit == "ch" { 3 } else { 6 }
        } else { 0 }
    }).sum();
    room["trickTwoUnits"] = json!(integer(room, "trickTwoUnits", 0).max(0).saturating_add(played_two_units));

    let chops = three_spades_thoi_uid.is_none() && if let Some(previous) = previous_combo.as_ref() {
        let is_pair_run = combo.combo_type == "pairRun";
        let is_four_kind = combo.combo_type == "fourKind";
        (previous.combo_type == "single" && previous.main_rank == 15.0 &&
            ((is_pair_run && combo.length >= 3) || is_four_kind)) ||
        (previous.combo_type == "pair" && previous.main_rank == 15.0 &&
            is_pair_run && combo.length >= 4) ||
        (previous.combo_type == "pairRun" && previous.length == 3 &&
            ((is_pair_run && combo.length >= 3) || is_four_kind)) ||
        (previous.combo_type == "fourKind" &&
            (is_four_kind || (is_pair_run && combo.length >= 4))) ||
        (previous.combo_type == "pairRun" && previous.length >= 4 &&
            is_pair_run && combo.length >= 4)
    } else { false };

    if chops {
        let previous_chain_units = integer(room, "chopChainUnits", 0).max(0);
        let previous = previous_combo.as_ref().expect("chop requires previous combo");
        let target_has_two = previous.cards.iter().any(|card| card.rank == 15.0);
        let mut target_units = chop_target_units(Some(previous));
        if target_has_two {
            let total_two_units = integer(room, "trickTwoUnits", 0).max(0);
            let already_counted_two_units = integer(room, "chopChainTwoUnits", 0).max(0);
            let uncounted = total_two_units.saturating_sub(already_counted_two_units);
            target_units = if uncounted > 0 { uncounted } else { chop_target_units(Some(previous)) };
            room["chopChainTwoUnits"] = json!(already_counted_two_units.max(total_two_units));
        }
        let total_units = previous_chain_units.saturating_add(target_units);
        let bet = integer(room, "bet", 5_000).max(1);
        if !room.get("chopEvents").is_some_and(Value::is_array) { room["chopEvents"] = json!([]); }
        let event_index = integer(room, "chopChainEventIndex", -1);
        if event_index >= 0 {
            if let Some(events) = room["chopEvents"].as_array_mut() {
                let index = event_index as usize;
                if index < events.len() { events.remove(index); }
            }
        }
        room["chopEvents"].as_array_mut().expect("chop events array").push(json!({
            "from": previous_leader,
            "to": actor,
            "amount": total_units.saturating_mul(bet),
            "reason": "chop-chain"
        }));
        room["chopChainUnits"] = json!(total_units);
        let len = list(room, "chopEvents").len();
        room["chopChainEventIndex"] = json!(len.saturating_sub(1));
    }

    let previous_contains_three_spades = previous_combo.as_ref()
        .is_some_and(|previous| previous.cards.iter().any(|card| card.id == "3b"));
    let finisher_before_block = text(room, "threeSpadesFinisherUid");
    if previous_contains_three_spades && !finisher_before_block.is_empty()
        && previous_leader == finisher_before_block
    {
        room["threeSpadesBlockedByUid"] = json!(actor);
        room["threeSpadesAttemptUid"] = json!(finisher_before_block);
        let participants = string_values(room, "trickParticipants");
        for uid in participants {
            add_three_spades_block_participant(room, &uid);
        }
        let mut finish_order = string_values(room, "finishOrder");
        finish_order.retain(|uid| uid != &finisher_before_block);
        set_string_values(room, "finishOrder", finish_order);
        if !room.get("forfeitUids").is_some_and(Value::is_array) { room["forfeitUids"] = json!([]); }
        let mut forfeits = string_values(room, "forfeitUids");
        if !forfeits.contains(&finisher_before_block) { forfeits.push(finisher_before_block); }
        set_string_values(room, "forfeitUids", forfeits);
        room["threeSpadesFinisherUid"] = Value::Null;
    }

    let played_ids: HashSet<String> = combo.cards.iter().map(|card| card.id.clone()).collect();
    let remaining: Vec<super::SamCard> = hand.into_iter().filter(|card| !played_ids.contains(&card.id)).collect();
    let mut hands = room.get("hands").and_then(Value::as_object).cloned().unwrap_or_default();
    hands.insert(actor.to_string(), super::sam_cards_to_value(&super::tlmn_sort_hand_inner(remaining.clone())));
    room["hands"] = Value::Object(hands);
    room["currentCombo"] = combo_to_value(&combo);
    room["lastPlayerUid"] = json!(actor);

    let player_name = list(room, "players").iter()
        .find(|player| player_uid(player) == actor)
        .map(|player| text(player, "name"))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| actor.to_string());
    room["lastPlay"] = json!({
        "uid": actor,
        "name": player_name,
        "cards": super::sam_cards_to_value(&combo.cards)
    });
    room["playedCount"] = json!(integer(room, "playedCount", 0).saturating_add(1));
    if was_passed {
        let mut passed = string_values(room, "passed");
        passed.retain(|uid| uid != actor);
        set_string_values(room, "passed", passed);
    }

    if let Some(thoi_uid) = three_spades_thoi_uid {
        room["threeSpadesThoiUid"] = json!(thoi_uid);
        room["threeSpadesRescuerUid"] = json!(actor);
        let mut finish_order = string_values(room, "finishOrder");
        let mut new_order = vec![actor.to_string()];
        new_order.extend(finish_order.drain(..).filter(|uid| uid != actor));
        set_string_values(room, "finishOrder", new_order);
        let mut active = string_values(room, "activeUids");
        active.retain(|uid| uid != &thoi_uid);
        set_string_values(room, "activeUids", active);
        if !room.get("forfeitUids").is_some_and(Value::is_array) { room["forfeitUids"] = json!([]); }
        let mut forfeits = string_values(room, "forfeitUids");
        if !forfeits.contains(&thoi_uid) { forfeits.push(thoi_uid.clone()); }
        set_string_values(room, "forfeitUids", forfeits);
        return success_room(room, json!({
            "finished": true,
            "finishReason": "threeSpadesThoi",
            "threeSpadesThoi": true,
            "threeSpadesThoiUid": thoi_uid,
            "threeSpadesRescuerUid": actor,
            "combo": combo_to_value(&combo),
            "handCount": remaining.len()
        }).as_object().cloned().unwrap_or_default());
    }

    let hand_count = remaining.len();
    if hand_count == 0 {
        if !room.get("finishOrder").is_some_and(Value::is_array) { room["finishOrder"] = json!([]); }
        let mut finish_order = string_values(room, "finishOrder");
        finish_order.push(actor.to_string());
        set_string_values(room, "finishOrder", finish_order);
        let mut active = string_values(room, "activeUids");
        active.retain(|uid| uid != actor);
        set_string_values(room, "activeUids", active);
        if combo.cards.iter().any(|card| card.id == "3b") {
            room["threeSpadesFinisherUid"] = json!(actor);
            room["threeSpadesAttemptUid"] = json!(actor);
            room["threeSpadesBlockedByUid"] = Value::Null;
        } else if text(room, "threeSpadesFinisherUid").is_empty() {
            return success_room(room, json!({
                "finished": true,
                "finishReason": "emptyHand",
                "combo": combo_to_value(&combo),
                "handCount": hand_count
            }).as_object().cloned().unwrap_or_default());
        }
        if string_values(room, "activeUids").len() <= 1 && text(room, "threeSpadesFinisherUid").is_empty() {
            return success_room(room, json!({
                "finished": true,
                "finishReason": "emptyHand",
                "combo": combo_to_value(&combo),
                "handCount": hand_count
            }).as_object().cloned().unwrap_or_default());
        }
    }

    room["turnUid"] = next_active(room, actor).map(Value::String).unwrap_or(Value::Null);
    success_room(room, json!({
        "finished": text(room, "status") == "finished",
        "combo": combo_to_value(&combo),
        "handCount": hand_count
    }).as_object().cloned().unwrap_or_default())
}

fn start_room(room: &mut Value, actor: &str, payload: &Value) -> Value {
    if text(room, "status") != "waiting" { return fail("ALREADY_STARTED"); }
    if integer(room, "startCountdownAt", 0) > 0 { return fail("STARTING"); }
    if text(room, "ownerId") != actor { return fail("NOT_OWNER"); }

    let players = list(room, "players");
    if players.len() < 2 { return fail("NEED_TWO_PLAYERS"); }
    if players.len() > 4 { return fail("FULL"); }
    let player_ids: Vec<String> = players.iter().map(player_uid).collect();
    let unique_players: HashSet<String> = player_ids.iter().cloned().collect();
    if unique_players.len() != player_ids.len() || player_ids.iter().any(String::is_empty) {
        return fail("INVALID_PLAYERS");
    }

    let Some(hands) = payload.get("hands").and_then(Value::as_object) else {
        return fail("INVALID_DEAL");
    };
    let remaining = list(payload, "remainingDeck");
    let expected_remaining = 52usize.saturating_sub(player_ids.len() * 13);
    if remaining.len() != expected_remaining { return fail("INVALID_DEAL"); }

    // The canonical deck stores numeric rank IDs (11b, 12ch, ...),
    // while the human command parser accepts face aliases (jb, qch, ...).
    // Validate against the actual deck identity instead of reparsing IDs.
    let canonical: HashMap<String, (f64, String)> = super::tlmn_create_deck_inner()
        .into_iter()
        .map(|card| (card.id, (card.rank, card.suit)))
        .collect();
    let mut seen_cards = HashSet::new();
    let mut validate_cards = |values: &[Value]| -> bool {
        for value in values {
            let Some(card) = cards_from_value(&json!([value])).into_iter().next() else {
                return false;
            };
            let Some((rank, suit)) = canonical.get(&card.id) else {
                return false;
            };
            if card.rank != *rank || card.suit != *suit || !seen_cards.insert(card.id) {
                return false;
            }
        }
        true
    };
    for uid in &player_ids {
        let Some(hand_values) = hands.get(uid).and_then(Value::as_array) else {
            return fail("INVALID_DEAL");
        };
        if hand_values.len() != 13 || !validate_cards(hand_values) {
            return fail("INVALID_DEAL");
        }
    }
    if !validate_cards(&remaining) || seen_cards.len() != canonical.len() {
        return fail("INVALID_DEAL");
    }

    let stored_previous = text(room, "previousWinnerUid");
    let requested_previous = text(payload, "previousWinnerUid");
    let previous = if requested_previous.is_empty() { stored_previous } else { requested_previous };
    let first_player = if player_ids.iter().any(|uid| uid == &previous) {
        previous.clone()
    } else {
        text(payload, "firstPlayerId")
    };
    if !player_ids.iter().any(|uid| uid == &first_player) { return fail("INVALID_FIRST_PLAYER"); }

    room["hands"] = Value::Object(hands.clone());
    room["deckLeft"] = json!(remaining.len());
    room["activeUids"] = json!(player_ids);
    room["finishOrder"] = json!([]);
    room["turnUid"] = json!(first_player);
    room["lastPlayerUid"] = Value::Null;
    room["currentCombo"] = Value::Null;
    room["lastPlay"] = Value::Null;
    room["passed"] = json!([]);
    room["playedCount"] = json!(0);
    room["startedAt"] = json!(integer(payload, "now", 0));
    room["status"] = json!("playing");
    room["turnDeadlineAt"] = Value::Null;
    room["lobbyDeadlineAt"] = Value::Null;
    for key in ["startCountdownAt", "startCountdownBy", "startCountdownMessage", "finishedAt", "results", "whiteHand"] {
        room[key] = Value::Null;
    }
    room["previousWinnerUid"] = if !previous.is_empty() && player_ids.iter().any(|uid| uid == &previous) {
        json!(previous)
    } else { Value::Null };

    // Reset transient round fields while preserving escrow, wallet and message metadata.
    room["trickParticipants"] = json!([]);
    room["trickTwoUnits"] = json!(0);
    room["chopChainTwoUnits"] = json!(0);
    room["chopChainUnits"] = json!(0);
    room["chopChainEventIndex"] = Value::Null;
    room["threeSpadesFinisherUid"] = Value::Null;
    room["threeSpadesBlockedByUid"] = Value::Null;
    room["threeSpadesAttemptUid"] = Value::Null;
    room["threeSpadesThoiUid"] = Value::Null;
    room["threeSpadesRescuerUid"] = Value::Null;
    room["threeSpadesBlockEvents"] = json!([]);
    room["chopEvents"] = json!([]);
    room["forfeitUids"] = json!([]);

    let mut candidates: Vec<(usize, String, String, Vec<super::SamCard>)> = Vec::new();
    for (index, player) in players.iter().enumerate() {
        let uid = player_uid(player);
        let hand = cards_from_value(hands.get(&uid).unwrap_or(&Value::Null));
        if let Some(kind) = super::tlmn_detect_white_hand_inner(hand.clone()) {
            candidates.push((index, uid, kind, hand));
        }
    }
    candidates.sort_by(|left, right| {
        super::tlmn_compare_white_hands_inner(
            left.3.clone(), &left.2, right.3.clone(), &right.2
        ).partial_cmp(&0.0).unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.0.cmp(&right.0))
    });

    if let Some((_, winner_uid, kind, _)) = candidates.first() {
        room["whiteHand"] = json!({ "uid": winner_uid, "type": kind });
        room["finishOrder"] = json!([winner_uid]);
        return success_room(room, json!({
            "finished": true,
            "finishWhiteHand": true,
            "whiteHand": { "uid": winner_uid, "type": kind },
            "firstPlayerId": first_player
        }).as_object().cloned().unwrap_or_default());
    }

    success_room(room, json!({
        "finished": false,
        "firstPlayerId": first_player
    }).as_object().cloned().unwrap_or_default())
}


fn leftover_penalty(cards: &[super::SamCard], bet: i64, include_ordinary: bool) -> i64 {
    let sorted = super::sam_sort_hand_inner(cards.to_vec());
    let twos: Vec<&super::SamCard> = sorted.iter().filter(|card| card.rank as i64 == 15).collect();
    let black = twos.iter().filter(|card| card.suit == "b" || card.suit == "ch").count() as i64;
    let red = twos.iter().filter(|card| card.suit == "r" || card.suit == "c").count() as i64;
    let black_pairs = black / 2;
    let red_pairs = red / 2;
    let mixed_pairs = (black % 2).min(red % 2);
    let mut amount = black_pairs.saturating_mul(4).saturating_mul(bet)
        .saturating_add(red_pairs.saturating_mul(8).saturating_mul(bet))
        .saturating_add(mixed_pairs.saturating_mul(6).saturating_mul(bet));
    if (black % 2) + (red % 2) - 2 * mixed_pairs > 0 {
        let single_two_units = if black % 2 != 0 { 2_i64 } else { 4_i64 };
        amount = amount.saturating_add(single_two_units.saturating_mul(bet));
    }

    let mut used = HashSet::new();
    for card in &twos {
        used.insert(card.id.clone());
    }

    let mut counts: HashMap<i64, usize> = HashMap::new();
    for card in &sorted {
        if !used.contains(&card.id) {
            *counts.entry(card.rank as i64).or_insert(0) += 1;
        }
    }
    let four_kinds: Vec<i64> = counts.iter()
        .filter_map(|(rank, count)| if *count == 4 { Some(*rank) } else { None })
        .collect();
    for rank in four_kinds {
        amount = amount.saturating_add(8_i64.saturating_mul(bet));
        for card in sorted.iter().filter(|card| card.rank as i64 == rank) {
            used.insert(card.id.clone());
        }
    }

    let mut pair_ranks: Vec<i64> = counts.iter()
        .filter_map(|(rank, count)| {
            if *rank != 15 && *count >= 2 && *count < 4 { Some(*rank) } else { None }
        })
        .collect();
    pair_ranks.sort_unstable();
    let mut runs: Vec<Vec<i64>> = Vec::new();
    for rank in pair_ranks {
        if let Some(last) = runs.last_mut() {
            if rank == last[last.len() - 1] + 1 {
                last.push(rank);
                continue;
            }
        }
        runs.push(vec![rank]);
    }

    for run in runs {
        let mut offset = 0usize;
        while run.len().saturating_sub(offset) >= 4 {
            amount = amount.saturating_add(12_i64.saturating_mul(bet));
            for rank in &run[offset..offset + 4] {
                let pair_ids: Vec<String> = sorted.iter()
                    .filter(|card| card.rank as i64 == *rank && !used.contains(&card.id))
                    .take(2)
                    .map(|card| card.id.clone())
                    .collect();
                for id in pair_ids { used.insert(id); }
            }
            offset += 4;
        }
        if run.len().saturating_sub(offset) >= 3 {
            amount = amount.saturating_add(6_i64.saturating_mul(bet));
            for rank in &run[offset..offset + 3] {
                let pair_ids: Vec<String> = sorted.iter()
                    .filter(|card| card.rank as i64 == *rank && !used.contains(&card.id))
                    .take(2)
                    .map(|card| card.id.clone())
                    .collect();
                for id in pair_ids { used.insert(id); }
            }
        }
    }

    let loose_cards = sorted.iter().filter(|card| !used.contains(&card.id)).count() as i64;
    if include_ordinary {
        amount = amount.saturating_add(loose_cards.saturating_mul(bet));
    }
    amount
}

fn add_settlement_transfer(
    transfers: &mut Vec<Value>,
    house_fee: &mut i64,
    from: &str,
    to: &str,
    amount: i64,
    reason: &str,
    charge_five_percent: bool,
) {
    let value = amount.max(0);
    if from.is_empty() || to.is_empty() || from == to || value == 0 { return; }
    let fee = if charge_five_percent { value / 20 } else { 0 };
    let mut transfer = json!({ "from": from, "to": to, "amount": value, "reason": reason });
    if fee > 0 {
        transfer["receivedAmount"] = json!(value - fee);
        transfer["fee"] = json!(fee);
        *house_fee = (*house_fee).saturating_add(fee);
    }
    transfers.push(transfer);
}

fn calculate_settlement(room: &Value, calculated_at: i64) -> Value {
    let players = list(room, "players");
    let raw_bet = integer(room, "bet", 5_000);
    let bet = if raw_bet == 0 { 5_000 } else { raw_bet.max(1) };
    let thoi_uid = text(room, "threeSpadesThoiUid");
    let rescuer_uid = text(room, "threeSpadesRescuerUid");
    let has_thoi_three_spades = !thoi_uid.is_empty() && !rescuer_uid.is_empty();
    let white_hand = room.get("whiteHand").unwrap_or(&Value::Null);
    let white_winner = text(white_hand, "uid");
    let finisher = text(room, "threeSpadesFinisherUid");
    let blocked_by = text(room, "threeSpadesBlockedByUid");
    let finish_order = string_values(room, "finishOrder");
    let winner_uid = if !white_winner.is_empty() {
        white_winner.clone()
    } else if has_thoi_three_spades {
        rescuer_uid.clone()
    } else if !finisher.is_empty() && blocked_by.is_empty() {
        finisher.clone()
    } else {
        finish_order.first().cloned().unwrap_or_default()
    };

    let mut transfers = Vec::new();
    let mut house_fee = 0_i64;
    if has_thoi_three_spades {
        let opponents = (players.len() as i64 - 1).max(1);
        add_settlement_transfer(
            &mut transfers, &mut house_fee, &thoi_uid, &rescuer_uid,
            26_i64.saturating_mul(bet).saturating_mul(opponents),
            "thoi-ba-bich", true
        );
    } else if !white_winner.is_empty() {
        let kind = text(white_hand, "type");
        let multiplier = match kind.as_str() {
            "dragonStraight" => 9_i64,
            "sixPairRun" => 8_i64,
            "fourTriples" => 7_i64,
            "twoFourKinds" => 6_i64,
            "twelveSameSuit" => 5_i64,
            "fivePairRun" => 4_i64,
            "fourTwos" => 3_i64,
            "sixPairs" => 2_i64,
            _ => 0_i64,
        };
        for player in &players {
            let uid = player_uid(player);
            if uid != winner_uid {
                add_settlement_transfer(
                    &mut transfers, &mut house_fee, &uid, &winner_uid,
                    multiplier.saturating_mul(bet), &format!("white-hand-{kind}"), false
                );
            }
        }
    } else if !finisher.is_empty() && blocked_by.is_empty() {
        let hands = room.get("hands").unwrap_or(&Value::Null);
        for player in &players {
            let uid = player_uid(player);
            if uid == winner_uid { continue; }
            let cards = cards_from_value(hands.get(&uid).unwrap_or(&Value::Null));
            let dead_weapons = leftover_penalty(&cards, bet, false);
            add_settlement_transfer(
                &mut transfers, &mut house_fee, &uid, &winner_uid,
                26_i64.saturating_mul(bet).saturating_add(dead_weapons),
                "ket-ba-bich", true
            );
        }
    } else {
        let hands = room.get("hands").unwrap_or(&Value::Null);
        for player in &players {
            let uid = player_uid(player);
            if uid == winner_uid { continue; }
            let cards = cards_from_value(hands.get(&uid).unwrap_or(&Value::Null));
            add_settlement_transfer(
                &mut transfers, &mut house_fee, &uid, &winner_uid,
                leftover_penalty(&cards, bet, true), "thoi-bai", false
            );
        }
    }

    for event in list(room, "chopEvents") {
        add_settlement_transfer(
            &mut transfers, &mut house_fee,
            &text(&event, "from"), &text(&event, "to"),
            integer(&event, "amount", 0), &text(&event, "reason"), false
        );
    }
    for event in list(room, "threeSpadesBlockEvents") {
        add_settlement_transfer(
            &mut transfers, &mut house_fee,
            &text(&event, "from"), &text(&event, "to"),
            integer(&event, "amount", 0), "chan-ket-ba-bich", true
        );
    }

    let mut net = serde_json::Map::new();
    for player in &players {
        net.insert(player_uid(player), json!(0));
    }
    for transfer in &transfers {
        let from = text(transfer, "from");
        let to = text(transfer, "to");
        let amount = integer(transfer, "amount", 0);
        let received = integer(transfer, "receivedAmount", amount);
        let from_total = net.get(&from).and_then(Value::as_i64).unwrap_or(0);
        let to_total = net.get(&to).and_then(Value::as_i64).unwrap_or(0);
        net.insert(from, json!(from_total.saturating_sub(amount)));
        net.insert(to, json!(to_total.saturating_add(received)));
    }

    json!({
        "bet": bet,
        "winnerUid": winner_uid,
        "transfers": transfers,
        "net": Value::Object(net),
        "houseFee": house_fee,
        "calculatedAt": calculated_at
    })
}

fn finish_room(room: &mut Value, finished_at: i64) -> Value {
    if text(room, "status") == "finished" {
        return success_room(room, json!({
            "finished": true,
            "results": list(room, "results"),
            "settlement": room.get("settlement").cloned().unwrap_or(Value::Null)
        }).as_object().cloned().unwrap_or_default());
    }

    let players = list(room, "players");
    let hands = room.get("hands").cloned().unwrap_or(Value::Null);
    let mut remaining = string_values(room, "activeUids");
    remaining.sort_by(|left, right| {
        let left_count = hands.get(left.as_str()).and_then(Value::as_array).map(Vec::len).unwrap_or(0);
        let right_count = hands.get(right.as_str()).and_then(Value::as_array).map(Vec::len).unwrap_or(0);
        let left_order = players.iter().position(|player| player_uid(player).as_str() == left.as_str()).unwrap_or(usize::MAX);
        let right_order = players.iter().position(|player| player_uid(player).as_str() == right.as_str()).unwrap_or(usize::MAX);
        left_count.cmp(&right_count).then_with(|| left_order.cmp(&right_order))
    });
    let mut finish_order = string_values(room, "finishOrder");
    for uid in remaining.into_iter().chain(string_values(room, "forfeitUids")) {
        if !finish_order.contains(&uid) { finish_order.push(uid); }
    }
    set_string_values(room, "finishOrder", finish_order.clone());
    room["activeUids"] = json!([]);
    room["turnUid"] = Value::Null;
    room["status"] = json!("finished");
    room["finishedAt"] = json!(finished_at);

    let results: Vec<Value> = finish_order.iter().enumerate().map(|(index, uid)| {
        let player = players.iter().find(|item| player_uid(item).as_str() == uid.as_str());
        let name = player.map(|item| text(item, "name")).filter(|name| !name.is_empty())
            .unwrap_or_else(|| uid.clone());
        let cards_left = hands.get(uid.as_str()).and_then(Value::as_array).map(Vec::len).unwrap_or(0);
        json!({ "uid": uid, "name": name, "place": index + 1, "cardsLeft": cards_left })
    }).collect();
    room["results"] = json!(results);
    let settlement = calculate_settlement(room, finished_at);
    room["settlement"] = settlement.clone();

    success_room(room, json!({
        "finished": true,
        "results": results,
        "settlement": settlement
    }).as_object().cloned().unwrap_or_default())
}


fn restore_string(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        Value::Number(value) => value.to_string(),
        Value::Bool(value) => value.to_string(),
        Value::Null => "null".to_string(),
        Value::Array(values) => values.iter().map(|value| {
            if value.is_null() { String::new() } else { restore_string(value) }
        }).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

fn restore_number(value: &Value) -> Option<f64> {
    match value {
        Value::Null => Some(0.0),
        Value::Bool(value) => Some(if *value { 1.0 } else { 0.0 }),
        Value::Number(value) => value.as_f64(),
        Value::String(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() { Some(0.0) } else { trimmed.parse::<f64>().ok() }
        }
        _ => None,
    }
}

fn restore_safe_integer(value: &Value) -> Option<i64> {
    let number = restore_number(value)?;
    if !number.is_finite() || number.fract() != 0.0 || number.abs() > 9_007_199_254_740_991.0 {
        return None;
    }
    Some(number as i64)
}

fn restore_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(value) => !value.is_empty(),
        _ => true,
    }
}

fn restore_string_or(value: Option<&Value>, fallback: &str) -> String {
    match value {
        Some(value) if restore_truthy(value) => restore_string(value),
        _ => fallback.to_string(),
    }
}

fn restore_string_list(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).map(|values| {
        values.iter().map(restore_string).collect()
    }).unwrap_or_default()
}

fn restore_card(value: &Value) -> Option<super::SamCard> {
    let rank = restore_number(value.get("rank")?)?;
    if !rank.is_finite() || rank.fract() != 0.0 || !(3.0..=15.0).contains(&rank) {
        return None;
    }
    let suit = restore_string_or(value.get("suit"), "");
    if !["b", "ch", "r", "c"].contains(&suit.as_str()) {
        return None;
    }
    let id = restore_string_or(value.get("id"), "");
    if id != format!("{}{}", rank as i64, suit) {
        return None;
    }
    Some(super::SamCard { rank, suit, id })
}

fn restore_combo_cards(value: &Value) -> Option<Vec<super::SamCard>> {
    let raw = value.as_array()?;
    let mut cards = Vec::with_capacity(raw.len());
    for item in raw {
        let rank = restore_number(item.get("rank")?)?;
        let suit = restore_string_or(item.get("suit"), "");
        let id = restore_string_or(item.get("id"), "");
        if !rank.is_finite() || rank.fract() != 0.0 || !(3.0..=15.0).contains(&rank)
            || !["b", "ch", "r", "c"].contains(&suit.as_str())
        {
            return None;
        }
        cards.push(super::SamCard { rank, suit, id });
    }
    Some(cards)
}

fn restore_message_targets(value: Option<&Value>) -> Vec<Value> {
    value.and_then(Value::as_array).map(|items| {
        items.iter().filter_map(|item| {
            let msg_id = item.get("msgId")?;
            let client_id = item.get("cliMsgId")?;
            let supported = |value: &Value| value.is_string() || value.is_number();
            if !supported(msg_id) || !supported(client_id) { return None; }
            Some(json!({ "msgId": msg_id, "cliMsgId": client_id }))
        }).collect()
    }).unwrap_or_default()
}

fn restore_room(saved: &Value, expected_thread: &str, now: i64) -> Option<Value> {
    if !saved.is_object() { return None; }
    let thread_id = restore_string_or(saved.get("threadId"), "");
    let id = restore_string_or(saved.get("id"), "");
    if thread_id != expected_thread || id.len() != 5 || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }

    let status = text(saved, "status");
    if !["waiting", "playing", "finished"].contains(&status.as_str()) { return None; }

    let raw_players = saved.get("players")?.as_array()?;
    let mut players = Vec::new();
    for item in raw_players {
        let uid = restore_string_or(item.get("uid"), "");
        if uid.is_empty() { continue; }
        let name = restore_string_or(item.get("name"), "Người chơi");
        let ai = restore_truthy(item.get("ai").unwrap_or(&Value::Null));
        players.push(json!({
            "uid": uid,
            "name": clean_name(&json!(name), "Người chơi"),
            "ai": ai
        }));
    }
    if players.is_empty() || players.len() > 4 { return None; }
    let player_ids: HashSet<String> = players.iter().map(player_uid).collect();
    if player_ids.len() != players.len() { return None; }

    let owner_id = restore_string_or(saved.get("ownerId"), "");
    if !player_ids.contains(&owner_id) { return None; }
    let bet = restore_safe_integer(saved.get("bet")?)?;
    if !(1_000..=10_000_000).contains(&bet) { return None; }
    let mode = restore_string_or(saved.get("mode"), "");
    if mode != "nhatnhi" && mode != "demla" { return None; }

    let active_uids = restore_string_list(saved.get("activeUids"));
    let finish_order = restore_string_list(saved.get("finishOrder"));
    let finish_set: HashSet<String> = finish_order.iter().cloned().collect();
    let mut forfeit_uids = Vec::new();
    let mut forfeit_seen = HashSet::new();
    for uid in restore_string_list(saved.get("forfeitUids")) {
        if !finish_set.contains(&uid) && forfeit_seen.insert(uid.clone()) {
            forfeit_uids.push(uid);
        }
    }
    let valid_subset = |values: &[String]| {
        let unique: HashSet<&str> = values.iter().map(String::as_str).collect();
        unique.len() == values.len() && values.iter().all(|uid| player_ids.contains(uid))
    };
    if !valid_subset(&active_uids) || !valid_subset(&finish_order) || !valid_subset(&forfeit_uids) {
        return None;
    }

    let mut used_cards = HashSet::new();
    let mut hands_value = Value::Null;
    if status == "playing" || status == "finished" {
        let raw_hands = saved.get("hands")?.as_object()?;
        let mut normalized_hands = serde_json::Map::new();
        for player in &players {
            let uid = player_uid(player);
            let raw_hand = raw_hands.get(&uid)?.as_array()?;
            if raw_hand.len() > 13 { return None; }
            let mut cards = Vec::with_capacity(raw_hand.len());
            for raw_card in raw_hand {
                let card = restore_card(raw_card)?;
                if !used_cards.insert(card.id.clone()) { return None; }
                cards.push(card);
            }
            let sorted = super::tlmn_sort_hand_inner(cards);
            normalized_hands.insert(uid, super::sam_cards_to_value(&sorted));
        }
        hands_value = Value::Object(normalized_hands);
    } else if !saved.get("hands").unwrap_or(&Value::Null).is_null()
        || !active_uids.is_empty() || !finish_order.is_empty() || !forfeit_uids.is_empty()
    {
        return None;
    }

    let current_combo = saved.get("currentCombo")
        .filter(|value| restore_truthy(value))
        .and_then(|value| value.get("cards").and_then(Value::as_array).map(|_| value.clone()))
        .unwrap_or(Value::Null);
    let last_play = saved.get("lastPlay")
        .filter(|value| restore_truthy(value))
        .and_then(|value| value.get("cards").and_then(Value::as_array).map(|_| value.clone()))
        .unwrap_or(Value::Null);

    let mut placement_partition = active_uids.clone();
    placement_partition.extend(finish_order.iter().cloned());
    placement_partition.extend(forfeit_uids.iter().cloned());
    if status == "waiting" {
        if !placement_partition.is_empty() { return None; }
    } else {
        let unique: HashSet<&str> = placement_partition.iter().map(String::as_str).collect();
        if placement_partition.len() != players.len() || unique.len() != players.len()
            || !placement_partition.iter().all(|uid| player_ids.contains(uid))
        {
            return None;
        }
    }

    if status == "playing" {
        let turn_uid = restore_string_or(saved.get("turnUid"), "");
        if active_uids.is_empty() || !active_uids.iter().any(|uid| uid == &turn_uid) {
            return None;
        }
        if current_combo.is_null() != last_play.is_null() { return None; }
        if !current_combo.is_null() {
            let cards = restore_combo_cards(current_combo.get("cards")?)?;
            if super::tlmn_analyze_combo_inner(cards).is_none() { return None; }
        }
        if !last_play.is_null() {
            let last_uid = restore_string_or(last_play.get("uid"), "");
            let last_player_uid = restore_string_or(saved.get("lastPlayerUid"), "");
            if !player_ids.contains(&last_uid) || last_player_uid != last_uid { return None; }
            let cards = restore_combo_cards(last_play.get("cards")?)?;
            if super::tlmn_analyze_combo_inner(cards).is_none() { return None; }
            let ids: Vec<String> = last_play.get("cards")?.as_array()?.iter()
                .map(|card| restore_string_or(card.get("id"), "")).collect();
            let unique: HashSet<&str> = ids.iter().map(String::as_str).collect();
            if ids.iter().any(String::is_empty) || unique.len() != ids.len()
                || ids.iter().any(|card_id| used_cards.contains(card_id))
            {
                return None;
            }
            let mut current_ids: Vec<String> = current_combo.get("cards")?.as_array()?.iter()
                .map(|card| restore_string_or(card.get("id"), "")).collect();
            let mut last_ids = ids;
            current_ids.sort();
            last_ids.sort();
            if current_ids != last_ids { return None; }
        }
    } else if status == "finished" {
        if !active_uids.is_empty() { return None; }
    } else {
        if !saved.get("turnUid").unwrap_or(&Value::Null).is_null()
            || !current_combo.is_null() || !last_play.is_null()
        {
            return None;
        }
    }

    let locked = match saved.get("locked").and_then(Value::as_object) {
        Some(values) => {
            for (uid, amount) in values {
                let value = restore_safe_integer(amount)?;
                if !player_ids.contains(uid) || value < 0 { return None; }
            }
            Value::Object(values.clone())
        }
        None => json!({}),
    };
    let lock_pending = match saved.get("lockPending").and_then(Value::as_object) {
        Some(values) => {
            for (uid, pending) in values {
                if !player_ids.contains(uid) { return None; }
                let amount = restore_safe_integer(pending.get("amount")?)?;
                let transaction_id = pending.get("transactionId")?.as_str()?;
                if amount <= 0 || transaction_id.is_empty() { return None; }
            }
            Value::Object(values.clone())
        }
        None => json!({}),
    };

    let mut passed = Vec::new();
    let mut passed_seen = HashSet::new();
    for uid in restore_string_list(saved.get("passed")) {
        if passed_seen.insert(uid.clone()) { passed.push(uid); }
    }
    if passed.iter().any(|uid| !active_uids.contains(uid)) { return None; }

    let mut message_cards = serde_json::Map::new();
    message_cards.insert("group".to_string(), json!(restore_message_targets(
        saved.get("messageCards").and_then(|value| value.get("group"))
    )));
    let mut private_cards = serde_json::Map::new();
    if let Some(private) = saved.get("messageCards")
        .and_then(|value| value.get("private"))
        .and_then(Value::as_object)
    {
        for (uid, targets) in private {
            if !player_ids.contains(uid) { continue; }
            let normalized = restore_message_targets(Some(targets));
            if !normalized.is_empty() {
                private_cards.insert(uid.clone(), Value::Array(normalized));
            }
        }
    }
    message_cards.insert("private".to_string(), Value::Object(private_cards));

    let results = match saved.get("results").and_then(Value::as_array) {
        Some(rows) => {
            let mut normalized = Vec::with_capacity(rows.len());
            let mut result_ids = HashSet::new();
            for (index, row) in rows.iter().enumerate() {
                let uid = restore_string_or(row.get("uid"), "");
                let place = restore_number(row.get("place").unwrap_or(&Value::Null));
                if !player_ids.contains(&uid) || !result_ids.insert(uid.clone())
                    || place != Some((index + 1) as f64)
                {
                    return None;
                }
                normalized.push(row.clone());
            }
            if status == "finished" && normalized.len() != players.len() { return None; }
            Value::Array(normalized)
        }
        None => Value::Null,
    };

    let created_at = restore_number(saved.get("createdAt").unwrap_or(&Value::Null))
        .filter(|value| value.is_finite() && *value > 0.0)
        .map(|value| value as i64).unwrap_or(now);
    let started_at = match saved.get("startedAt").unwrap_or(&Value::Null) {
        Value::Null => Value::Null,
        value => restore_number(value).filter(|number| number.is_finite())
            .map(|number| json!(number)).unwrap_or(Value::Null),
    };

    let practice_winner = if saved.get("practice") == Some(&Value::Bool(true)) {
        let candidate = restore_string_or(saved.get("practiceWinnerUid"), "");
        if candidate == owner_id && player_ids.contains(&candidate) {
            Value::String(candidate)
        } else { Value::Null }
    } else { Value::Null };

    let white_hand = saved.get("whiteHand").filter(|value| restore_truthy(value))
        .and_then(|value| {
            let uid = restore_string_or(value.get("uid"), "");
            let kind = value.get("type").and_then(Value::as_str)?;
            if player_ids.contains(&uid) && super::tlmn_white_hand_priority(kind) >= 0 {
                Some(json!({ "uid": uid, "type": kind }))
            } else { None }
        }).unwrap_or(Value::Null);

    let player_owner_name = players.iter().find(|player| player_uid(player) == owner_id)
        .map(|player| text(player, "name")).unwrap_or_default();
    let owner_name = restore_string_or(saved.get("ownerName"), &restore_string_or(
        Some(&json!(player_owner_name)), "Chủ phòng"
    ));
    let game_token = restore_string_or(saved.get("gameToken"), &format!("restored:{}:{}", thread_id, now));

    let mut room = saved.clone();
    room["id"] = json!(id);
    room["threadId"] = json!(thread_id);
    room["ownerId"] = json!(owner_id);
    room["ownerName"] = json!(owner_name.chars().take(40).collect::<String>());
    room["bet"] = json!(bet);
    room["mode"] = json!(mode);
    room["players"] = Value::Array(players);
    room["hands"] = hands_value;
    room["activeUids"] = json!(active_uids);
    room["finishOrder"] = json!(finish_order);
    room["forfeitUids"] = json!(forfeit_uids);
    room["passed"] = json!(passed);
    room["currentCombo"] = current_combo;
    room["lastPlay"] = last_play;
    room["locked"] = locked;
    room["lockPending"] = lock_pending;
    room["messageCards"] = Value::Object(message_cards);
    room["results"] = results;
    room["practiceWinnerUid"] = practice_winner;
    room["whiteHand"] = white_hand;
    room["gameToken"] = json!(game_token);
    room["createdAt"] = json!(created_at);
    room["startedAt"] = started_at;
    Some(room)
}

impl TlmnServiceStore {
    fn generate_room_code(&self) -> Result<String, String> {
        // Rejection sampling avoids modulo bias across the 90,000 valid room codes.
        let range = (u32::MAX as u64) + 1;
        let upper = 90_000_u64;
        let accepted_limit = range - (range % upper);
        for _ in 0..256 {
            let mut bytes = [0_u8; 4];
            getrandom::getrandom(&mut bytes)
                .map_err(|error| format!("không thể tạo mã phòng Tiến Lên: {error}"))?;
            let sample = u32::from_ne_bytes(bytes) as u64;
            if sample >= accepted_limit { continue; }
            let code = format!("{:05}", 10_000 + (sample % upper));
            if !self.threads_by_code.contains_key(&code) { return Ok(code); }
        }
        Err("không thể tạo mã phòng Tiến Lên không trùng".to_string())
    }

    fn remove_room(&mut self, thread_id: &str) -> Option<Value> {
        let room = self.rooms_by_group.remove(thread_id)?;
        self.threads_by_code.remove(&text(&room, "id"));
        Some(room)
    }

    fn save_room(&mut self, mut room: Value) -> Value {
        let thread_id = text(&room, "threadId");
        let code = text(&room, "id");
        if !thread_id.is_empty() && valid_code(&code) {
            let version = if let Some(previous) = self.rooms_by_group.get(&thread_id) {
                let previous_version = integer(previous, "_turnVersion", 0);
                let turn_changed = text(previous, "turnUid") != text(&room, "turnUid");
                let transitioned = previous_version.saturating_add(if turn_changed { 1 } else { 0 });
                transitioned.max(integer(&room, "_turnVersion", transitioned))
            } else {
                integer(&room, "_turnVersion", 0)
            };
            room["_turnVersion"] = json!(version);
            if let Some(old) = self.rooms_by_group.get(&thread_id) {
                let old_code = text(old, "id");
                if old_code != code { self.threads_by_code.remove(&old_code); }
            }
            if text(&room, "status") == "finished" {
                let winner = text(room.get("settlement").unwrap_or(&Value::Null), "winnerUid");
                if !winner.is_empty() { self.previous_winners.insert(thread_id.clone(), winner); }
            }
            self.threads_by_code.insert(code, thread_id.clone());
            self.rooms_by_group.insert(thread_id, room.clone());
        }
        room
    }

    pub fn execute(&mut self, operation: &str, payload: Value) -> Result<Value, String> {
        let thread_id = text(&payload, "threadId");
        match operation {
            "calculate_leftover_penalty" | "calculate_dead_weapon_penalty" => {
                let cards = cards_from_value(payload.get("cards").unwrap_or(&Value::Null));
                let bet = integer(&payload, "bet", 5_000).max(1);
                let include_ordinary = operation == "calculate_leftover_penalty";
                Ok(json!(leftover_penalty(&cards, bet, include_ordinary)))
            }
            "calculate_settlement" => {
                let room = payload.get("room").cloned().unwrap_or(Value::Null);
                let calculated_at = integer(&payload, "now", 0);
                Ok(calculate_settlement(&room, calculated_at))
            }
            "create" => {
                let owner = player_from_value(payload.get("owner").unwrap_or(&Value::Null));
                if thread_id.is_empty() || text(&owner, "uid").is_empty() {
                    return Ok(fail("INVALID_INPUT"));
                }
                if let Some(existing) = self.rooms_by_group.get(&thread_id) {
                    if room_busy(existing) {
                        return Ok(json!({
                            "ok": false,
                            "code": "ROOM_EXISTS",
                            "room": room_snapshot(existing),
                            "state": existing
                        }));
                    }
                }
                if self.rooms_by_group.contains_key(&thread_id) {
                    self.remove_room(&thread_id);
                }

                let requested_id = text(&payload, "id").trim().to_string();
                let id = if requested_id.is_empty() {
                    match self.generate_room_code() {
                        Ok(code) => code,
                        Err(_) => return Ok(fail("RANDOM_GENERATION_FAILED")),
                    }
                } else {
                    requested_id
                };
                if !valid_code(&id) || self.threads_by_code.contains_key(&id) {
                    return Ok(fail("CODE_COLLISION"));
                }
                let requested_token = text(&payload, "gameToken").trim().to_string();
                let game_token = if requested_token.is_empty() {
                    match generate_game_token() {
                        Ok(token) => token,
                        Err(_) => return Ok(fail("RANDOM_GENERATION_FAILED")),
                    }
                } else {
                    requested_token
                };
                let bet_raw = integer(&payload, "bet", 5_000);
                let bet = (if bet_raw == 0 { 5_000 } else { bet_raw }).max(1_000);
                let requested_mode = text(&payload, "mode");
                let mode = if requested_mode == "demla" { "demla" } else { "nhatnhi" };
                let practice = boolean(&payload, "practice");
                let owner_id = text(&owner, "uid");
                let previous = {
                    let requested = text(&payload, "previousWinnerUid");
                    if requested.is_empty() {
                        self.previous_winners.get(&thread_id).cloned().unwrap_or_default()
                    } else { requested }
                };
                let created_at = integer(&payload, "now", 0);
                let room = json!({
                    "id": id,
                    "gameToken": game_token,
                    "threadId": thread_id,
                    "ownerId": owner_id,
                    "ownerName": text(&owner, "name"),
                    "previousWinnerUid": previous,
                    "bet": bet,
                    "mode": mode,
                    "practice": practice,
                    "practiceWinnerUid": if practice { json!(owner_id) } else { Value::Null },
                    "status": "waiting",
                    "players": [owner],
                    "hands": Value::Null,
                    "deckLeft": 0,
                    "activeUids": [],
                    "finishOrder": [],
                    "forfeitUids": [],
                    "turnUid": Value::Null,
                    "lastPlayerUid": Value::Null,
                    "currentCombo": Value::Null,
                    "lastPlay": Value::Null,
                    "passed": [],
                    "playedCount": 0,
                    "trickParticipants": [],
                    "threeSpadesFinisherUid": Value::Null,
                    "threeSpadesBlockedByUid": Value::Null,
                    "threeSpadesAttemptUid": Value::Null,
                    "threeSpadesThoiUid": Value::Null,
                    "threeSpadesRescuerUid": Value::Null,
                    "threeSpadesBlockEvents": [],
                    "chopEvents": [],
                    "settlement": Value::Null,
                    "reservePerPlayer": 0,
                    "createdAt": if created_at > 0 { created_at } else { 0 },
                    "startCountdownAt": Value::Null,
                    "startCountdownBy": Value::Null,
                    "startCountdownMessage": Value::Null,
                    "startedAt": Value::Null,
                    "finishedAt": Value::Null,
                    "results": Value::Null,
                    "whiteHand": Value::Null,
                    "locked": {},
                    "lockPending": {},
                    "lockTransactionId": Value::Null,
                    "messageCards": { "group": [], "private": {} },
                    "settled": false,
                    "settlementError": Value::Null,
                    "turnDeadlineAt": Value::Null,
                    "_turnTimeoutToken": 0,
                    "lobbyDeadlineAt": Value::Null,
                    "_lobbyTimeoutToken": 0
                });
                self.save_room(room.clone());
                let mut extra = serde_json::Map::new();
                extra.insert("ok".to_string(), json!(true));
                Ok(success_room(&room, extra))
            }
            "join" | "join_waiting" => {
                let code = if operation == "join_waiting" {
                    self.rooms_by_group.get(&thread_id).map(|room| text(room, "id")).unwrap_or_default()
                } else {
                    text(&payload, "code").trim().to_string()
                };
                let Some(owner_thread) = self.threads_by_code.get(&code).cloned() else {
                    return Ok(fail(if operation == "join_waiting" { "NO_ROOM" } else { "ROOM_NOT_FOUND" }));
                };
                if owner_thread != thread_id { return Ok(fail("WRONG_GROUP")); }
                let Some(mut room) = self.rooms_by_group.get(&thread_id).cloned() else {
                    return Ok(fail("NO_ROOM"));
                };
                if text(&room, "status") != "waiting" { return Ok(fail("NOT_WAITING")); }
                if integer(&room, "startCountdownAt", 0) > 0 { return Ok(fail("STARTING")); }
                let player = player_from_value(payload.get("player").unwrap_or(&Value::Null));
                let uid = text(&player, "uid");
                if uid.is_empty() { return Ok(fail("INVALID_INPUT")); }
                let players = list(&room, "players");
                if let Some(existing) = players.iter().find(|item| player_uid(item) == uid) {
                    let mut extra = serde_json::Map::new();
                    extra.insert("alreadyJoined".to_string(), json!(true));
                    extra.insert("player".to_string(), existing.clone());
                    return Ok(success_room(&room, extra));
                }
                if players.len() >= 4 { return Ok(fail("FULL")); }
                room["players"].as_array_mut().expect("players array").push(player.clone());
                self.save_room(room.clone());
                let mut extra = serde_json::Map::new();
                extra.insert("player".to_string(), player);
                Ok(success_room(&room, extra))
            }
            "deal_and_start" => {
                let Some(mut room) = self.rooms_by_group.get(&thread_id).cloned() else {
                    return Ok(fail("NO_ROOM"));
                };
                if text(&room, "status") != "waiting" {
                    return Ok(fail("ALREADY_STARTED"));
                }
                if integer(&room, "startCountdownAt", 0) > 0 {
                    return Ok(fail("STARTING"));
                }
                let uid = text(&payload, "uid");
                if text(&room, "ownerId") != uid {
                    return Ok(fail("NOT_OWNER"));
                }

                let players = list(&room, "players");
                if players.len() < 2 {
                    return Ok(fail("NEED_TWO_PLAYERS"));
                }
                if players.len() > 4 {
                    return Ok(fail("FULL"));
                }
                let player_ids: Vec<String> = players.iter().map(player_uid).collect();
                let unique: HashSet<String> = player_ids.iter().cloned().collect();
                if unique.len() != player_ids.len() || player_ids.iter().any(String::is_empty) {
                    return Ok(fail("INVALID_PLAYERS"));
                }

                let practice_winner = text(&room, "practiceWinnerUid");
                let practice = boolean(&room, "practice") &&
                    !practice_winner.is_empty() &&
                    player_ids.iter().any(|player_id| player_id == &practice_winner);
                let sample_count = if practice { 103 } else { 52 };
                let samples = match tlmn_deal_random_values(&payload, sample_count) {
                    Ok(samples) => samples,
                    Err(_) => return Ok(fail("RANDOM_GENERATION_FAILED")),
                };
                let dealt = if practice {
                    match tlmn_practice_deal_cards_inner(&player_ids, &practice_winner, &samples) {
                        Ok(dealt) => dealt,
                        Err(_) => return Ok(fail("INVALID_DEAL")),
                    }
                } else {
                    match super::tlmn_deal_cards_inner(&player_ids, &samples[..52]) {
                        Ok(dealt) => dealt,
                        Err(_) => return Ok(fail("INVALID_DEAL")),
                    }
                };

                let mut start_payload = payload.clone();
                start_payload["hands"] = dealt.get("hands").cloned().unwrap_or(Value::Null);
                start_payload["remainingDeck"] = dealt.get("remainingDeck").cloned().unwrap_or(Value::Null);
                start_payload["firstPlayerId"] = dealt.get("firstPlayerId").cloned().unwrap_or(Value::Null);
                let result = start_room(&mut room, &uid, &start_payload);
                if result.get("ok").and_then(Value::as_bool) == Some(true) {
                    self.save_room(room);
                }
                Ok(result)
            }
            "start" => {
                let Some(mut room) = self.rooms_by_group.get(&thread_id).cloned() else {
                    return Ok(fail("NO_ROOM"));
                };
                let result = start_room(&mut room, &text(&payload, "uid"), &payload);
                if result.get("ok").and_then(Value::as_bool) == Some(true) {
                    self.save_room(room);
                }
                Ok(result)
            }
            "finish" => {
                let Some(mut room) = self.rooms_by_group.get(&thread_id).cloned() else {
                    return Ok(fail("NO_ROOM"));
                };
                let result = finish_room(&mut room, integer(&payload, "now", 0));
                if result.get("ok").and_then(Value::as_bool) == Some(true) {
                    self.save_room(room);
                }
                Ok(result)
            }
            "leave" => {
                let Some(mut room) = self.rooms_by_group.get(&thread_id).cloned() else {
                    return Ok(fail("NO_ROOM"));
                };
                let result = leave_room(&mut room, &text(&payload, "uid"), integer(&payload, "now", 0));
                if result.get("ok").and_then(Value::as_bool) == Some(true) {
                    if result.get("empty").and_then(Value::as_bool) == Some(true) {
                        self.remove_room(&thread_id);
                    } else {
                        self.save_room(room);
                    }
                }
                Ok(result)
            }
            "schedule_turn_timeout" => {
                let Some(mut room) = self.rooms_by_group.get(&thread_id).cloned() else {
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
                let Some(room) = self.rooms_by_group.get(&thread_id) else {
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
                let Some(mut room) = self.rooms_by_group.get(&thread_id).cloned() else {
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
                let Some(room) = self.rooms_by_group.get(&thread_id) else {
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
            "timeout" => {
                let Some(mut room) = self.rooms_by_group.get(&thread_id).cloned() else {
                    return Ok(fail("NO_GAME"));
                };
                if payload.get("expectedTurnVersion").is_some() {
                    let expected_version = integer(&payload, "expectedTurnVersion", -1);
                    let expected_played = integer(&payload, "expectedPlayedCount", -1);
                    let uid = text(&payload, "uid");
                    if expected_version < 0 ||
                        text(&room, "status") != "playing" ||
                        text(&room, "turnUid") != uid ||
                        integer(&room, "_turnVersion", -2) != expected_version ||
                        integer(&room, "playedCount", -1) != expected_played ||
                        text(&room, "id") != text(&payload, "expectedRoomId") ||
                        text(&room, "gameToken") != text(&payload, "expectedGameToken")
                    {
                        return Ok(fail("NO_TURN"));
                    }
                }
                let result = timeout_room(&mut room, &text(&payload, "uid"));
                if result.get("ok").and_then(Value::as_bool) == Some(true) {
                    self.save_room(room);
                }
                Ok(result)
            }
            "play" => {
                let Some(mut room) = self.rooms_by_group.get(&thread_id).cloned() else {
                    return Ok(fail("NO_GAME"));
                };
                let cards = if payload.get("cards").and_then(Value::as_array).is_some() {
                    cards_from_value(payload.get("cards").unwrap_or(&Value::Null))
                } else if let Some(input) = payload.get("input").and_then(Value::as_str) {
                    let actor = text(&payload, "uid");
                    let hand = cards_from_value(
                        room.get("hands").and_then(|hands| hands.get(&actor)).unwrap_or(&Value::Null)
                    );
                    let parsed = super::tlmn_parser::parse_play_text(&hand, input);
                    if parsed.get("ok").and_then(Value::as_bool) != Some(true) {
                        return Ok(parsed);
                    }
                    cards_from_value(parsed.get("cards").unwrap_or(&Value::Null))
                } else {
                    return Ok(fail("EMPTY_PLAY"));
                };
                let result = play_room(&mut room, &text(&payload, "uid"), cards);
                if result.get("ok").and_then(Value::as_bool) == Some(true) {
                    self.save_room(room);
                }
                Ok(result)
            }
            "pass" => {
                let Some(mut room) = self.rooms_by_group.get(&thread_id).cloned() else {
                    return Ok(fail("NO_GAME"));
                };
                let result = pass_room(&mut room, &text(&payload, "uid"));
                if result.get("ok").and_then(Value::as_bool) == Some(true) {
                    self.save_room(room);
                }
                Ok(result)
            }
            "update_bet" => {
                let Some(mut room) = self.rooms_by_group.get(&thread_id).cloned() else {
                    return Ok(fail("NO_ROOM"));
                };
                if text(&room, "status") != "waiting" || integer(&room, "startCountdownAt", 0) > 0 {
                    return Ok(fail("ALREADY_STARTED"));
                }
                if text(&room, "ownerId") != text(&payload, "uid") {
                    return Ok(fail("NOT_OWNER"));
                }
                let bet = integer(&payload, "value", 0);
                if !(1_000..=10_000_000).contains(&bet) {
                    return Ok(fail("INVALID_BET"));
                }
                room["bet"] = json!(bet);
                self.save_room(room.clone());
                Ok(success_room(&room, serde_json::Map::new()))
            }
            "update_mode" => {
                let Some(mut room) = self.rooms_by_group.get(&thread_id).cloned() else {
                    return Ok(fail("NO_ROOM"));
                };
                if text(&room, "status") != "waiting" { return Ok(fail("ALREADY_STARTED")); }
                if text(&room, "ownerId") != text(&payload, "uid") {
                    return Ok(fail("NOT_OWNER"));
                }
                let mode = text(&payload, "mode").to_lowercase();
                if mode != "nhatnhi" && mode != "demla" {
                    return Ok(fail("INVALID_MODE"));
                }
                room["mode"] = json!(mode);
                self.save_room(room.clone());
                Ok(success_room(&room, serde_json::Map::new()))
            }
            "get" => Ok(self.rooms_by_group.get(&thread_id).cloned().unwrap_or(Value::Null)),
            "get_by_code" => {
                let code = text(&payload, "code").trim().to_string();
                let room = self.threads_by_code.get(&code)
                    .and_then(|thread| self.rooms_by_group.get(thread))
                    .cloned().unwrap_or(Value::Null);
                Ok(room)
            }
            "is_busy" => Ok(json!(self.rooms_by_group.get(&thread_id).is_some_and(room_busy))),
            "snapshot" => Ok(room_snapshot(self.rooms_by_group.get(&thread_id).unwrap_or(&Value::Null))),
            "serialize" => Ok(self.rooms_by_group.get(&thread_id).cloned().unwrap_or(Value::Null)),
            "replace" => {
                let Some(room) = payload.get("room").cloned() else {
                    return Err("Tiến Lên room replace is missing a room".to_string());
                };
                if !valid_room_identity(&room, &thread_id) {
                    return Err("Tiến Lên room replace has invalid identity".to_string());
                }
                let code = text(&room, "id");
                if let Some(owner) = self.threads_by_code.get(&code) {
                    if owner != &thread_id { return Err("Tiến Lên room code collision during replace".to_string()); }
                }
                self.save_room(room.clone());
                Ok(json!({ "ok": true, "room": room }))
            }
            "restore" => {
                let Some(saved) = payload.get("room") else { return Ok(Value::Null); };
                let restored = restore_room(saved, &thread_id, integer(&payload, "now", 0));
                let Some(room) = restored else { return Ok(Value::Null); };
                let code = text(&room, "id");
                if let Some(owner) = self.threads_by_code.get(&code) {
                    if owner != &thread_id { return Ok(Value::Null); }
                }
                self.save_room(room.clone());
                Ok(room)
            }
            "remove" => Ok(json!(self.remove_room(&thread_id).is_some())),
            "reset_to_waiting" => {
                let Some(mut room) = self.rooms_by_group.get(&thread_id).cloned() else {
                    return Ok(json!(false));
                };
                let status = text(&room, "status");
                let white_unsettled = !room.get("whiteHand").unwrap_or(&Value::Null).is_null()
                    && !boolean(&room, "settled");
                if status != "playing" && !(status == "finished" && white_unsettled) {
                    return Ok(json!(false));
                }
                room["status"] = json!("waiting");
                for key in [
                    "startCountdownAt", "startCountdownBy", "startCountdownMessage",
                    "hands", "turnUid", "lastPlayerUid", "currentCombo", "lastPlay",
                    "startedAt", "finishedAt", "results", "whiteHand"
                ] {
                    room[key] = Value::Null;
                }
                room["deckLeft"] = json!(0);
                room["activeUids"] = json!([]);
                room["finishOrder"] = json!([]);
                room["forfeitUids"] = json!([]);
                room["passed"] = json!([]);
                room["playedCount"] = json!(0);
                room["settled"] = json!(false);
                room["threeSpadesThoiUid"] = Value::Null;
                room["threeSpadesRescuerUid"] = Value::Null;
                self.save_room(room);
                Ok(json!(true))
            }
            "clear" => {
                let count = self.rooms_by_group.len();
                self.rooms_by_group.clear();
                self.threads_by_code.clear();
                Ok(json!(count))
            }
            "list" => Ok(Value::Array(self.rooms_by_group.values().cloned().collect())),
            _ => Err(format!("unknown Rust Tiến Lên service operation: {operation}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create(store: &mut TlmnServiceStore, thread: &str, id: &str) -> Value {
        store.execute("create", json!({
            "threadId": thread, "id": id,
            "gameToken": format!("token-{thread}"),
            "owner": {"uid":"p1","name":"Player 1"},
            "bet": 5000, "mode":"nhatnhi", "now":1000
        })).unwrap()
    }

    #[test]
    fn turn_timeout_ticket_rejects_an_old_turn_after_owner_cycles_back() {
        let mut store = TlmnServiceStore::default();
        prepare_playing_room(&mut store, "tlmn-timeout-version", "12345");
        let initial = store.execute("get", json!({"threadId":"tlmn-timeout-version"})).unwrap();
        let uid = text(&initial, "turnUid");
        let version = integer(&initial, "_turnVersion", -1);
        let played = integer(&initial, "playedCount", -1);
        let old_ticket = json!({
            "threadId":"tlmn-timeout-version",
            "expectedTurnUid":uid,
            "expectedRoomId":"12345",
            "expectedGameToken":"token-tlmn-timeout-version",
            "expectedTurnVersion":version,
            "expectedPlayedCount":played
        });
        assert!(!store.execute("validate_turn_timeout", old_ticket.clone()).unwrap().is_null());

        let mut changed = store.execute("get", json!({"threadId":"tlmn-timeout-version"})).unwrap();
        changed["turnUid"] = json!("p2");
        store.execute("replace", json!({"threadId":"tlmn-timeout-version","room":changed})).unwrap();
        let mut returned = store.execute("get", json!({"threadId":"tlmn-timeout-version"})).unwrap();
        returned["turnUid"] = json!(uid);
        store.execute("replace", json!({"threadId":"tlmn-timeout-version","room":returned})).unwrap();

        let current = store.execute("get", json!({"threadId":"tlmn-timeout-version"})).unwrap();
        assert_eq!(text(&current, "turnUid"), uid);
        assert_eq!(integer(&current, "playedCount", -1), played);
        assert!(integer(&current, "_turnVersion", -1) > version);
        assert!(store.execute("validate_turn_timeout", old_ticket.clone()).unwrap().is_null());

        let stale_action = store.execute("timeout", json!({
            "threadId":"tlmn-timeout-version",
            "uid":uid,
            "expectedRoomId":"12345",
            "expectedGameToken":"token-tlmn-timeout-version",
            "expectedTurnVersion":version,
            "expectedPlayedCount":played
        })).unwrap();
        assert_eq!(stale_action["code"], "NO_TURN");
    }

    #[test]
    fn lobby_timeout_rejects_a_recreated_room_with_same_code_and_new_token() {
        let mut store = TlmnServiceStore::default();
        create(&mut store, "tlmn-lobby-version", "12345");
        let old = store.execute("get", json!({"threadId":"tlmn-lobby-version"})).unwrap();
        let old_ticket = json!({
            "threadId":"tlmn-lobby-version",
            "expectedRoomId":"12345",
            "expectedGameToken":text(&old,"gameToken"),
            "expectedCreatedAt":integer(&old,"createdAt",0)
        });
        assert!(!store.execute("validate_lobby_timeout", old_ticket.clone()).unwrap().is_null());

        store.execute("remove", json!({"threadId":"tlmn-lobby-version"})).unwrap();
        store.execute("create", json!({
            "threadId":"tlmn-lobby-version",
            "id":"12345",
            "gameToken":"fresh-tlmn-token",
            "owner":{"uid":"p1","name":"Player 1"},
            "now":2_000
        })).unwrap();
        assert!(store.execute("validate_lobby_timeout", old_ticket).unwrap().is_null());

        let valid = store.execute("validate_lobby_timeout", json!({
            "threadId":"tlmn-lobby-version",
            "expectedRoomId":"12345",
            "expectedGameToken":"fresh-tlmn-token",
            "expectedCreatedAt":2_000
        })).unwrap();
        assert_eq!(valid["gameToken"], "fresh-tlmn-token");
    }

    #[test]
    fn creates_unique_room_codes_and_uuid_tokens_inside_rust() {
        let mut store = TlmnServiceStore::default();
        let mut codes = HashSet::new();
        let mut tokens = HashSet::new();
        for index in 0..32 {
            let thread_id = format!("tlmn-generated-{index}");
            let result = store.execute("create", json!({
                "threadId": thread_id,
                "owner": {"uid": format!("owner-{index}"), "name": "Owner"},
                "now": 1_000_i64 + index as i64
            })).unwrap();
            assert_eq!(result["ok"], true);
            let room = &result["state"];
            let code = text(room, "id");
            let token = text(room, "gameToken");
            assert!(valid_code(&code));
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
    fn creates_and_joins_room_with_ai_and_previous_winner_metadata() {
        let mut store = TlmnServiceStore::default();
        let created = create(&mut store, "tlmn-a", "12345");
        assert_eq!(created["ok"], true);
        assert_eq!(created["state"]["status"], "waiting");
        assert_eq!(created["state"]["gameToken"], "token-tlmn-a");
        let joined = store.execute("join", json!({
            "threadId":"tlmn-a","code":"12345",
            "player":{"uid":"ai:1","name":"Robot","ai":true}
        })).unwrap();
        assert_eq!(joined["ok"], true);
        assert_eq!(joined["state"]["players"][1]["ai"], true);
        assert_eq!(joined["state"]["players"].as_array().unwrap().len(), 2);
        assert_eq!(store.execute("get_by_code", json!({"code":"12345"})).unwrap()["threadId"], "tlmn-a");
    }

    #[test]
    fn updates_bet_and_mode_only_for_the_waiting_owner() {
        let mut store = TlmnServiceStore::default();
        create(&mut store, "tlmn-b", "12346");
        assert_eq!(store.execute("update_bet", json!({
            "threadId":"tlmn-b","uid":"p1","value":8000
        })).unwrap()["room"]["bet"], 8000);
        assert_eq!(store.execute("update_bet", json!({
            "threadId":"tlmn-b","uid":"p2","value":9000
        })).unwrap()["code"], "NOT_OWNER");
        assert_eq!(store.execute("update_mode", json!({
            "threadId":"tlmn-b","uid":"p1","mode":"demla"
        })).unwrap()["room"]["mode"], "demla");
        assert_eq!(store.execute("update_mode", json!({
            "threadId":"tlmn-b","uid":"p1","mode":"bad"
        })).unwrap()["code"], "INVALID_MODE");
    }

    #[test]
    fn replace_preserves_wallet_and_message_metadata_verbatim() {
        let mut store = TlmnServiceStore::default();
        create(&mut store, "tlmn-c", "12347");
        let mut room = store.execute("get", json!({"threadId":"tlmn-c"})).unwrap();
        room["reservePerPlayer"] = json!(500000);
        room["locked"] = json!({"p1":500000});
        room["lockPending"] = json!({"p2":{"amount":500000,"transactionId":"pending-a"}});
        room["messageCards"] = json!({"group":[{"msgId":"m","cliMsgId":"c"}],"private":{"p1":[]}});
        room["practice"] = json!(true);
        room["practiceWinnerUid"] = json!("p1");
        store.execute("replace", json!({"threadId":"tlmn-c","room":room})).unwrap();
        let serialized = store.execute("serialize", json!({"threadId":"tlmn-c"})).unwrap();
        assert_eq!(serialized["reservePerPlayer"], 500000);
        assert_eq!(serialized["lockPending"]["p2"]["transactionId"], "pending-a");
        assert_eq!(serialized["messageCards"]["group"][0]["msgId"], "m");
        assert_eq!(serialized["practiceWinnerUid"], "p1");
    }

    #[test]
    fn reset_to_waiting_keeps_room_identity_and_wallet_metadata() {
        let mut store = TlmnServiceStore::default();
        create(&mut store, "tlmn-d", "12348");
        let mut room = store.execute("get", json!({"threadId":"tlmn-d"})).unwrap();
        room["status"] = json!("playing");
        room["reservePerPlayer"] = json!(123456);
        room["locked"] = json!({"p1":123456});
        room["hands"] = json!({"p1":[]});
        room["activeUids"] = json!(["p1"]);
        room["turnUid"] = json!("p1");
        store.execute("replace", json!({"threadId":"tlmn-d","room":room})).unwrap();
        assert_eq!(store.execute("reset_to_waiting", json!({"threadId":"tlmn-d"})).unwrap(), true);
        let waiting = store.execute("get", json!({"threadId":"tlmn-d"})).unwrap();
        assert_eq!(waiting["status"], "waiting");
        assert_eq!(waiting["reservePerPlayer"], 123456);
        assert_eq!(waiting["locked"]["p1"], 123456);
        assert!(waiting["hands"].is_null());
    }

    #[test]
    fn leave_waiting_room_transfers_owner_and_removes_last_room() {
        let mut store = TlmnServiceStore::default();
        create(&mut store, "tlmn-leave-waiting", "12380");
        store.execute("join", json!({
            "threadId":"tlmn-leave-waiting","code":"12380",
            "player":{"uid":"p2","name":"Player 2"}
        })).unwrap();

        let left = store.execute("leave", json!({
            "threadId":"tlmn-leave-waiting","uid":"p1","now":100
        })).unwrap();
        assert_eq!(left["ok"], true);
        assert_eq!(left["forfeited"], false);
        assert_eq!(left["state"]["ownerId"], "p2");
        assert_eq!(left["state"]["ownerName"], "Player 2");
        assert_eq!(left["state"]["players"].as_array().unwrap().len(), 1);

        let last = store.execute("leave", json!({
            "threadId":"tlmn-leave-waiting","uid":"p2","now":200
        })).unwrap();
        assert_eq!(last["ok"], true);
        assert_eq!(last["empty"], true);
        assert_eq!(store.execute("get", json!({"threadId":"tlmn-leave-waiting"})).unwrap(), Value::Null);
        assert_eq!(store.execute("get_by_code", json!({"code":"12380"})).unwrap(), Value::Null);
    }

    #[test]
    fn leave_playing_leader_resets_trick_and_transfers_owner() {
        let mut store = TlmnServiceStore::default();
        make_playing(&mut store, "tlmn-leave-leader", "12381", &["p1","p2","p3"]);
        let mut room = store.execute("get", json!({"threadId":"tlmn-leave-leader"})).unwrap();
        room["ownerId"] = json!("p1");
        room["ownerName"] = json!("p1");
        room["turnUid"] = json!("p2");
        room["lastPlayerUid"] = json!("p1");
        room["passed"] = json!(["p2"]);
        store.execute("replace", json!({"threadId":"tlmn-leave-leader","room":room})).unwrap();

        let left = store.execute("leave", json!({
            "threadId":"tlmn-leave-leader","uid":"p1","now":300
        })).unwrap();
        assert_eq!(left["ok"], true);
        assert_eq!(left["forfeited"], true);
        assert_eq!(left["state"]["ownerId"], "p2");
        assert_eq!(left["state"]["turnUid"], "p2");
        assert!(left["state"]["currentCombo"].is_null());
        assert!(left["state"]["lastPlay"].is_null());
        assert!(left["state"]["lastPlayerUid"].is_null());
        assert_eq!(left["state"]["passed"].as_array().unwrap().len(), 0);
        assert_eq!(left["state"]["forfeitUids"][0], "p1");
    }

    #[test]
    fn leave_after_pass_completes_trick_and_last_forfeit_finishes_room() {
        let mut store = TlmnServiceStore::default();
        make_playing(&mut store, "tlmn-leave-pass-cycle", "12382", &["p1","p2","p3"]);
        let mut room = store.execute("get", json!({"threadId":"tlmn-leave-pass-cycle"})).unwrap();
        room["turnUid"] = json!("p3");
        room["passed"] = json!(["p2"]);
        room["lastPlayerUid"] = json!("p1");
        room["currentCombo"] = json!({
            "type":"single","length":1,"mainRank":3,
            "cards":[{"rank":3,"suit":"b","id":"3b"}]
        });
        room["lastPlay"] = json!({"uid":"p1","cards":[{"rank":3,"suit":"b","id":"3b"}]});
        store.execute("replace", json!({"threadId":"tlmn-leave-pass-cycle","room":room})).unwrap();

        let left = store.execute("leave", json!({
            "threadId":"tlmn-leave-pass-cycle","uid":"p3","now":400
        })).unwrap();
        assert_eq!(left["ok"], true);
        assert_eq!(left["forfeited"], true);
        assert!(left["state"]["currentCombo"].is_null());
        assert!(left["state"]["lastPlay"].is_null());
        assert_eq!(left["state"]["turnUid"], "p1");
        assert_eq!(left["state"]["passed"].as_array().unwrap().len(), 0);

        let last = store.execute("leave", json!({
            "threadId":"tlmn-leave-pass-cycle","uid":"p2","now":500
        })).unwrap();
        assert_eq!(last["ok"], true);
        assert_eq!(last["finished"], true);
        assert_eq!(last["state"]["status"], "finished");
        assert_eq!(last["state"]["settlement"]["winnerUid"], "p1");
        assert_eq!(last["state"]["forfeitUids"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn leave_rejects_non_players_and_finished_rooms() {
        let mut store = TlmnServiceStore::default();
        create(&mut store, "tlmn-leave-guards", "12383");
        assert_eq!(store.execute("leave", json!({
            "threadId":"tlmn-leave-guards","uid":"outsider"
        })).unwrap()["code"], "NOT_PLAYER");
        let mut room = store.execute("get", json!({"threadId":"tlmn-leave-guards"})).unwrap();
        room["status"] = json!("finished");
        store.execute("replace", json!({"threadId":"tlmn-leave-guards","room":room})).unwrap();
        assert_eq!(store.execute("leave", json!({
            "threadId":"tlmn-leave-guards","uid":"p1"
        })).unwrap()["code"], "NOT_PLAYING");
    }

    fn make_playing(store: &mut TlmnServiceStore, thread: &str, code: &str, players: &[&str]) {
        create(store, thread, code);
        for (index, uid) in players.iter().enumerate().skip(1) {
            store.execute("join", json!({
                "threadId":thread,"code":code,
                "player":{"uid":uid,"name":format!("Player {index}")}
            })).unwrap();
        }
        let room_players: Vec<Value> = players.iter().map(|uid| json!({"uid":uid,"name":uid})).collect();
        let active: Vec<&str> = players.to_vec();
        let mut room = store.execute("get", json!({"threadId":thread})).unwrap();
        room["status"] = json!("playing");
        room["players"] = json!(room_players);
        room["activeUids"] = json!(active);
        room["turnUid"] = json!(players[1]);
        room["lastPlayerUid"] = json!(players[0]);
        room["currentCombo"] = json!({
            "type":"single","length":1,"mainRank":3,
            "cards":[{"rank":3,"suit":"b","id":"3b"}]
        });
        room["lastPlay"] = json!({
            "uid":players[0],"name":players[0],
            "cards":[{"rank":3,"suit":"b","id":"3b"}]
        });
        store.execute("replace", json!({"threadId":thread,"room":room})).unwrap();
    }

    fn prepare_playing_room(store: &mut TlmnServiceStore, thread: &str, code: &str) -> Value {
        create(store, thread, code);
        store.execute("join", json!({"threadId":thread,"code":code,"player":{"uid":"p2","name":"P2"}})).unwrap();
        let mut room = store.execute("get", json!({"threadId":thread})).unwrap();
        room["status"] = json!("playing");
        room["activeUids"] = json!(["p1","p2"]);
        room["hands"] = json!({
            "p1":[{"rank":3,"suit":"b","id":"3b"},{"rank":5,"suit":"b","id":"5b"},{"rank":5,"suit":"ch","id":"5ch"}],
            "p2":[{"rank":4,"suit":"b","id":"4b"},{"rank":6,"suit":"b","id":"6b"},{"rank":6,"suit":"ch","id":"6ch"}]
        });
        room["turnUid"] = json!("p1");
        room["lastPlayerUid"] = Value::Null;
        room["currentCombo"] = Value::Null;
        room["passed"] = json!([]);
        room["trickParticipants"] = json!([]);
        room["finishOrder"] = json!([]);
        room["forfeitUids"] = json!([]);
        room["chopEvents"] = json!([]);
        room["playedCount"] = json!(0);
        store.execute("replace", json!({"threadId":thread,"room":room})).unwrap();
        room
    }

    #[test]
    fn play_validates_cards_and_updates_hand_turn_and_combo() {
        let mut store = TlmnServiceStore::default();
        prepare_playing_room(&mut store, "tlmn-play", "12360");
        let played = store.execute("play", json!({
            "threadId":"tlmn-play","uid":"p1",
            "cards":[{"rank":3,"suit":"b","id":"3b"}]
        })).unwrap();
        assert_eq!(played["ok"], true);
        assert_eq!(played["combo"]["type"], "single");
        assert_eq!(played["handCount"], 2);
        assert_eq!(played["state"]["turnUid"], "p2");
        assert_eq!(played["state"]["hands"]["p1"].as_array().unwrap().len(), 2);
        assert_eq!(played["state"]["lastPlay"]["uid"], "p1");
        assert_eq!(store.execute("play", json!({
            "threadId":"tlmn-play","uid":"p2",
            "cards":[{"rank":6,"suit":"b","id":"6b"}]
        })).unwrap()["ok"], true);
    }

    #[test]
    fn play_rejects_invalid_turn_combo_and_passed_user_without_four_pair_run() {
        let mut store = TlmnServiceStore::default();
        prepare_playing_room(&mut store, "tlmn-play-checks", "12361");
        assert_eq!(store.execute("play", json!({"threadId":"tlmn-play-checks","uid":"p2","cards":[{"rank":4,"suit":"b","id":"4b"}]})).unwrap()["code"], "NOT_TURN");
        let mut room = store.execute("get", json!({"threadId":"tlmn-play-checks"})).unwrap();
        room["passed"] = json!(["p1"]);
        store.execute("replace", json!({"threadId":"tlmn-play-checks","room":room})).unwrap();
        assert_eq!(store.execute("play", json!({"threadId":"tlmn-play-checks","uid":"p1","cards":[{"rank":3,"suit":"b","id":"3b"}]})).unwrap()["code"], "ALREADY_PASSED");
    }

    #[test]
    fn three_spades_thoi_finishes_without_adding_a_chop_chain_event() {
        let mut store = TlmnServiceStore::default();
        prepare_playing_room(&mut store, "tlmn-play-chop", "12362");
        let mut room = store.execute("get", json!({"threadId":"tlmn-play-chop"})).unwrap();
        room["hands"]["p1"] = json!([{"rank":3,"suit":"b","id":"3b"}]);
        room["hands"]["p2"] = json!([
            {"rank":4,"suit":"b","id":"4b"},{"rank":4,"suit":"ch","id":"4ch"},
            {"rank":4,"suit":"r","id":"4r"},{"rank":4,"suit":"c","id":"4c"}
        ]);
        room["currentCombo"] = json!({
            "type":"single","length":1,"mainRank":15,
            "cards":[{"rank":15,"suit":"b","id":"15b"}]
        });
        room["lastPlay"] = json!({"uid":"p1","cards":[{"rank":15,"suit":"b","id":"15b"}]});
        room["lastPlayerUid"] = json!("p1");
        room["turnUid"] = json!("p2");
        store.execute("replace", json!({"threadId":"tlmn-play-chop","room":room})).unwrap();

        let thoi = store.execute("play", json!({
            "threadId":"tlmn-play-chop","uid":"p2",
            "cards":[
              {"rank":4,"suit":"b","id":"4b"},{"rank":4,"suit":"ch","id":"4ch"},
              {"rank":4,"suit":"r","id":"4r"},{"rank":4,"suit":"c","id":"4c"}
            ]
        })).unwrap();
        assert_eq!(thoi["finishReason"], "threeSpadesThoi");
        assert_eq!(thoi["threeSpadesThoiUid"], "p1");
        assert_eq!(thoi["threeSpadesRescuerUid"], "p2");
        assert_eq!(thoi["state"]["forfeitUids"][0], "p1");
        assert_eq!(thoi["state"]["finishOrder"][0], "p2");
        assert_eq!(thoi["state"]["chopEvents"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn ordinary_four_kind_chopping_a_two_records_the_chop_amount() {
        let mut store = TlmnServiceStore::default();
        prepare_playing_room(&mut store, "tlmn-play-normal-chop", "12363");
        let mut room = store.execute("get", json!({"threadId":"tlmn-play-normal-chop"})).unwrap();
        room["hands"]["p1"] = json!([
            {"rank":3,"suit":"b","id":"3b"},{"rank":8,"suit":"b","id":"8b"}
        ]);
        room["hands"]["p2"] = json!([
            {"rank":4,"suit":"b","id":"4b"},{"rank":4,"suit":"ch","id":"4ch"},
            {"rank":4,"suit":"r","id":"4r"},{"rank":4,"suit":"c","id":"4c"}
        ]);
        room["currentCombo"] = json!({
            "type":"single","length":1,"mainRank":15,
            "cards":[{"rank":15,"suit":"b","id":"15b"}]
        });
        room["lastPlay"] = json!({"uid":"p1","cards":[{"rank":15,"suit":"b","id":"15b"}]});
        room["lastPlayerUid"] = json!("p1");
        room["turnUid"] = json!("p2");
        store.execute("replace", json!({"threadId":"tlmn-play-normal-chop","room":room})).unwrap();

        let result = store.execute("play", json!({
            "threadId":"tlmn-play-normal-chop","uid":"p2",
            "cards":[
              {"rank":4,"suit":"b","id":"4b"},{"rank":4,"suit":"ch","id":"4ch"},
              {"rank":4,"suit":"r","id":"4r"},{"rank":4,"suit":"c","id":"4c"}
            ]
        })).unwrap();
        assert_eq!(result["finishReason"], "emptyHand");
        assert_eq!(result["state"]["chopEvents"][0]["amount"], 15000);
        assert_eq!(result["state"]["chopEvents"][0]["reason"], "chop-chain");
    }

    #[test]
    fn start_transitions_a_valid_deal_and_keeps_wallet_metadata() {
        let mut store = TlmnServiceStore::default();
        create(&mut store, "tlmn-start", "12370");
        store.execute("join", json!({
            "threadId":"tlmn-start","code":"12370","player":{"uid":"p2","name":"P2"}
        })).unwrap();
        let deal = super::super::tlmn_deal_cards_inner(
            &["p1".to_string(), "p2".to_string()], &vec![0.37; 52]
        ).unwrap();
        let mut room = store.execute("get", json!({"threadId":"tlmn-start"})).unwrap();
        room["reservePerPlayer"] = json!(900000);
        room["locked"] = json!({"p1":900000,"p2":900000});
        store.execute("replace", json!({"threadId":"tlmn-start","room":room})).unwrap();

        let started = store.execute("start", json!({
            "threadId":"tlmn-start","uid":"p1",
            "hands":deal["hands"],
            "remainingDeck":deal["remainingDeck"],
            "firstPlayerId":"p2",
            "now":1234
        })).unwrap();
        assert_eq!(started["ok"], true);
        assert_eq!(started["finished"], false);
        assert_eq!(started["state"]["status"], "playing");
        assert_eq!(started["state"]["turnUid"], "p2");
        assert_eq!(started["state"]["deckLeft"], 26);
        assert_eq!(started["state"]["hands"]["p1"].as_array().unwrap().len(), 13);
        assert_eq!(started["state"]["hands"]["p2"].as_array().unwrap().len(), 13);
        assert_eq!(started["state"]["reservePerPlayer"], 900000);
        assert_eq!(started["state"]["locked"]["p1"], 900000);
    }

    #[test]
    fn start_rejects_non_owner_countdown_and_invalid_deal() {
        let mut store = TlmnServiceStore::default();
        create(&mut store, "tlmn-start-guards", "12371");
        store.execute("join", json!({
            "threadId":"tlmn-start-guards","code":"12371","player":{"uid":"p2","name":"P2"}
        })).unwrap();
        let deal = super::super::tlmn_deal_cards_inner(
            &["p1".to_string(), "p2".to_string()], &vec![0.31; 52]
        ).unwrap();
        let payload = json!({
            "threadId":"tlmn-start-guards","uid":"p1",
            "hands":deal["hands"],"remainingDeck":deal["remainingDeck"],
            "firstPlayerId":deal["firstPlayerId"]
        });
        let mut non_owner = payload.clone();
        non_owner["uid"] = json!("p2");
        assert_eq!(store.execute("start", non_owner).unwrap()["code"], "NOT_OWNER");
        let mut room = store.execute("get", json!({"threadId":"tlmn-start-guards"})).unwrap();
        room["startCountdownAt"] = json!(5555);
        store.execute("replace", json!({"threadId":"tlmn-start-guards","room":room})).unwrap();
        assert_eq!(store.execute("start", payload.clone()).unwrap()["code"], "STARTING");
        let mut room = store.execute("get", json!({"threadId":"tlmn-start-guards"})).unwrap();
        room["startCountdownAt"] = Value::Null;
        store.execute("replace", json!({"threadId":"tlmn-start-guards","room":room})).unwrap();
        let mut invalid = payload;
        invalid["remainingDeck"] = json!([]);
        assert_eq!(store.execute("start", invalid).unwrap()["code"], "INVALID_DEAL");
    }

    #[test]
    fn start_detects_white_hand_and_preserves_priority_in_rust() {
        let mut store = TlmnServiceStore::default();
        create(&mut store, "tlmn-start-white", "12372");
        store.execute("join", json!({
            "threadId":"tlmn-start-white","code":"12372","player":{"uid":"p2","name":"P2"}
        })).unwrap();
        let canonical = super::super::tlmn_create_deck_inner();
        let dragon: Vec<crate::SamCard> = (3..=14).map(|rank| {
            canonical.iter().find(|card| card.rank == rank as f64 && card.suit == "b").unwrap().clone()
        }).chain(std::iter::once(canonical.iter().find(|card| card.rank == 15.0 && card.suit == "c").unwrap().clone())).collect();
        let used: HashSet<String> = dragon.iter().map(|card| card.id.clone()).collect();
        let rest: Vec<crate::SamCard> = canonical.into_iter().filter(|card| !used.contains(&card.id)).collect();
        let p2: Vec<crate::SamCard> = rest[..13].to_vec();
        let remaining: Vec<crate::SamCard> = rest[13..].to_vec();
        let hands = json!({
            "p1":crate::sam_cards_to_value(&dragon),
            "p2":crate::sam_cards_to_value(&p2)
        });
        let result = store.execute("start", json!({
            "threadId":"tlmn-start-white","uid":"p1",
            "hands":hands,
            "remainingDeck":crate::sam_cards_to_value(&remaining),
            "firstPlayerId":"p2","now":999
        })).unwrap();
        assert_eq!(result["finishWhiteHand"], true);
        assert_eq!(result["whiteHand"]["uid"], "p1");
        assert_eq!(result["whiteHand"]["type"], "dragonStraight");
        assert_eq!(result["state"]["finishOrder"][0], "p1");
    }

    #[test]
    fn pass_transition_clears_trick_and_returns_turn_to_leader() {
        let mut store = TlmnServiceStore::default();
        make_playing(&mut store, "tlmn-pass", "12350", &["p1","p2"]);
        let result = store.execute("pass", json!({"threadId":"tlmn-pass","uid":"p2"})).unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["roundCleared"], true);
        assert_eq!(result["state"]["turnUid"], "p1");
        assert!(result["state"]["currentCombo"].is_null());
        assert!(result["state"]["lastPlay"].is_null());
        assert_eq!(result["state"]["passed"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn pass_rotates_turn_and_records_three_spades_block_participant() {
        let mut store = TlmnServiceStore::default();
        make_playing(&mut store, "tlmn-pass-block", "12351", &["p1","p2","p3"]);
        let mut room = store.execute("get", json!({"threadId":"tlmn-pass-block"})).unwrap();
        room["threeSpadesAttemptUid"] = json!("p1");
        room["threeSpadesBlockedByUid"] = json!("p3");
        room["threeSpadesBlockEvents"] = json!([]);
        room["turnUid"] = json!("p2");
        store.execute("replace", json!({"threadId":"tlmn-pass-block","room":room})).unwrap();

        let first = store.execute("pass", json!({"threadId":"tlmn-pass-block","uid":"p2"})).unwrap();
        assert_eq!(first["ok"], true);
        assert_eq!(first["roundCleared"], false);
        assert_eq!(first["state"]["turnUid"], "p3");
        assert_eq!(first["state"]["threeSpadesBlockEvents"][0]["from"], "p1");
        assert_eq!(first["state"]["threeSpadesBlockEvents"][0]["to"], "p2");
        assert_eq!(first["state"]["threeSpadesBlockEvents"][0]["amount"], 130000);
    }

    #[test]
    fn pass_rejects_lead_and_preserves_three_spades_finish_signal() {
        let mut store = TlmnServiceStore::default();
        make_playing(&mut store, "tlmn-pass-special", "12352", &["p1","p2"]);
        let mut room = store.execute("get", json!({"threadId":"tlmn-pass-special"})).unwrap();
        room["turnUid"] = json!("p1");
        store.execute("replace", json!({"threadId":"tlmn-pass-special","room":room})).unwrap();
        assert_eq!(store.execute("pass", json!({"threadId":"tlmn-pass-special","uid":"p1"})).unwrap()["code"], "LEADER_CANNOT_PASS");

        let mut room = store.execute("get", json!({"threadId":"tlmn-pass-special"})).unwrap();
        room["threeSpadesFinisherUid"] = json!("p1");
        room["turnUid"] = json!("p2");
        store.execute("replace", json!({"threadId":"tlmn-pass-special","room":room})).unwrap();
        let result = store.execute("pass", json!({"threadId":"tlmn-pass-special","uid":"p2"})).unwrap();
        assert_eq!(result["finishThreeSpades"], true);
        assert_eq!(result["state"]["threeSpadesFinisherUid"], "p1");
    }

    #[test]
    fn room_codes_are_unique_across_groups_and_removed_on_delete() {
        let mut store = TlmnServiceStore::default();
        create(&mut store, "tlmn-e", "12349");
        let collision = store.execute("create", json!({
            "threadId":"tlmn-f","id":"12349","owner":{"uid":"p2"}
        })).unwrap();
        assert_eq!(collision["code"], "CODE_COLLISION");
        store.execute("remove", json!({"threadId":"tlmn-e"})).unwrap();
        assert_eq!(store.execute("get_by_code", json!({"code":"12349"})).unwrap(), Value::Null);
    }

    #[test]
    fn leftover_penalty_matches_four_pair_run_using_two_cards_from_a_triple() {
        let hand = vec![
            super::super::SamCard { rank: 3.0, suit: "b".into(), id: "3b".into() },
            super::super::SamCard { rank: 3.0, suit: "ch".into(), id: "3ch".into() },
            super::super::SamCard { rank: 3.0, suit: "r".into(), id: "3r".into() },
            super::super::SamCard { rank: 4.0, suit: "b".into(), id: "4b".into() },
            super::super::SamCard { rank: 4.0, suit: "ch".into(), id: "4ch".into() },
            super::super::SamCard { rank: 5.0, suit: "b".into(), id: "5b".into() },
            super::super::SamCard { rank: 5.0, suit: "ch".into(), id: "5ch".into() },
            super::super::SamCard { rank: 6.0, suit: "b".into(), id: "6b".into() },
            super::super::SamCard { rank: 6.0, suit: "ch".into(), id: "6ch".into() },
            super::super::SamCard { rank: 8.0, suit: "b".into(), id: "8b".into() },
            super::super::SamCard { rank: 9.0, suit: "b".into(), id: "9b".into() },
            super::super::SamCard { rank: 10.0, suit: "b".into(), id: "10b".into() },
            super::super::SamCard { rank: 11.0, suit: "b".into(), id: "11b".into() },
        ];
        assert_eq!(leftover_penalty(&hand, 1_000, true), 17_000);
        assert_eq!(leftover_penalty(&hand, 1_000, false), 12_000);
    }

    #[test]
    fn finish_transition_calculates_and_persists_rust_settlement() {
        let mut store = TlmnServiceStore::default();
        create(&mut store, "tlmn-finish", "12373");
        store.execute("join", json!({
            "threadId":"tlmn-finish","code":"12373","player":{"uid":"p2","name":"Player 2"}
        })).unwrap();
        let mut room = store.execute("get", json!({"threadId":"tlmn-finish"})).unwrap();
        room["bet"] = json!(1_000);
        room["status"] = json!("playing");
        room["activeUids"] = json!(["p2"]);
        room["finishOrder"] = json!(["p1"]);
        room["hands"] = json!({
            "p1": [],
            "p2": [{"rank":3,"suit":"b","id":"3b"}]
        });
        store.execute("replace", json!({"threadId":"tlmn-finish","room":room})).unwrap();

        let finished = store.execute("finish", json!({
            "threadId":"tlmn-finish","now":9_999
        })).unwrap();
        assert_eq!(finished["ok"], true);
        assert_eq!(finished["state"]["status"], "finished");
        assert_eq!(finished["state"]["finishedAt"], 9_999);
        assert_eq!(finished["results"][0]["uid"], "p1");
        assert_eq!(finished["results"][1]["cardsLeft"], 1);
        assert_eq!(finished["settlement"]["winnerUid"], "p1");
        assert_eq!(finished["settlement"]["transfers"][0]["from"], "p2");
        assert_eq!(finished["settlement"]["transfers"][0]["amount"], 1_000);
        assert_eq!(finished["settlement"]["net"]["p1"], 1_000);
        assert_eq!(finished["settlement"]["net"]["p2"], -1_000);

        let next = store.execute("create", json!({
            "threadId":"tlmn-finish","id":"12374",
            "gameToken":"next-round","owner":{"uid":"p1"}
        })).unwrap();
        assert_eq!(next["state"]["previousWinnerUid"], "p1");
    }

    #[test]
    fn restoring_finished_room_rehydrates_previous_winner_for_the_next_round() {
        let thread = "tlmn-restore-previous-winner";
        let mut original = TlmnServiceStore::default();
        create(&mut original, thread, "12389");
        original.execute("join", json!({
            "threadId":thread,
            "code":"12389",
            "player":{"uid":"p2","name":"Player 2"}
        })).unwrap();

        let mut room = original.execute("get", json!({"threadId":thread})).unwrap();
        room["bet"] = json!(1_000);
        room["status"] = json!("playing");
        room["activeUids"] = json!(["p2"]);
        room["finishOrder"] = json!(["p1"]);
        room["hands"] = json!({
            "p1": [],
            "p2": [{"rank":3,"suit":"b","id":"3b"}]
        });
        original.execute("replace", json!({"threadId":thread,"room":room})).unwrap();

        let finished = original.execute("finish", json!({
            "threadId":thread,"now":9_999
        })).unwrap();
        assert_eq!(finished["settlement"]["winnerUid"], "p1");

        let saved = original.execute("serialize", json!({"threadId":thread})).unwrap();
        let mut restarted = TlmnServiceStore::default();
        let restored = restarted.execute("restore", json!({
            "threadId":thread,"room":saved,"now":10_000
        })).unwrap();
        assert_eq!(restored["settlement"]["winnerUid"], "p1");

        let next = restarted.execute("create", json!({
            "threadId":thread,
            "id":"12390",
            "gameToken":"next-round",
            "owner":{"uid":"p1","name":"Player 1"},
            "now":10_100
        })).unwrap();
        assert_eq!(next["state"]["previousWinnerUid"], "p1");
        restarted.execute("join", json!({
            "threadId":thread,
            "code":"12390",
            "player":{"uid":"p2","name":"Player 2"}
        })).unwrap();

        let player_ids = vec!["p1".to_string(), "p2".to_string()];
        let deal = super::super::tlmn_deal_cards_inner(&player_ids, &vec![0.37; 52]).unwrap();
        let started = restarted.execute("start", json!({
            "threadId":thread,
            "uid":"p1",
            "hands":deal["hands"],
            "remainingDeck":deal["remainingDeck"],
            "firstPlayerId":"p2",
            "now":10_200
        })).unwrap();
        assert_eq!(started["ok"], true);
        assert_eq!(started["finished"], false);
        assert_eq!(started["state"]["previousWinnerUid"], "p1");
        assert_eq!(started["state"]["turnUid"], "p1");
    }

    #[test]
    fn turn_timeout_ticket_rejects_early_and_replaced_callbacks() {
        let mut store = TlmnServiceStore::default();
        prepare_playing_room(&mut store, "tlmn-turn-deadline", "12375");
        let first = store.execute("schedule_turn_timeout", json!({
            "threadId":"tlmn-turn-deadline","now":10_000,"timeoutMs":60_000
        })).unwrap();
        assert_eq!(first["deadlineAt"], 70_000);

        let early = store.execute("validate_turn_timeout", json!({
            "threadId":"tlmn-turn-deadline",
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
            "threadId":"tlmn-turn-deadline","now":20_000,"timeoutMs":60_000
        })).unwrap();
        assert_ne!(first["timeoutToken"], second["timeoutToken"]);
        let stale = store.execute("validate_turn_timeout", json!({
            "threadId":"tlmn-turn-deadline",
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
            "threadId":"tlmn-turn-deadline",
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
        let mut store = TlmnServiceStore::default();
        create(&mut store, "tlmn-lobby-deadline", "12376");
        let first = store.execute("schedule_lobby_timeout", json!({
            "threadId":"tlmn-lobby-deadline","now":10_000,"timeoutMs":60_000
        })).unwrap();
        assert_eq!(first["deadlineAt"], 70_000);

        let early = store.execute("validate_lobby_timeout", json!({
            "threadId":"tlmn-lobby-deadline",
            "expectedRoomId":first["expectedRoomId"],
            "expectedGameToken":first["expectedGameToken"],
            "expectedCreatedAt":first["expectedCreatedAt"],
            "expectedDeadlineAt":first["deadlineAt"],
            "expectedTimeoutToken":first["timeoutToken"],
            "now":69_999
        })).unwrap();
        assert!(early.is_null());

        let second = store.execute("schedule_lobby_timeout", json!({
            "threadId":"tlmn-lobby-deadline","now":20_000,"timeoutMs":60_000
        })).unwrap();
        assert_ne!(first["timeoutToken"], second["timeoutToken"]);
        let stale = store.execute("validate_lobby_timeout", json!({
            "threadId":"tlmn-lobby-deadline",
            "expectedRoomId":first["expectedRoomId"],
            "expectedGameToken":first["expectedGameToken"],
            "expectedCreatedAt":first["expectedCreatedAt"],
            "expectedDeadlineAt":first["deadlineAt"],
            "expectedTimeoutToken":first["timeoutToken"],
            "now":70_000
        })).unwrap();
        assert!(stale.is_null());

        let valid = store.execute("validate_lobby_timeout", json!({
            "threadId":"tlmn-lobby-deadline",
            "expectedRoomId":second["expectedRoomId"],
            "expectedGameToken":second["expectedGameToken"],
            "expectedCreatedAt":second["expectedCreatedAt"],
            "expectedDeadlineAt":second["deadlineAt"],
            "expectedTimeoutToken":second["timeoutToken"],
            "now":80_000
        })).unwrap();
        assert_eq!(valid["status"], "waiting");
    }

}
