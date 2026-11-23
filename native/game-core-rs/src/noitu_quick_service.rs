use serde_json::{json, Value};
use std::collections::HashMap;

const DURATION_MS: i64 = 60_000;
const CORRECT_BONUS_MS: i64 = 1_000;
const WRONG_PENALTY_MS: i64 = 5_000;

#[derive(Default)]
pub struct NoituQuickServiceStore {
    sessions: HashMap<String, Value>,
}

fn text_field(value: &Value, key: &str, fallback: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or(fallback).to_string()
}

fn number_field(value: &Value, key: &str, fallback: i64) -> i64 {
    value.get(key)
        .and_then(|item| item.as_i64().or_else(|| item.as_f64().map(|number| number as i64)))
        .unwrap_or(fallback)
}

fn remaining_ms(session: &Value, now: i64) -> i64 {
    number_field(session, "expiresAt", 0).saturating_sub(now).max(0)
}

fn refresh_expiry_ticket(session: &mut Value) {
    let deadline = number_field(session, "expiresAt", 0);
    let token = number_field(session, "_expiryToken", 0).saturating_add(1);
    session["expiryDeadlineAt"] = json!(deadline);
    session["_expiryToken"] = json!(token);
}

fn failure(code: &str) -> Value {
    json!({ "ok": false, "code": code })
}

impl NoituQuickServiceStore {
    fn finish_session(&mut self, thread_id: &str) -> Option<Value> {
        let mut session = self.sessions.remove(thread_id)?;
        session["status"] = json!("finished");
        if session.get("game").is_some_and(Value::is_object) {
            session["game"]["status"] = json!("finished");
        }
        Some(session)
    }

