use serde_json::{json, Value};
use std::collections::HashMap;

const CELL_COUNT: usize = 16 * 16;

#[derive(Default)]
pub struct CaroServiceStore {
    sessions: HashMap<String, Value>,
    next_generation: u64,
}

fn string_field(value: &Value, key: &str, fallback: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or(fallback).to_string()
}

fn timestamp_field(value: &Value, key: &str) -> i64 {
    value.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn opposite(symbol: &str) -> &'static str {
    if symbol == "X" { "O" } else { "X" }
}

fn player(uid: String, name: String, kind: &str) -> Value {
    let fallback = if kind == "bot" { "Bot AI" } else { "Người chơi" };
    let normalized_name = if name.trim().is_empty() { fallback.to_string() } else { name };
    let name = normalized_name.chars().take(40).collect::<String>();
    json!({ "uid": uid, "name": name, "kind": kind })
}

fn session_status(session: &Value) -> &str {
    session.get("status").and_then(Value::as_str).unwrap_or("")
}

fn board_values(session: &Value) -> Vec<Option<String>> {
    session.get("board")
        .and_then(Value::as_array)
        .map(|cells| cells.iter().map(|cell| cell.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

fn player_at<'a>(session: &'a Value, symbol: &str) -> Option<&'a Value> {
    session.get("players")?.get(symbol).filter(|player| !player.is_null())
}

fn failure(code: &str, session: Option<&Value>) -> Value {
    match session {
        Some(session) => json!({ "ok": false, "code": code, "session": session }),
        None => json!({ "ok": false, "code": code }),
    }
}

impl CaroServiceStore {
    fn save(&mut self, session: Value) {
        let thread_id = string_field(&session, "threadId", "");
        self.sessions.insert(thread_id, session);
    }

    fn generation(&mut self) -> u64 {
        self.next_generation = self.next_generation.saturating_add(1);
        self.next_generation
    }

    fn start_solo(&mut self, payload: Value) -> Value {
        let thread_id = string_field(&payload, "threadId", "");
        if let Some(current) = self.sessions.get(&thread_id) {
            if session_status(current) != "ended" {
                return failure("RUNNING", Some(current));
            }
        }

        let uid = string_field(&payload, "uid", "undefined");
        let name = string_field(&payload, "name", "Người chơi");
        let requested_symbol = string_field(&payload, "symbol", "X").to_uppercase();
        let human_symbol = if requested_symbol == "O" { "O" } else { "X" };
        let bot_symbol = opposite(human_symbol);
        let human = player(uid.clone(), name, "human");
        let bot = player("BOT".to_string(), string_field(&payload, "botName", "Bot AI"), "bot");
        let players = if human_symbol == "X" {
            json!({ "X": human, "O": bot })
        } else {
            json!({ "X": bot, "O": human })
        };
        let human_first = payload.get("humanFirst").and_then(Value::as_bool) != Some(false);
        let turn_symbol = if human_first { human_symbol } else { bot_symbol };
        let turn_uid = players.get(turn_symbol).and_then(|p| p.get("uid")).cloned().unwrap_or(Value::Null);
        let now = timestamp_field(&payload, "now");
        let generation = self.generation();
        let session = json!({
            "threadId": thread_id,
            "mode": "solo",
            "status": "active",
            "ownerId": uid,
            "players": players,
            "board": vec![Value::Null; CELL_COUNT],
            "turnSymbol": turn_symbol,
            "turnUid": turn_uid,
            "moves": 0,
            "createdAt": now,
            "startedAt": now,
            "updatedAt": now,
            "_generation": generation
        });
        self.save(session.clone());
        json!({ "ok": true, "session": session })
    }

    fn start_pvp(&mut self, payload: Value) -> Value {
        let thread_id = string_field(&payload, "threadId", "");
        if let Some(current) = self.sessions.get(&thread_id) {
            if session_status(current) != "ended" {
                return failure("RUNNING", Some(current));
            }
        }

        let uid = string_field(&payload, "uid", "undefined");
        let name = string_field(&payload, "name", "Người tạo phòng");
        let requested_symbol = string_field(&payload, "symbol", "X").to_uppercase();
        let host_symbol = if requested_symbol == "O" { "O" } else { "X" };
        let host = player(uid.clone(), name, "human");
        let mut players = json!({ "X": Value::Null, "O": Value::Null });
        players[host_symbol] = host;
        let now = timestamp_field(&payload, "now");
        let generation = self.generation();
        let session = json!({
            "threadId": thread_id,
            "mode": "pvp",
            "status": "waiting",
            "ownerId": uid,
            "hostSymbol": host_symbol,
            "players": players,
            "board": vec![Value::Null; CELL_COUNT],
            "turnSymbol": "X",
            "turnUid": Value::Null,
            "moves": 0,
            "createdAt": now,
            "startedAt": Value::Null,
            "updatedAt": now,
            "_generation": generation
        });
        self.save(session.clone());
        json!({ "ok": true, "session": session })
    }

    fn join(&mut self, payload: Value) -> Value {
        let thread_id = string_field(&payload, "threadId", "");
        let uid = string_field(&payload, "uid", "");
        let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
            return failure("NO_GAME", None);
        };
        if string_field(&session, "mode", "") != "pvp" || session_status(&session) != "waiting" {
            return failure("NOT_WAITING", Some(&session));
        }
        if string_field(&session, "ownerId", "") == uid {
            return failure("OWNER_CANNOT_JOIN", None);
        }

        let host_symbol = string_field(&session, "hostSymbol", "X");
        let guest_symbol = opposite(&host_symbol);
        if player_at(&session, guest_symbol).is_some() {
            return failure("FULL", None);
        }

        let joined_player = player(uid, string_field(&payload, "name", "Người chơi"), "human");
        session["players"][guest_symbol] = joined_player.clone();
        session["status"] = json!("active");
        session["turnSymbol"] = json!("X");
        session["turnUid"] = session.get("players").and_then(|players| players.get("X"))
            .and_then(|p| p.get("uid")).cloned().unwrap_or(Value::Null);
        session["startedAt"] = json!(timestamp_field(&payload, "now"));
        session["updatedAt"] = json!(timestamp_field(&payload, "now"));
        self.save(session.clone());
        json!({ "ok": true, "session": session, "player": joined_player, "count": 2 })
    }

    fn apply_move(&mut self, mut session: Value, cell_value: &Value, symbol: &str, now: i64) -> Value {
        if symbol != "X" && symbol != "O" {
            return failure("INVALID_SYMBOL", Some(&session));
        }
        let board = board_values(&session);
        if board.len() != CELL_COUNT {
            return failure("INVALID_BOARD", Some(&session));
        }
        let Some(cell_number) = cell_value.as_f64() else {
            return failure("OUT_OF_RANGE", None);
        };
        if !cell_number.is_finite() || cell_number.fract() != 0.0 || !(1.0..=CELL_COUNT as f64).contains(&cell_number) {
            return failure("OUT_OF_RANGE", None);
        }
        let cell = cell_number as usize;
        let index = cell - 1;
        if board[index].is_some() {
            return failure("OCCUPIED", None);
        }

        let won = crate::check_winner_with_virtual_move(&board, index, symbol);
        let draw = !won && board.iter().enumerate().all(|(position, value)| position == index || value.is_some());
        session["board"][index] = json!(symbol);
        let moves = session.get("moves").and_then(Value::as_u64).unwrap_or(0).saturating_add(1);
        session["moves"] = json!(moves);
        session["updatedAt"] = json!(now);

        let finished = won || draw;
        if finished {
            session["status"] = json!("ended");
        } else {
            let next_symbol = opposite(symbol);
            session["turnSymbol"] = json!(next_symbol);
            session["turnUid"] = player_at(&session, next_symbol)
                .and_then(|p| p.get("uid")).cloned().unwrap_or(Value::Null);
        }

        self.save(session.clone());
        json!({
            "ok": true,
            "cell": cell,
            "index": index,
            "symbol": symbol,
            "won": won,
            "draw": draw,
            "finished": finished,
            "winnerSymbol": if won { json!(symbol) } else { Value::Null },
            "session": session
        })
    }

    fn move_player(&mut self, payload: Value) -> Value {
        let thread_id = string_field(&payload, "threadId", "");
        let uid = string_field(&payload, "uid", "");
        let Some(session) = self.sessions.get(&thread_id).cloned() else {
            return failure("NO_GAME", None);
        };
        if session_status(&session) != "active" {
            return failure("NO_GAME", None);
        }

        let turn_symbol = string_field(&session, "turnSymbol", "X");
        let player_symbol = ["X", "O"].into_iter().find(|symbol| {
            player_at(&session, symbol).is_some_and(|p| {
                p.get("kind").and_then(Value::as_str) == Some("human")
                    && p.get("uid").and_then(Value::as_str) == Some(uid.as_str())
            })
        });
        let Some(player_symbol) = player_symbol else {
            return failure("NOT_PLAYER", Some(&session));
        };
        let current_player = player_at(&session, &turn_symbol);
        if player_symbol != turn_symbol
            || current_player.is_none()
            || current_player.and_then(|p| p.get("kind")).and_then(Value::as_str) != Some("human")
            || current_player.and_then(|p| p.get("uid")).and_then(Value::as_str) != Some(uid.as_str())
        {
            return failure("NOT_TURN", Some(&session));
        }

        self.apply_move(
            session,
            payload.get("cellNumber").unwrap_or(&Value::Null),
            &turn_symbol,
            timestamp_field(&payload, "now"),
        )
    }

    fn bot_move(&mut self, payload: Value) -> Value {
        let thread_id = string_field(&payload, "threadId", "");
        let Some(session) = self.sessions.get(&thread_id).cloned() else {
            return failure("NO_BOT_TURN", None);
        };
        if session_status(&session) != "active" || string_field(&session, "mode", "") != "solo" {
            return failure("NO_BOT_TURN", None);
        }
        let symbol = string_field(&session, "turnSymbol", "X");
        if player_at(&session, &symbol).and_then(|p| p.get("kind")).and_then(Value::as_str) != Some("bot") {
            return failure("NO_BOT_TURN", None);
        }
        let board = board_values(&session);
        let Some(cell) = crate::choose_ai_move_inner(&board, &symbol) else {
            return failure("BOARD_FULL", None);
        };
        self.apply_move(session, &json!(cell), &symbol, timestamp_field(&payload, "now"))
    }

    fn resign(&mut self, payload: Value) -> Value {
        let thread_id = string_field(&payload, "threadId", "");
        let uid = string_field(&payload, "uid", "");
        let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
            return failure("NO_GAME", None);
        };
        if session_status(&session) != "active" {
            return failure("NO_GAME", None);
        }
        let symbol = ["X", "O"].into_iter().find(|symbol| {
            player_at(&session, symbol).is_some_and(|p| {
                p.get("uid").and_then(Value::as_str) == Some(uid.as_str())
                    && p.get("kind").and_then(Value::as_str) == Some("human")
            })
        });
        let Some(symbol) = symbol else {
            return failure("NOT_PLAYER", None);
        };
        let winner_symbol = opposite(symbol);
        session["status"] = json!("ended");
        session["updatedAt"] = json!(timestamp_field(&payload, "now"));
        self.save(session.clone());
        json!({
            "ok": true,
            "finished": true,
            "session": session,
            "loserSymbol": symbol,
            "winnerSymbol": winner_symbol,
            "reason": "resign",
            "draw": false
        })
    }

    fn leave(&mut self, payload: Value) -> Value {
        let thread_id = string_field(&payload, "threadId", "");
        let uid = string_field(&payload, "uid", "");
        let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
            return failure("NO_GAME", None);
        };
        if session_status(&session) == "waiting" || string_field(&session, "mode", "") == "solo" {
            if string_field(&session, "ownerId", "") != uid {
                return failure("NOT_PLAYER", None);
            }
            session["status"] = json!("ended");
            self.save(session.clone());
            return json!({ "ok": true, "cancelled": true, "session": session });
        }
        self.resign(json!({
            "threadId": thread_id,
            "uid": uid,
            "now": timestamp_field(&payload, "now")
        }))
    }

    fn stop(&mut self, payload: Value) -> Value {
        let thread_id = string_field(&payload, "threadId", "");
        let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
            return Value::Null;
        };
        session["status"] = json!("ended");
        session["updatedAt"] = json!(timestamp_field(&payload, "now"));
        self.save(session.clone());
        session
    }

    pub fn execute(&mut self, operation: &str, payload: Value) -> Result<Value, String> {
        match operation {
            "start_solo" => Ok(self.start_solo(payload)),
            "start_pvp" => Ok(self.start_pvp(payload)),
            "join" => Ok(self.join(payload)),
            "move" => Ok(self.move_player(payload)),
            "bot_move" => Ok(self.bot_move(payload)),
            "resign" => Ok(self.resign(payload)),
            "leave" => Ok(self.leave(payload)),
            "stop" => Ok(self.stop(payload)),
            "import" => {
                let thread_id = string_field(&payload, "threadId", "");
                if thread_id.trim().is_empty() {
                    return Err("caro session key cannot be empty".to_string());
                }
                let Some(mut session) = payload.get("session").filter(|value| value.is_object()).cloned() else {
                    return Err("caro session import requires an object".to_string());
                };
                session["threadId"] = json!(thread_id);
                self.save(session.clone());
                Ok(session)
            }
            "clear" => {
                let removed = self.sessions.len().min(u32::MAX as usize) as u32;
                self.sessions.clear();
                Ok(json!(removed))
            }
            "is_busy" | "is_playing" => {
                let thread_id = string_field(&payload, "threadId", "");
                let Some(session) = self.sessions.get(&thread_id) else {
                    return Ok(json!(false));
                };
                let status = session_status(session);
                let result = if operation == "is_busy" {
                    status != "ended"
                } else {
                    status == "active"
                };
                Ok(json!(result))
            }
            "get" => {
                let thread_id = string_field(&payload, "threadId", "");
                Ok(self.sessions.get(&thread_id).cloned().unwrap_or(Value::Null))
            }
            "list" => Ok(Value::Array(self.sessions.values().cloned().collect())),
            "finish" => {
                let thread_id = string_field(&payload, "threadId", "");
                Ok(json!(self.sessions.remove(&thread_id).is_some()))
            }
            "schedule_turn_timeout" => {
                let thread_id = string_field(&payload, "threadId", "");
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(Value::Null);
                };
                if session_status(&session) != "active" {
                    return Ok(Value::Null);
                }
                let symbol = string_field(&session, "turnSymbol", "");
                let uid = string_field(&session, "turnUid", "");
                if symbol.is_empty() || uid.is_empty() {
                    return Ok(Value::Null);
                }
                let Some(current_player) = player_at(&session, &symbol).cloned() else {
                    return Ok(Value::Null);
                };
                if current_player.get("kind").and_then(Value::as_str) != Some("human") ||
                    current_player.get("uid").and_then(Value::as_str) != Some(uid.as_str())
                {
                    return Ok(Value::Null);
                }

                let now = timestamp_field(&payload, "now");
                let timeout_ms = payload.get("timeoutMs").and_then(Value::as_i64)
                    .unwrap_or(60_000).clamp(1, 3_600_000);
                let deadline_at = now.saturating_add(timeout_ms);
                let timeout_token = session.get("_turnTimeoutToken")
                    .and_then(Value::as_u64).unwrap_or(0).saturating_add(1);
                let generation = session.get("_generation").and_then(Value::as_u64).unwrap_or(0);
                let moves = session.get("moves").and_then(Value::as_u64).unwrap_or(0);

                session["turnDeadlineAt"] = json!(deadline_at);
                session["_turnTimeoutToken"] = json!(timeout_token);
                self.save(session.clone());

                Ok(json!({
                    "session": session,
                    "player": current_player,
                    "symbol": symbol,
                    "expectedGeneration": generation,
                    "expectedMoves": moves,
                    "expectedSymbol": symbol,
                    "expectedUid": uid,
                    "deadlineAt": deadline_at,
                    "timeoutToken": timeout_token
                }))
            }
            "validate_turn_timeout" => {
                let thread_id = string_field(&payload, "threadId", "");
                let Some(session) = self.sessions.get(&thread_id) else {
                    return Ok(Value::Null);
                };
                if session_status(session) != "active" {
                    return Ok(Value::Null);
                }

                let expected_generation = payload.get("expectedGeneration").and_then(Value::as_u64);
                let actual_generation = session.get("_generation").and_then(Value::as_u64);
                let expected_moves = payload.get("expectedMoves").and_then(Value::as_u64);
                let actual_moves = session.get("moves").and_then(Value::as_u64);
                let expected_symbol = string_field(&payload, "expectedSymbol", "");
                let expected_uid = string_field(&payload, "expectedUid", "");

                if let Some(deadline) = payload.get("expectedDeadlineAt").and_then(Value::as_i64) {
                    let actual_deadline = session.get("turnDeadlineAt").and_then(Value::as_i64);
                    let expected_token = payload.get("expectedTimeoutToken").and_then(Value::as_u64);
                    let actual_token = session.get("_turnTimeoutToken").and_then(Value::as_u64);
                    if actual_deadline != Some(deadline) || expected_token.is_none() ||
                        actual_token != expected_token || timestamp_field(&payload, "now") < deadline
                    {
                        return Ok(Value::Null);
                    }
                }

                if expected_generation.is_none() || actual_generation != expected_generation ||
                    expected_moves.is_none() || actual_moves != expected_moves ||
                    expected_symbol.is_empty() || expected_uid.is_empty() ||
                    string_field(session, "turnSymbol", "") != expected_symbol ||
                    string_field(session, "turnUid", "") != expected_uid
                {
                    return Ok(Value::Null);
                }

                let Some(current_player) = player_at(session, &expected_symbol) else {
                    return Ok(Value::Null);
                };
                if current_player.get("kind").and_then(Value::as_str) != Some("human") ||
                    current_player.get("uid").and_then(Value::as_str) != Some(expected_uid.as_str())
                {
                    return Ok(Value::Null);
                }

                Ok(json!({
                    "session": session,
                    "player": current_player,
                    "symbol": expected_symbol
                }))
            }
            "schedule_lobby_timeout" => {
                let thread_id = string_field(&payload, "threadId", "");
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(Value::Null);
                };
                if session_status(&session) != "waiting" {
                    return Ok(Value::Null);
                }

                let now = timestamp_field(&payload, "now");
                let timeout_ms = payload.get("timeoutMs").and_then(Value::as_i64)
                    .unwrap_or(300_000).clamp(1, 86_400_000);
                let deadline_at = now.saturating_add(timeout_ms);
                let timeout_token = session.get("_lobbyTimeoutToken")
                    .and_then(Value::as_u64).unwrap_or(0).saturating_add(1);
                let generation = session.get("_generation").and_then(Value::as_u64).unwrap_or(0);

                session["lobbyDeadlineAt"] = json!(deadline_at);
                session["_lobbyTimeoutToken"] = json!(timeout_token);
                self.save(session.clone());

                Ok(json!({
                    "session": session,
                    "expectedGeneration": generation,
                    "deadlineAt": deadline_at,
                    "timeoutToken": timeout_token
                }))
            }
            "expire_lobby" => {
                let thread_id = string_field(&payload, "threadId", "");
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(Value::Null);
                };
                if session_status(&session) != "waiting" {
                    return Ok(Value::Null);
                }
                if let Some(expected_generation) = payload.get("expectedGeneration").and_then(Value::as_u64) {
                    let actual_generation = session.get("_generation").and_then(Value::as_u64);
                    if actual_generation != Some(expected_generation) {
                        return Ok(Value::Null);
                    }
                }
                if let Some(deadline) = payload.get("expectedDeadlineAt").and_then(Value::as_i64) {
                    let actual_deadline = session.get("lobbyDeadlineAt").and_then(Value::as_i64);
                    let expected_token = payload.get("expectedTimeoutToken").and_then(Value::as_u64);
                    let actual_token = session.get("_lobbyTimeoutToken").and_then(Value::as_u64);
                    if actual_deadline != Some(deadline) || expected_token.is_none() ||
                        actual_token != expected_token || timestamp_field(&payload, "now") < deadline
                    {
                        return Ok(Value::Null);
                    }
                }
                session["status"] = json!("ended");
                session["lobbyDeadlineAt"] = Value::Null;
                self.save(session.clone());
                Ok(session)
            }
            _ => Err(format!("unknown Caro service operation: {operation}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn execute(store: &mut CaroServiceStore, operation: &str, payload: Value) -> Value {
        store.execute(operation, payload).expect("Caro operation should succeed")
    }

    fn create_pvp(store: &mut CaroServiceStore, thread_id: &str, host_symbol: &str) {
        let created = execute(store, "start_pvp", json!({
            "threadId": thread_id, "uid": "host", "name": "Host",
            "symbol": host_symbol, "now": 10
        }));
        assert_eq!(created["ok"], true);
    }

    #[test]
    fn busy_and_playing_predicates_return_booleans_for_each_lifecycle_state() {
        let mut store = CaroServiceStore::default();
        assert_eq!(execute(&mut store, "is_busy", json!({"threadId":"missing"})), false);
        assert_eq!(execute(&mut store, "is_playing", json!({"threadId":"missing"})), false);

        let waiting = execute(&mut store, "start_pvp", json!({
            "threadId":"predicate-room","uid":"host","name":"Host","symbol":"X","now":10
        }));
        assert_eq!(waiting["ok"], true);
        assert_eq!(execute(&mut store, "is_busy", json!({"threadId":"predicate-room"})), true);
        assert_eq!(execute(&mut store, "is_playing", json!({"threadId":"predicate-room"})), false);

        let joined = execute(&mut store, "join", json!({
            "threadId":"predicate-room","uid":"guest","name":"Guest","now":20
        }));
        assert_eq!(joined["ok"], true);
        assert_eq!(execute(&mut store, "is_busy", json!({"threadId":"predicate-room"})), true);
        assert_eq!(execute(&mut store, "is_playing", json!({"threadId":"predicate-room"})), true);

        execute(&mut store, "stop", json!({"threadId":"predicate-room","now":30}));
        assert_eq!(execute(&mut store, "is_busy", json!({"threadId":"predicate-room"})), false);
        assert_eq!(execute(&mut store, "is_playing", json!({"threadId":"predicate-room"})), false);
    }

    #[test]
    fn rust_sessions_support_map_compatible_import_clear_and_delete_operations() {
        let mut store = CaroServiceStore::default();
        let first = execute(&mut store, "import", json!({
            "threadId": "session-map-a",
            "session": {"status":"waiting","players":[]}
        }));
        assert_eq!(first["threadId"], "session-map-a");
        assert_eq!(execute(&mut store, "get", json!({"threadId":"session-map-a"}))["status"], "waiting");
        assert_eq!(execute(&mut store, "list", json!([])).as_array().unwrap().len(), 1);

        assert_eq!(execute(&mut store, "finish", json!({"threadId":"session-map-a"})), true);
        assert!(execute(&mut store, "get", json!({"threadId":"session-map-a"})).is_null());

        execute(&mut store, "import", json!({
            "threadId": "session-map-b",
            "session": {"status":"active","players":[]}
        }));
        assert_eq!(execute(&mut store, "clear", json!([])), 1);
        assert!(execute(&mut store, "get", json!({"threadId":"session-map-b"})).is_null());
        assert_eq!(execute(&mut store, "list", json!([])).as_array().unwrap().len(), 0);
    }

    #[test]
    fn pvp_assigns_x_first_and_validates_turns_and_cells() {
        let mut store = CaroServiceStore::default();
        create_pvp(&mut store, "group-pvp", "O");
        let joined = execute(&mut store, "join", json!({
            "threadId": "group-pvp", "uid": "guest", "name": "Guest", "now": 20
        }));
        assert_eq!(joined["ok"], true);
        assert_eq!(joined["session"]["turnSymbol"], "X");
        assert_eq!(joined["session"]["turnUid"], "guest");
        assert_eq!(execute(&mut store, "move", json!({
            "threadId": "group-pvp", "uid": "host", "cellNumber": 1, "now": 21
        }))["code"], "NOT_TURN");
        assert_eq!(execute(&mut store, "move", json!({
            "threadId": "group-pvp", "uid": "guest", "cellNumber": 1, "now": 21
        }))["ok"], true);
        assert_eq!(execute(&mut store, "move", json!({
            "threadId": "group-pvp", "uid": "host", "cellNumber": 1, "now": 22
        }))["code"], "OCCUPIED");
        assert_eq!(execute(&mut store, "move", json!({
            "threadId": "group-pvp", "uid": "host", "cellNumber": 2, "now": 22
        }))["ok"], true);
        assert_eq!(execute(&mut store, "move", json!({
            "threadId": "group-pvp", "uid": "guest", "cellNumber": 257, "now": 23
        }))["code"], "OUT_OF_RANGE");
    }

    #[test]
    fn solo_supports_o_first_and_native_ai_turn() {
        let mut store = CaroServiceStore::default();
        let created = execute(&mut store, "start_solo", json!({
            "threadId": "group-solo", "uid": "human", "name": "Human",
            "symbol": "O", "humanFirst": true, "now": 100
        }));
        assert_eq!(created["session"]["turnSymbol"], "O");
        assert_eq!(created["session"]["turnUid"], "human");
        let human_move = execute(&mut store, "move", json!({
            "threadId": "group-solo", "uid": "human", "cellNumber": 136, "now": 101
        }));
        assert_eq!(human_move["ok"], true);
        let bot_move = execute(&mut store, "bot_move", json!({
            "threadId": "group-solo", "now": 102
        }));
        assert_eq!(bot_move["ok"], true);
        assert_eq!(bot_move["session"]["turnUid"], "human");
    }

    #[test]
    fn five_in_a_row_finishes_and_resignation_awards_opponent() {
        let mut store = CaroServiceStore::default();
        create_pvp(&mut store, "group-win", "X");
        execute(&mut store, "join", json!({
            "threadId": "group-win", "uid": "guest", "name": "Guest", "now": 20
        }));
        for (uid, cell, now) in [
            ("host", 1, 21), ("guest", 17, 22),
            ("host", 2, 23), ("guest", 18, 24),
            ("host", 3, 25), ("guest", 19, 26),
            ("host", 4, 27), ("guest", 20, 28),
        ] {
            assert_eq!(execute(&mut store, "move", json!({
                "threadId": "group-win", "uid": uid, "cellNumber": cell, "now": now
            }))["ok"], true);
        }
        let win = execute(&mut store, "move", json!({
            "threadId": "group-win", "uid": "host", "cellNumber": 5, "now": 29
        }));
        assert_eq!(win["finished"], true);
        assert_eq!(win["winnerSymbol"], "X");
        assert_eq!(win["session"]["status"], "ended");
        assert_eq!(execute(&mut store, "move", json!({
            "threadId": "group-win", "uid": "guest", "cellNumber": 21, "now": 30
        }))["code"], "NO_GAME");

        create_pvp(&mut store, "group-resign", "X");
        execute(&mut store, "join", json!({
            "threadId": "group-resign", "uid": "guest", "name": "Guest", "now": 40
        }));
        let resigned = execute(&mut store, "resign", json!({
            "threadId": "group-resign", "uid": "guest", "now": 41
        }));
        assert_eq!(resigned["winnerSymbol"], "X");
        assert_eq!(resigned["reason"], "resign");
    }

    #[test]
    fn turn_timeout_ticket_is_owned_by_rust_and_rejects_early_or_stale_callbacks() {
        let mut store = CaroServiceStore::default();
        create_pvp(&mut store, "group-timeout-deadline", "X");
        execute(&mut store, "join", json!({
            "threadId": "group-timeout-deadline", "uid": "guest", "name": "Guest", "now": 20
        }));

        let first = execute(&mut store, "schedule_turn_timeout", json!({
            "threadId": "group-timeout-deadline", "now": 100, "timeoutMs": 60_000
        }));
        assert_eq!(first["deadlineAt"], 60_100);
        let early = execute(&mut store, "validate_turn_timeout", json!({
            "threadId": "group-timeout-deadline",
            "expectedGeneration": first["expectedGeneration"],
            "expectedMoves": first["expectedMoves"],
            "expectedSymbol": first["expectedSymbol"],
            "expectedUid": first["expectedUid"],
            "expectedDeadlineAt": first["deadlineAt"],
            "expectedTimeoutToken": first["timeoutToken"],
            "now": 60_099
        }));
        assert!(early.is_null(), "Rust must reject a timer callback before its deadline");

        let second = execute(&mut store, "schedule_turn_timeout", json!({
            "threadId": "group-timeout-deadline", "now": 200, "timeoutMs": 60_000
        }));
        assert_ne!(first["timeoutToken"], second["timeoutToken"]);
        let stale = execute(&mut store, "validate_turn_timeout", json!({
            "threadId": "group-timeout-deadline",
            "expectedGeneration": first["expectedGeneration"],
            "expectedMoves": first["expectedMoves"],
            "expectedSymbol": first["expectedSymbol"],
            "expectedUid": first["expectedUid"],
            "expectedDeadlineAt": first["deadlineAt"],
            "expectedTimeoutToken": first["timeoutToken"],
            "now": 60_100
        }));
        assert!(stale.is_null(), "a replaced Rust timeout ticket must be rejected");

        let valid = execute(&mut store, "validate_turn_timeout", json!({
            "threadId": "group-timeout-deadline",
            "expectedGeneration": second["expectedGeneration"],
            "expectedMoves": second["expectedMoves"],
            "expectedSymbol": second["expectedSymbol"],
            "expectedUid": second["expectedUid"],
            "expectedDeadlineAt": second["deadlineAt"],
            "expectedTimeoutToken": second["timeoutToken"],
            "now": 60_200
        }));
        assert_eq!(valid["session"]["status"], "active");
        assert_eq!(valid["player"]["uid"], "host");
    }

    #[test]
    fn lobby_timeout_ticket_is_owned_by_rust_and_rejects_early_or_stale_callbacks() {
        let mut store = CaroServiceStore::default();
        create_pvp(&mut store, "group-lobby-deadline", "X");
        let first = execute(&mut store, "schedule_lobby_timeout", json!({
            "threadId": "group-lobby-deadline", "now": 100, "timeoutMs": 300_000
        }));
        assert_eq!(first["deadlineAt"], 300_100);

        let early = execute(&mut store, "expire_lobby", json!({
            "threadId": "group-lobby-deadline",
            "expectedGeneration": first["expectedGeneration"],
            "expectedDeadlineAt": first["deadlineAt"],
            "expectedTimeoutToken": first["timeoutToken"],
            "now": 300_099
        }));
        assert!(early.is_null());

        let second = execute(&mut store, "schedule_lobby_timeout", json!({
            "threadId": "group-lobby-deadline", "now": 200, "timeoutMs": 300_000
        }));
        let stale = execute(&mut store, "expire_lobby", json!({
            "threadId": "group-lobby-deadline",
            "expectedGeneration": first["expectedGeneration"],
            "expectedDeadlineAt": first["deadlineAt"],
            "expectedTimeoutToken": first["timeoutToken"],
            "now": 300_100
        }));
        assert!(stale.is_null());

        let expired = execute(&mut store, "expire_lobby", json!({
            "threadId": "group-lobby-deadline",
            "expectedGeneration": second["expectedGeneration"],
            "expectedDeadlineAt": second["deadlineAt"],
            "expectedTimeoutToken": second["timeoutToken"],
            "now": 300_200
        }));
        assert_eq!(expired["status"], "ended");
    }

    #[test]
    fn turn_timeout_snapshot_is_validated_by_rust_against_generation_and_turn() {
        let mut store = CaroServiceStore::default();
        create_pvp(&mut store, "group-timeout", "X");
        execute(&mut store, "join", json!({
            "threadId": "group-timeout", "uid": "guest", "name": "Guest", "now": 20
        }));

        let session = execute(&mut store, "get", json!({ "threadId": "group-timeout" }));
        let generation = session["_generation"].as_u64().unwrap();
        let snapshot_payload = json!({
            "threadId": "group-timeout",
            "expectedGeneration": generation,
            "expectedMoves": 0,
            "expectedSymbol": "X",
            "expectedUid": "host"
        });
        let snapshot = execute(&mut store, "validate_turn_timeout", snapshot_payload.clone());
        assert_eq!(snapshot["session"]["status"], "active");
        assert_eq!(snapshot["player"]["uid"], "host");
        assert_eq!(snapshot["symbol"], "X");

        execute(&mut store, "move", json!({
            "threadId": "group-timeout", "uid": "host", "cellNumber": 1, "now": 21
        }));
        assert!(execute(&mut store, "validate_turn_timeout", snapshot_payload).is_null());
    }

    #[test]
    fn lobby_expiry_rejects_a_stale_generation_after_room_replacement() {
        let mut store = CaroServiceStore::default();
        create_pvp(&mut store, "group-lobby-generation", "X");
        let old = execute(&mut store, "get", json!({
            "threadId": "group-lobby-generation"
        }));
        let old_generation = old["_generation"].as_u64().unwrap();

        execute(&mut store, "stop", json!({ "threadId": "group-lobby-generation", "now": 20 }));
        create_pvp(&mut store, "group-lobby-generation", "O");
        let current = execute(&mut store, "get", json!({
            "threadId": "group-lobby-generation"
        }));
        let current_generation = current["_generation"].as_u64().unwrap();
        assert_ne!(old_generation, current_generation);

        let stale = execute(&mut store, "expire_lobby", json!({
            "threadId": "group-lobby-generation",
            "expectedGeneration": old_generation
        }));
        assert!(stale.is_null());
        assert_eq!(execute(&mut store, "get", json!({
            "threadId": "group-lobby-generation"
        }))["status"], "waiting");

        let expired = execute(&mut store, "expire_lobby", json!({
            "threadId": "group-lobby-generation",
            "expectedGeneration": current_generation
        }));
        assert_eq!(expired["status"], "ended");
    }

    #[test]
    fn lobby_expiry_and_finish_are_group_scoped() {
        let mut store = CaroServiceStore::default();
        create_pvp(&mut store, "group-a", "X");
        create_pvp(&mut store, "group-b", "O");
        let expired = execute(&mut store, "expire_lobby", json!({ "threadId": "group-a" }));
        assert_eq!(expired["status"], "ended");
        assert_eq!(execute(&mut store, "get", json!({ "threadId": "group-b" }))["status"], "waiting");
        assert_eq!(execute(&mut store, "finish", json!({ "threadId": "group-a" })), true);
        assert!(execute(&mut store, "get", json!({ "threadId": "group-a" })).is_null());
    }

    #[test]
    fn active_session_cannot_be_replaced_until_ended() {
        let mut store = CaroServiceStore::default();
        let first = execute(&mut store, "start_solo", json!({
            "threadId": "group-restart", "uid": "u1", "now": 1
        }));
        assert_eq!(first["ok"], true);
        assert_eq!(execute(&mut store, "start_pvp", json!({
            "threadId": "group-restart", "uid": "u2", "now": 2
        }))["code"], "RUNNING");
        execute(&mut store, "stop", json!({ "threadId": "group-restart", "now": 3 }));
        assert_eq!(execute(&mut store, "start_pvp", json!({
            "threadId": "group-restart", "uid": "u2", "now": 4
        }))["ok"], true);
    }
}
