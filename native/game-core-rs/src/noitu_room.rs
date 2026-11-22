use getrandom::getrandom;
use serde_json::{json, Value};
use std::collections::HashMap;

const CODE_CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

pub const MAX_PLAYERS: usize = 8;

#[derive(Default)]
pub struct NoituRoomStore {
    rooms: HashMap<String, Value>,
    group_rooms: HashMap<String, String>,
}

fn text_field(value: &Value, key: &str, default: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or(default).to_string()
}

fn player_index(players: &[Value], uid: &str) -> Option<usize> {
    players.iter().position(|player| player.get("uid").and_then(Value::as_str) == Some(uid))
}

fn room_snapshot(room: &Value) -> Value {
    let mut result = room.clone();
    result["maxPlayers"] = json!(MAX_PLAYERS);
    result
}

impl NoituRoomStore {
    fn generate_room_code(&self) -> Result<String, String> {
        for _ in 0..16 {
            let mut bytes = [0_u8; 4];
            getrandom(&mut bytes).map_err(|error| {
                format!("không thể sinh mã phòng an toàn: {error}")
            })?;
            let code = bytes
                .iter()
                .map(|byte| CODE_CHARS[usize::from(*byte) % CODE_CHARS.len()] as char)
                .collect::<String>();
            if !self.rooms.contains_key(&code) {
                return Ok(code);
            }
        }
        Err("không tạo được mã phòng không trùng sau nhiều lần thử".to_string())
    }

    fn room_code_for_group(&self, thread_id: &str) -> Option<String> {
        self.group_rooms.get(thread_id).cloned()
    }

    fn room_for_group(&self, thread_id: &str) -> Option<Value> {
        let code = self.room_code_for_group(thread_id)?;
        self.rooms.get(&code).cloned()
    }

    fn save_room(&mut self, room: Value) {
        if let Some(code) = room.get("code").and_then(Value::as_str) {
            self.rooms.insert(code.to_string(), room);
        }
    }

    fn finish_room(&mut self, thread_id: &str) -> Option<Value> {
        let code = self.room_code_for_group(thread_id)?;
        let mut room = self.rooms.get(&code)?.clone();

        room["status"] = json!("finished");
        if room.get("game").is_some_and(Value::is_object) {
            room["game"]["status"] = json!("finished");
        }

        self.rooms.remove(&code);
        if self.group_rooms.get(thread_id).is_some_and(|current| current == &code) {
            self.group_rooms.remove(thread_id);
        }
        Some(room_snapshot(&room))
    }

    fn create(&mut self, payload: Value) -> Value {
        let thread_id = text_field(&payload, "threadId", "");
        let owner_id = text_field(&payload, "uid", "");
        if thread_id.is_empty() || owner_id.is_empty() {
            return json!({ "ok": false, "code": "INVALID_INPUT" });
        }

        if let Some(existing) = self.room_for_group(&thread_id) {
            if existing.get("status").and_then(Value::as_str) != Some("finished") {
                return json!({
                    "ok": false,
                    "code": "ROOM_EXISTS",
                    "room": room_snapshot(&existing)
                });
            }
        }

        let requested_code = text_field(&payload, "code", "").trim().to_uppercase();
        let code = if requested_code.is_empty() {
            match self.generate_room_code() {
                Ok(code) => code,
                Err(_) => return json!({ "ok": false, "code": "CODE_GENERATION_FAILED" }),
            }
        } else {
            requested_code
        };
        if self.rooms.contains_key(&code) {
            return json!({ "ok": false, "code": "CODE_COLLISION" });
        }

        let owner_name = text_field(&payload, "name", "Người chơi");
        let owner = json!({ "uid": owner_id, "name": owner_name, "points": 0 });
        let now = payload.get("now").cloned().unwrap_or_else(|| json!(0));
        let room = json!({
            "code": code,
            "threadId": thread_id,
            "ownerId": owner_id,
            "ownerName": owner_name,
            "status": "waiting",
            "players": [owner],
            "game": null,
            "createdAt": now,
            "startedAt": null
        });

        self.group_rooms.insert(thread_id, code.clone());
        self.rooms.insert(code, room.clone());
        json!({ "ok": true, "room": room_snapshot(&room) })
    }

