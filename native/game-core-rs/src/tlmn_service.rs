use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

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
    if text(room, "status") != "playing" { return fail("NO_GAME"); }
    if boolean(room, "cancelPending") { return fail("CANCEL_PENDING"); }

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

impl TlmnServiceStore {
    fn remove_room(&mut self, thread_id: &str) -> Option<Value> {
        let room = self.rooms_by_group.remove(thread_id)?;
        self.threads_by_code.remove(&text(&room, "id"));
        Some(room)
    }

    fn save_room(&mut self, room: Value) -> Value {
        let thread_id = text(&room, "threadId");
        let code = text(&room, "id");
        if !thread_id.is_empty() && valid_code(&code) {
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

                let id = text(&payload, "id").trim().to_string();
                if !valid_code(&id) || self.threads_by_code.contains_key(&id) {
                    return Ok(fail("CODE_COLLISION"));
                }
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
                    "gameToken": text(&payload, "gameToken"),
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
                    "settlementError": Value::Null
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
                let Some(room) = payload.get("room").cloned() else { return Ok(Value::Null); };
                if !valid_room_identity(&room, &thread_id) { return Ok(Value::Null); }
                let players = list(&room, "players");
                let player_ids: Vec<String> = players.iter().map(player_uid).collect();
                let unique: std::collections::HashSet<String> = player_ids.iter().cloned().collect();
                let status = text(&room, "status");
                if players.is_empty() || players.len() > 4 || unique.len() != players.len()
                    || !unique.contains(&text(&room, "ownerId"))
                    || !["waiting", "playing", "finished"].contains(&status.as_str())
                {
                    return Ok(Value::Null);
                }
                let code = text(&room, "id");
                if let Some(existing) = self.rooms_by_group.get(&thread_id) {
                    let old_code = text(existing, "id");
                    if old_code != code { self.threads_by_code.remove(&old_code); }
                }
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
}