    pub fn execute(&mut self, operation: &str, payload: Value) -> Result<Value, String> {
        let thread_id = text_field(&payload, "threadId", "");
        match operation {
            "start" => {
                let now = number_field(&payload, "now", 0);
                if let Some(current) = self.sessions.get(&thread_id) {
                    if current.get("status").and_then(Value::as_str) == Some("active")
                        && remaining_ms(current, now) > 0
                    {
                        return Ok(json!({
                            "ok": false,
                            "code": "RUNNING",
                            "session": current
                        }));
                    }
                }

                let player_id = text_field(&payload, "playerId", "");
                let player_name = text_field(&payload, "playerName", "Người chơi");
                let created = crate::noitu_session_operation_inner("create", json!({
                    "threadId": thread_id,
                    "ownerId": player_id,
                    "ownerName": player_name,
                    "startPhrase": payload.get("startPhrase").cloned().unwrap_or(Value::Null),
                    "randomValue": payload.get("randomValue").cloned().unwrap_or(Value::Null),
                    "now": now
                }))?;
                let game = created.get("session").cloned()
                    .ok_or_else(|| "Rust Nối Từ Tốc Độ không tạo được game session".to_string())?;

                let session = json!({
                    "threadId": thread_id,
                    "playerId": player_id,
                    "playerName": player_name,
                    "status": "active",
                    "game": game,
                    "score": 0,
                    "correct": 0,
                    "wrong": 0,
                    "startedAt": now,
                    "expiresAt": now.saturating_add(DURATION_MS),
                    "expiryDeadlineAt": now.saturating_add(DURATION_MS),
                    "_expiryToken": 0
                });
                self.sessions.insert(thread_id, session.clone());
                Ok(json!({ "ok": true, "session": session }))
            }
            "submit" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(failure("NO_GAME"));
                };
                if session.get("status").and_then(Value::as_str) != Some("active") {
                    return Ok(failure("NO_GAME"));
                }

                let player_id = text_field(&payload, "playerId", "");
                if session.get("playerId").and_then(Value::as_str) != Some(player_id.as_str()) {
                    return Ok(failure("NOT_PLAYER"));
                }

                let now = number_field(&payload, "now", 0);
                if remaining_ms(&session, now) <= 0 {
                    let ended = self.finish_session(&thread_id).unwrap_or(Value::Null);
                    return Ok(json!({
                        "ok": false,
                        "code": "TIME_UP",
                        "session": ended
                    }));
                }

                let action = crate::noitu_session_operation_inner("play", json!({
                    "session": session.get("game").cloned().unwrap_or(Value::Null),
                    "uid": player_id,
                    "value": text_field(&payload, "value", ""),
                    "now": now
                }))?;
                let Some(updated_game) = action.get("session").cloned() else {
                    return Err("Rust Nối Từ Tốc Độ không trả game session sau lượt chơi".to_string());
                };
                let result = action.get("result").cloned()
                    .unwrap_or_else(|| json!({ "ok": false, "code": "INVALID_RESULT" }));
                session["game"] = updated_game;

                if result.get("ok").and_then(Value::as_bool) == Some(true) {
                    session["score"] = json!(number_field(&session, "score", 0).saturating_add(1));
                    session["correct"] = json!(number_field(&session, "correct", 0).saturating_add(1));
                    session["expiresAt"] = json!(number_field(&session, "expiresAt", now).saturating_add(CORRECT_BONUS_MS));
                    refresh_expiry_ticket(&mut session);
                    let remaining = remaining_ms(&session, now);
                    self.sessions.insert(thread_id, session.clone());
                    return Ok(json!({
                        "ok": true,
                        "code": "CORRECT",
                        "phrase": result.get("phrase").cloned().unwrap_or(Value::Null),
                        "score": session["score"],
                        "remainingMs": remaining,
                        "session": session
                    }));
                }

                let code = result.get("code").and_then(Value::as_str).unwrap_or("");
                if ["WRONG_LINK", "INVALID_PHRASE", "DUPLICATE"].contains(&code) {
                    session["wrong"] = json!(number_field(&session, "wrong", 0).saturating_add(1));
                    session["expiresAt"] = json!(number_field(&session, "expiresAt", now).saturating_sub(WRONG_PENALTY_MS));
                    refresh_expiry_ticket(&mut session);
                    if remaining_ms(&session, now) <= 0 {
                        self.sessions.insert(thread_id.clone(), session);
                        let ended = self.finish_session(&thread_id).unwrap_or(Value::Null);
                        return Ok(json!({
                            "ok": false,
                            "code": "TIME_UP",
                            "reason": code,
                            "session": ended
                        }));
                    }
                }

                let remaining = remaining_ms(&session, now);
                self.sessions.insert(thread_id, session.clone());
                let mut output = result;
                if let Some(object) = output.as_object_mut() {
                    object.insert("remainingMs".to_string(), json!(remaining));
                    object.insert("session".to_string(), session);
                }
                Ok(output)
            }
            "finish" => Ok(self.finish_session(&thread_id).unwrap_or(Value::Null)),
            "stop" => {
                let Some(current) = self.sessions.get(&thread_id) else {
                    return Ok(failure("NO_GAME"));
                };
                let player_id = text_field(&payload, "playerId", "");
                if current.get("playerId").and_then(Value::as_str) != Some(player_id.as_str()) {
                    return Ok(failure("NOT_PLAYER"));
                }
                let ended = self.finish_session(&thread_id).unwrap_or(Value::Null);
                Ok(json!({ "ok": true, "session": ended }))
            }
            "remaining_ms" => {
                let snapshot = payload.get("session")
                    .filter(|value| value.is_object())
                    .or_else(|| self.sessions.get(&thread_id));
                let remaining = snapshot
                    .map(|session| remaining_ms(session, number_field(&payload, "now", 0)))
                    .unwrap_or(0);
                Ok(json!(remaining))
            }
            "schedule_expiry" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(Value::Null);
                };
                if session.get("status").and_then(Value::as_str) != Some("active") {
                    return Ok(Value::Null);
                }
                let deadline = number_field(&session, "expiresAt", 0);
                if deadline <= 0 {
                    return Ok(Value::Null);
                }
                let token = number_field(&session, "_expiryToken", 0).saturating_add(1);
                session["expiryDeadlineAt"] = json!(deadline);
                session["_expiryToken"] = json!(token);
                self.sessions.insert(thread_id, session.clone());
                Ok(json!({
                    "session": session,
                    "deadlineAt": deadline,
                    "timeoutToken": token
                }))
            }
            "expire" => {
                let Some(session) = self.sessions.get(&thread_id) else {
                    return Ok(Value::Null);
                };
                if session.get("status").and_then(Value::as_str) != Some("active") {
                    return Ok(Value::Null);
                }
                let deadline = number_field(&payload, "expectedDeadlineAt", -1);
                let token = number_field(&payload, "expectedTimeoutToken", -1);
                if deadline < 0 || token < 0 ||
                    number_field(session, "expiryDeadlineAt", -2) != deadline ||
                    number_field(session, "_expiryToken", -2) != token ||
                    number_field(session, "expiresAt", -1) != deadline ||
                    number_field(&payload, "now", 0) < deadline
                {
                    return Ok(Value::Null);
                }
                Ok(self.finish_session(&thread_id).map(|session| json!({
                    "ok": true,
                    "code": "TIME_UP",
                    "session": session
                })).unwrap_or(Value::Null))
            }
            "get" => Ok(self.sessions.get(&thread_id).cloned().unwrap_or(Value::Null)),
            "list" => Ok(Value::Array(self.sessions.values().cloned().collect())),
            "import" | "replace" => {
                let session = payload.get("session").cloned()
                    .ok_or_else(|| "Nối Từ Tốc Độ import thiếu session".to_string())?;
                if !session.is_object() {
                    return Err("Nối Từ Tốc Độ import session không hợp lệ".to_string());
                }
                if text_field(&session, "threadId", "") != thread_id {
                    return Err("Nối Từ Tốc Độ import sai threadId".to_string());
                }
                self.sessions.insert(thread_id, session.clone());
                Ok(json!({ "ok": true, "session": session }))
            }
            "delete" => Ok(json!(self.sessions.remove(&thread_id).is_some())),
            "clear" => {
                let count = self.sessions.len();
                self.sessions.clear();
                Ok(json!(count))
            }
            _ => Err(format!("unknown Rust Nối Từ Tốc Độ service operation: {operation}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn execute(store: &mut NoituQuickServiceStore, operation: &str, payload: Value) -> Value {
        store.execute(operation, payload).expect("quick service operation should succeed")
    }

    fn start(store: &mut NoituQuickServiceStore, thread_id: &str, now: i64) -> Value {
        execute(store, "start", json!({
            "threadId": thread_id,
            "playerId": "p1",
            "playerName": "Player 1",
            "startPhrase": "học sinh",
            "now": now
        }))
    }

    #[test]
    fn correct_answer_scores_and_adds_one_second_in_rust() {
        let mut store = NoituQuickServiceStore::default();
        let started = start(&mut store, "quick-a", 1_000);
        assert_eq!(started["ok"], true);
        assert_eq!(started["session"]["expiresAt"], 61_000);
        let played = execute(&mut store, "submit", json!({
            "threadId": "quick-a", "playerId": "p1",
            "value": "sinh viên", "now": 2_000
        }));
        assert_eq!(played["ok"], true);
        assert_eq!(played["code"], "CORRECT");
        assert_eq!(played["score"], 1);
        assert_eq!(played["remainingMs"], 60_000);
        assert_eq!(played["session"]["correct"], 1);
        assert_eq!(played["session"]["game"]["moves"], 1);
    }

    #[test]
    fn wrong_answer_penalizes_five_seconds_and_keeps_the_session() {
        let mut store = NoituQuickServiceStore::default();
        start(&mut store, "quick-b", 1_000);
        let played = execute(&mut store, "submit", json!({
            "threadId": "quick-b", "playerId": "p1",
            "value": "bàn ghế", "now": 2_000
        }));
        assert_eq!(played["ok"], false);
        assert_eq!(played["code"], "WRONG_LINK");
        assert_eq!(played["expected"], "sinh");
        assert_eq!(played["remainingMs"], 54_000);
        assert_eq!(played["session"]["wrong"], 1);
        assert_eq!(played["session"]["expiresAt"], 56_000);
    }

    #[test]
    fn time_up_finishes_and_removes_session() {
        let mut store = NoituQuickServiceStore::default();
        start(&mut store, "quick-c", 1_000);
        let expired = execute(&mut store, "submit", json!({
            "threadId": "quick-c", "playerId": "p1",
            "value": "sinh viên", "now": 62_000
        }));
        assert_eq!(expired["code"], "TIME_UP");
        assert_eq!(expired["session"]["status"], "finished");
        assert_eq!(expired["session"]["game"]["status"], "finished");
        assert!(execute(&mut store, "get", json!({"threadId":"quick-c"})).is_null());
    }

    #[test]
    fn expiry_ticket_rejects_early_and_replaced_callbacks_and_finishes_in_rust() {
        let mut store = NoituQuickServiceStore::default();
        start(&mut store, "quick-expiry-ticket", 1_000);

        let first = execute(&mut store, "schedule_expiry", json!({
            "threadId":"quick-expiry-ticket",
            "now":1_000
        }));
        assert_eq!(first["deadlineAt"], 61_000);

        let early = execute(&mut store, "expire", json!({
            "threadId":"quick-expiry-ticket",
            "expectedDeadlineAt":first["deadlineAt"],
            "expectedTimeoutToken":first["timeoutToken"],
            "now":60_999
        }));
        assert!(early.is_null());

        // A correct answer extends the deadline and invalidates the old expiry ticket.
        let played = execute(&mut store, "submit", json!({
            "threadId":"quick-expiry-ticket",
            "playerId":"p1",
            "value":"sinh viên",
            "now":2_000
        }));
        assert_eq!(played["ok"], true);
        assert_eq!(played["session"]["expiresAt"], 62_000);
        let stale = execute(&mut store, "expire", json!({
            "threadId":"quick-expiry-ticket",
            "expectedDeadlineAt":first["deadlineAt"],
            "expectedTimeoutToken":first["timeoutToken"],
            "now":61_000
        }));
        assert!(stale.is_null());

        let second = execute(&mut store, "schedule_expiry", json!({
            "threadId":"quick-expiry-ticket",
            "now":2_000
        }));
        assert_eq!(second["deadlineAt"], 62_000);
        let rescheduled_stale = execute(&mut store, "expire", json!({
            "threadId":"quick-expiry-ticket",
            "expectedDeadlineAt":first["deadlineAt"],
            "expectedTimeoutToken":first["timeoutToken"],
            "now":62_000
        }));
        assert!(rescheduled_stale.is_null());

        let expired = execute(&mut store, "expire", json!({
            "threadId":"quick-expiry-ticket",
            "expectedDeadlineAt":second["deadlineAt"],
            "expectedTimeoutToken":second["timeoutToken"],
            "now":62_000
        }));
        assert_eq!(expired["code"], "TIME_UP");
        assert_eq!(expired["session"]["status"], "finished");
        assert_eq!(expired["session"]["game"]["status"], "finished");
        assert!(execute(&mut store, "get", json!({"threadId":"quick-expiry-ticket"})).is_null());
    }

    #[test]
    fn remaining_time_uses_a_supplied_snapshot_even_after_session_removal() {
        let mut store = NoituQuickServiceStore::default();
        let remaining = execute(&mut store, "remaining_ms", json!({
            "threadId":"already-finished",
            "session":{"expiresAt":57_000},
            "now":3_000
        }));
        assert_eq!(remaining, json!(54_000));
    }

    #[test]
    fn remaining_time_is_read_from_the_rust_session_and_never_goes_negative() {
        let mut store = NoituQuickServiceStore::default();
        start(&mut store, "quick-remaining", 1_000);
        assert_eq!(execute(&mut store, "remaining_ms", json!({
            "threadId":"quick-remaining","now":1_000
        })), json!(60_000));
        assert_eq!(execute(&mut store, "remaining_ms", json!({
            "threadId":"quick-remaining","now":61_001
        })), json!(0));
        assert_eq!(execute(&mut store, "remaining_ms", json!({
            "threadId":"missing","now":1_000
        })), json!(0));
    }

    #[test]
    fn ownership_stop_and_group_isolation_are_enforced() {
        let mut store = NoituQuickServiceStore::default();
        start(&mut store, "quick-d", 1_000);
        start(&mut store, "quick-e", 1_000);
        assert_eq!(execute(&mut store, "submit", json!({
            "threadId":"quick-d", "playerId":"p2", "value":"sinh viên", "now":2_000
        }))["code"], "NOT_PLAYER");
        assert_eq!(execute(&mut store, "stop", json!({
            "threadId":"quick-d", "playerId":"p2"
        }))["code"], "NOT_PLAYER");
        assert_eq!(execute(&mut store, "stop", json!({
            "threadId":"quick-d", "playerId":"p1"
        }))["ok"], true);
        assert!(execute(&mut store, "get", json!({"threadId":"quick-d"})).is_null());
        assert!(!execute(&mut store, "get", json!({"threadId":"quick-e"})).is_null());
    }
}