    fn join(&mut self, payload: Value) -> Value {
        let code = text_field(&payload, "code", "").trim().to_uppercase();
        let thread_id = text_field(&payload, "threadId", "");
        let uid = text_field(&payload, "uid", "");
        let name = text_field(&payload, "name", "Người chơi");

        let Some(mut room) = self.rooms.get(&code).cloned() else {
            return json!({ "ok": false, "code": "ROOM_NOT_FOUND" });
        };
        if room.get("threadId").and_then(Value::as_str) != Some(thread_id.as_str()) {
            return json!({ "ok": false, "code": "WRONG_GROUP" });
        }
        if room.get("status").and_then(Value::as_str) != Some("waiting") {
            return json!({ "ok": false, "code": "NOT_WAITING" });
        }

        let mut players = room.get("players").and_then(Value::as_array).cloned().unwrap_or_default();
        if player_index(&players, &uid).is_some() {
            return json!({
                "ok": false,
                "code": "ALREADY_JOINED",
                "room": room_snapshot(&room)
            });
        }
        if players.len() >= MAX_PLAYERS {
            return json!({ "ok": false, "code": "FULL" });
        }

        let player = json!({ "uid": uid, "name": name, "points": 0 });
        players.push(player.clone());
        room["players"] = Value::Array(players);
        self.save_room(room.clone());
        json!({
            "ok": true,
            "player": player,
            "room": room_snapshot(&room)
        })
    }

    fn start(&mut self, payload: Value) -> Result<Value, String> {
        let thread_id = text_field(&payload, "threadId", "");
        let uid = text_field(&payload, "uid", "");
        let Some(mut room) = self.room_for_group(&thread_id) else {
            return Ok(json!({ "ok": false, "code": "NO_ROOM" }));
        };

        if room.get("status").and_then(Value::as_str) != Some("waiting") {
            return Ok(json!({
                "ok": false,
                "code": "NOT_WAITING",
                "room": room_snapshot(&room)
            }));
        }
        if room.get("ownerId").and_then(Value::as_str) != Some(uid.as_str()) {
            return Ok(json!({ "ok": false, "code": "NOT_OWNER" }));
        }

        let players = room.get("players").and_then(Value::as_array).cloned().unwrap_or_default();
        if players.len() < 2 {
            return Ok(json!({
                "ok": false,
                "code": "NEED_TWO_PLAYERS",
                "room": room_snapshot(&room)
            }));
        }

        let now = payload.get("now").cloned().unwrap_or_else(|| json!(0));
        let owner_id = text_field(&room, "ownerId", "");
        let owner_name = text_field(&room, "ownerName", "Player");
        let created = crate::noitu_session_operation_inner("create", json!({
            "threadId": thread_id,
            "ownerId": owner_id,
            "ownerName": owner_name,
            "startPhrase": payload.get("startPhrase").cloned().unwrap_or(Value::Null),
            "randomValue": payload.get("randomValue").cloned().unwrap_or(Value::Null),
            "now": now
        }))?;
        let mut game = created.get("session").cloned()
            .ok_or_else(|| "Rust Nối Từ không tạo được session".to_string())?;

        for player in &players {
            let player_id = text_field(player, "uid", "");
            if player_id == owner_id { continue; }
            let joined = crate::noitu_session_operation_inner("join", json!({
                "session": game,
                "uid": player_id,
                "name": text_field(player, "name", "Player")
            }))?;
            game = joined.get("session").cloned()
                .ok_or_else(|| "Rust Nối Từ không thêm được người chơi vào session".to_string())?;
        }

        room["game"] = game.clone();
        room["players"] = game.get("players").cloned().unwrap_or_else(|| json!([]));
        room["status"] = json!("active");
        room["startedAt"] = now;
        self.save_room(room.clone());

        Ok(json!({
            "ok": true,
            "room": room_snapshot(&room),
            "game": game
        }))
    }

    fn game_action(&mut self, operation: &str, payload: Value) -> Result<Value, String> {
        let thread_id = text_field(&payload, "threadId", "");
        let uid = text_field(&payload, "uid", "");
        let Some(mut room) = self.room_for_group(&thread_id) else {
            return Ok(json!({ "ok": false, "code": "NO_GAME" }));
        };
        if room.get("status").and_then(Value::as_str) != Some("active")
            || !room.get("game").is_some_and(Value::is_object)
        {
            return Ok(json!({ "ok": false, "code": "NO_GAME" }));
        }

        let mut session_payload = json!({
            "session": room["game"].clone(),
            "uid": uid
        });
        if operation == "play" {
            session_payload["value"] = payload.get("value").cloned().unwrap_or_else(|| json!(""));
            session_payload["now"] = payload.get("now").cloned().unwrap_or_else(|| json!(0));
        }

        let action = crate::noitu_session_operation_inner(operation, session_payload)?;
        let Some(updated_game) = action.get("session").cloned() else {
            return Err("Rust Nối Từ trả session không hợp lệ".to_string());
        };
        room["game"] = updated_game.clone();
        room["players"] = updated_game.get("players").cloned().unwrap_or_else(|| json!([]));
        if let Some(owner_id) = updated_game.get("ownerId") {
            room["ownerId"] = owner_id.clone();
        }
        if let Some(owner_name) = updated_game.get("ownerName") {
            room["ownerName"] = owner_name.clone();
        }
        self.save_room(room.clone());

        let mut result = action.get("result").cloned().unwrap_or_else(|| json!({ "ok": false, "code": "INVALID_RESULT" }));
        if let Some(object) = result.as_object_mut() {
            object.insert("room".to_string(), room_snapshot(&room));
        }
        Ok(result)
    }

    fn leave(&mut self, payload: Value) -> Result<Value, String> {
        let thread_id = text_field(&payload, "threadId", "");
        let uid = text_field(&payload, "uid", "");
        let Some(mut room) = self.room_for_group(&thread_id) else {
            return Ok(json!({ "ok": false, "code": "NO_ROOM" }));
        };

        let status = room.get("status").and_then(Value::as_str).unwrap_or("");
        if status == "waiting" {
            let mut players = room.get("players").and_then(Value::as_array).cloned().unwrap_or_default();
            let Some(index) = player_index(&players, &uid) else {
                return Ok(json!({ "ok": false, "code": "NOT_PLAYER" }));
            };
            let player = players.remove(index);
            if room.get("ownerId").and_then(Value::as_str) == Some(uid.as_str()) {
                if let Some(successor) = players.first() {
                    room["ownerId"] = successor.get("uid").cloned().unwrap_or(Value::Null);
                    room["ownerName"] = successor.get("name").cloned().unwrap_or_else(|| json!(""));
                } else {
                    room["ownerId"] = Value::Null;
                    room["ownerName"] = json!("");
                }
            }
            room["players"] = Value::Array(players.clone());
            if players.is_empty() {
                let _ = self.finish_room(&thread_id);
                return Ok(json!({ "ok": true, "player": player, "empty": true, "room": null }));
            }
            self.save_room(room.clone());
            return Ok(json!({
                "ok": true,
                "player": player,
                "room": room_snapshot(&room)
            }));
        }

        if status == "active" {
            let action = crate::noitu_session_operation_inner("leave", json!({
                "session": room["game"].clone(),
                "uid": uid
            }))?;
            let result = action.get("result").cloned()
                .unwrap_or_else(|| json!({ "ok": false, "code": "INVALID_RESULT" }));
            if result.get("ok").and_then(Value::as_bool) != Some(true) {
                return Ok(result);
            }

            let game = action.get("session").cloned()
                .ok_or_else(|| "Rust Nối Từ trả session rời phòng không hợp lệ".to_string())?;
            room["game"] = game.clone();
            room["players"] = game.get("players").cloned().unwrap_or_else(|| json!([]));
            room["ownerId"] = game.get("ownerId").cloned().unwrap_or(Value::Null);
            room["ownerName"] = game.get("ownerName").cloned().unwrap_or_else(|| json!(""));

            let player = result.get("player").cloned().unwrap_or(Value::Null);
            let remaining = room["players"].as_array().map(Vec::len).unwrap_or(0);
            if result.get("empty").and_then(Value::as_bool) == Some(true) || remaining < 2 {
                let ended_room = room_snapshot(&room);
                let _ = self.finish_room(&thread_id);
                return Ok(json!({
                    "ok": true,
                    "player": player,
                    "gameOver": true,
                    "room": ended_room
                }));
            }

            self.save_room(room.clone());
            return Ok(json!({
                "ok": true,
                "player": player,
                "room": room_snapshot(&room)
            }));
        }

        Ok(json!({ "ok": false, "code": "NOT_WAITING" }))
    }

    pub fn execute(&mut self, operation: &str, payload: Value) -> Result<Value, String> {
        match operation {
            "create" => Ok(self.create(payload)),
            "join" => Ok(self.join(payload)),
            "start" => self.start(payload),
            "play" | "pass" => self.game_action(operation, payload),
            "leave" => self.leave(payload),
            "get" => {
                let thread_id = text_field(&payload, "threadId", "");
                Ok(self.room_for_group(&thread_id)
                    .map(|room| room_snapshot(&room))
                    .unwrap_or(Value::Null))
            }
            "list" => Ok(Value::Array(self.rooms.values().map(room_snapshot).collect())),
            "finish" => {
                let thread_id = text_field(&payload, "threadId", "");
                Ok(self.finish_room(&thread_id).unwrap_or(Value::Null))
            }
            "stop" => {
                let thread_id = text_field(&payload, "threadId", "");
                let uid = text_field(&payload, "uid", "");
                let Some(room) = self.room_for_group(&thread_id) else {
                    return Ok(json!({ "ok": false, "code": "NO_ROOM" }));
                };
                if room.get("ownerId").and_then(Value::as_str) != Some(uid.as_str()) {
                    return Ok(json!({ "ok": false, "code": "NOT_OWNER" }));
                }
                let finished = self.finish_room(&thread_id).unwrap_or(Value::Null);
                Ok(json!({ "ok": true, "room": finished }))
            }
            _ => Err(format!("unknown Nối Từ room operation: {operation}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn execute(store: &mut NoituRoomStore, operation: &str, payload: Value) -> Value {
        store.execute(operation, payload).expect("room operation should succeed")
    }

    fn create_and_join(store: &mut NoituRoomStore, group: &str, code: &str) {
        let created = execute(store, "create", json!({
            "threadId": group, "uid": "owner", "name": "Owner", "code": code, "now": 10
        }));
        assert_eq!(created["ok"], true);
        let joined = execute(store, "join", json!({
            "threadId": group, "code": code, "uid": "player-2", "name": "Player 2"
        }));
        assert_eq!(joined["ok"], true);
    }

    #[test]
    fn creates_rooms_and_enforces_group_isolation_and_code_collisions() {
        let mut store = NoituRoomStore::default();
        create_and_join(&mut store, "group-1", "A1B2");
        assert_eq!(execute(&mut store, "join", json!({
            "threadId": "another-group", "code": "A1B2", "uid": "intruder"
        }))["code"], "WRONG_GROUP");
        assert_eq!(execute(&mut store, "create", json!({
            "threadId": "group-2", "uid": "owner-2", "name": "Two", "code": "A1B2"
        }))["code"], "CODE_COLLISION");
        assert_eq!(execute(&mut store, "get", json!({"threadId":"group-1"}))["players"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn starts_only_for_owner_and_keeps_game_scores_in_room_state() {
        let mut store = NoituRoomStore::default();
        execute(&mut store, "create", json!({
            "threadId":"group-3","uid":"owner","name":"Owner","code":"C3D4","now":10
        }));
        assert_eq!(execute(&mut store, "start", json!({
            "threadId":"group-3","uid":"owner","now":20,"startPhrase":"học sinh"
        }))["code"], "NEED_TWO_PLAYERS");
        execute(&mut store, "join", json!({
            "threadId":"group-3","code":"C3D4","uid":"player-2","name":"Player 2"
        }));
        assert_eq!(execute(&mut store, "start", json!({
            "threadId":"group-3","uid":"player-2","now":20,"startPhrase":"học sinh"
        }))["code"], "NOT_OWNER");

        let started = execute(&mut store, "start", json!({
            "threadId":"group-3","uid":"owner","now":20,"startPhrase":"học sinh"
        }));
        assert_eq!(started["ok"], true);
        assert_eq!(started["game"]["turnUid"], "owner");

        let first = execute(&mut store, "play", json!({
            "threadId":"group-3","uid":"owner","value":"sinh viên","now":21
        }));
        assert_eq!(first["ok"], true);
        assert_eq!(first["nextPlayer"]["uid"], "player-2");

        let second = execute(&mut store, "play", json!({
            "threadId":"group-3","uid":"player-2","value":"viên chức","now":22
        }));
        assert_eq!(second["ok"], true);
        let room = execute(&mut store, "get", json!({"threadId":"group-3"}));
        assert_eq!(room["players"][0]["points"], 1);
        assert_eq!(room["players"][1]["points"], 1);
        assert_eq!(room["game"]["moves"], 2);
    }

    #[test]
    fn leave_transfers_owner_and_finish_releases_group() {
        let mut store = NoituRoomStore::default();
        create_and_join(&mut store, "group-4", "D4E5");
        let left = execute(&mut store, "leave", json!({"threadId":"group-4","uid":"owner"}));
        assert_eq!(left["ok"], true);
        assert_eq!(execute(&mut store, "get", json!({"threadId":"group-4"}))["ownerId"], "player-2");
        assert_eq!(execute(&mut store, "stop", json!({"threadId":"group-4","uid":"player-2"}))["ok"], true);
        assert!(execute(&mut store, "get", json!({"threadId":"group-4"})).is_null());
        assert_eq!(execute(&mut store, "list", json!([])).as_array().unwrap().len(), 0);
    }

    #[test]
    fn rejects_duplicate_players_full_rooms_and_non_owner_stop() {
        let mut store = NoituRoomStore::default();
        execute(&mut store, "create", json!({
            "threadId":"group-5","uid":"owner","name":"Owner","code":"E5F6"
        }));
        assert_eq!(execute(&mut store, "join", json!({
            "threadId":"group-5","code":"E5F6","uid":"owner"
        }))["code"], "ALREADY_JOINED");
        for index in 2..=MAX_PLAYERS {
            let uid = format!("p{index}");
            assert_eq!(execute(&mut store, "join", json!({
                "threadId":"group-5","code":"E5F6","uid":uid,"name":"Player"
            }))["ok"], true);
        }
        assert_eq!(execute(&mut store, "join", json!({
            "threadId":"group-5","code":"E5F6","uid":"overflow"
        }))["code"], "FULL");
        assert_eq!(execute(&mut store, "stop", json!({
            "threadId":"group-5","uid":"not-owner"
        }))["code"], "NOT_OWNER");
    }
    #[test]
    fn generates_unique_four_character_codes_when_code_is_omitted() {
        let mut store = NoituRoomStore::default();
        let first = execute(&mut store, "create", json!({
            "threadId":"generated-room-1","uid":"owner","name":"Owner","now":10
        }));
        let second = execute(&mut store, "create", json!({
            "threadId":"generated-room-2","uid":"owner-2","name":"Owner 2","now":11
        }));

        assert_eq!(first["ok"], true);
        assert_eq!(second["ok"], true);
        let first_code = first["room"]["code"].as_str().unwrap();
        let second_code = second["room"]["code"].as_str().unwrap();
        assert_eq!(first_code.chars().count(), 4);
        assert_eq!(second_code.chars().count(), 4);
        assert!(first_code.bytes().all(|byte| CODE_CHARS.contains(&byte)));
        assert!(second_code.bytes().all(|byte| CODE_CHARS.contains(&byte)));
        assert_ne!(first_code, second_code);
    }

}
