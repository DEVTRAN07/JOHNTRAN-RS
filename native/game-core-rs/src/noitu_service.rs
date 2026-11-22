use serde_json::{json, Value};
use std::collections::HashMap;

#[derive(Default)]
pub struct NoituServiceStore {
    sessions: HashMap<String, Value>,
}

fn text_field(value: &Value, key: &str, fallback: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or(fallback).to_string()
}

fn failure(code: &str, session: Option<&Value>) -> Value {
    match session {
        Some(session) => json!({ "ok": false, "code": code, "session": session }),
        None => json!({ "ok": false, "code": code }),
    }
}

impl NoituServiceStore {
    fn save(&mut self, session: Value) {
        let thread_id = text_field(&session, "threadId", "");
        self.sessions.insert(thread_id, session);
    }

    pub fn execute(&mut self, operation: &str, payload: Value) -> Result<Value, String> {
        let thread_id = text_field(&payload, "threadId", "");
        match operation {
            "start" => {
                if let Some(current) = self.sessions.get(&thread_id) {
                    if current.get("status").and_then(Value::as_str) == Some("active") {
                        return Ok(failure("RUNNING", Some(current)));
                    }
                }
                let created = crate::noitu_session_operation_inner("create", json!({
                    "threadId": thread_id,
                    "ownerId": text_field(&payload, "ownerId", ""),
                    "ownerName": text_field(&payload, "ownerName", "Player"),
                    "startPhrase": payload.get("startPhrase").cloned().unwrap_or(Value::Null),
                    "randomValue": payload.get("randomValue").cloned().unwrap_or(Value::Null),
                    "now": payload.get("now").cloned().unwrap_or_else(|| json!(0))
                }))?;
                let session = created.get("session").cloned()
                    .ok_or_else(|| "Rust Nối Từ không tạo được session".to_string())?;
                self.save(session.clone());
                Ok(json!({ "ok": true, "session": session }))
            }
            "import" | "replace" => {
                let session = payload.get("session").cloned()
                    .ok_or_else(|| "Nối Từ session import thiếu session".to_string())?;
                if !session.is_object() {
                    return Err("Nối Từ session import không hợp lệ".to_string());
                }
                if text_field(&session, "threadId", "") != thread_id {
                    return Err("Nối Từ session import sai threadId".to_string());
                }
                self.save(session.clone());
                Ok(json!({ "ok": true, "session": session }))
            }
            "join" | "leave" | "play" | "pass" => {
                let Some(current) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(failure("NO_GAME", None));
                };
                let mut input = payload.clone();
                input["session"] = current.clone();
                let action = crate::noitu_session_operation_inner(operation, input)?;
                let Some(updated) = action.get("session").cloned() else {
                    return Err("Rust Nối Từ không trả session sau thao tác".to_string());
                };
                let result = action.get("result").cloned()
                    .unwrap_or_else(|| json!({ "ok": false, "code": "INVALID_RESULT" }));
                if operation == "leave" && result.get("empty").and_then(Value::as_bool) == Some(true) {
                    self.sessions.remove(&thread_id);
                    return Ok(json!({ "result": result, "session": updated, "removed": true }));
                }
                self.save(updated.clone());
                Ok(json!({ "result": result, "session": updated, "removed": false }))
            }
            "stop" => {
                let Some(mut session) = self.sessions.remove(&thread_id) else {
                    return Ok(Value::Null);
                };
                session["status"] = json!("stopped");
                Ok(session)
            }
            "get" => Ok(self.sessions.get(&thread_id).cloned().unwrap_or(Value::Null)),
            "list" => Ok(Value::Array(self.sessions.values().cloned().collect())),
            "delete" => Ok(json!(self.sessions.remove(&thread_id).is_some())),
            "clear" => {
                let count = self.sessions.len();
                self.sessions.clear();
                Ok(json!(count))
            }
            _ => Err(format!("unknown Nối Từ service operation: {operation}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn execute(store: &mut NoituServiceStore, operation: &str, payload: Value) -> Value {
        store.execute(operation, payload).expect("Nối Từ service operation should succeed")
    }

    fn start(store: &mut NoituServiceStore, thread_id: &str) -> Value {
        execute(store, "start", json!({
            "threadId": thread_id,
            "ownerId": "p1",
            "ownerName": "Player 1",
            "startPhrase": "học sinh",
            "now": 100
        }))
    }

    #[test]
    fn creates_unique_group_sessions_and_rejects_duplicate_start() {
        let mut store = NoituServiceStore::default();
        let first = start(&mut store, "group-a");
        assert_eq!(first["ok"], true);
        assert_eq!(first["session"]["turnUid"], "p1");
        assert_eq!(execute(&mut store, "start", json!({
            "threadId": "group-a", "ownerId": "p2",
            "ownerName": "Player 2", "startPhrase": "bông hoa", "now": 101
        }))["code"], "RUNNING");
        assert_eq!(start(&mut store, "group-b")["ok"], true);
        assert_eq!(execute(&mut store, "list", json!([])).as_array().unwrap().len(), 2);
    }

    #[test]
    fn joins_rotates_turns_and_scores_in_rust_owned_state() {
        let mut store = NoituServiceStore::default();
        start(&mut store, "group-game");
        let joined = execute(&mut store, "join", json!({
            "threadId": "group-game", "uid": "p2", "name": "Player 2"
        }));
        assert_eq!(joined["result"]["ok"], true);
        assert_eq!(joined["session"]["players"].as_array().unwrap().len(), 2);

        let first = execute(&mut store, "play", json!({
            "threadId": "group-game", "uid": "p1",
            "value": "sinh viên", "now": 101
        }));
        assert_eq!(first["result"]["ok"], true);
        assert_eq!(first["result"]["nextPlayer"]["uid"], "p2");

        let second = execute(&mut store, "play", json!({
            "threadId": "group-game", "uid": "p2",
            "value": "viên chức", "now": 102
        }));
        assert_eq!(second["result"]["ok"], true);
        assert_eq!(second["session"]["moves"], 2);
        assert_eq!(second["session"]["players"][0]["points"], 1);
        assert_eq!(second["session"]["players"][1]["points"], 1);
    }

    #[test]
    fn rejects_invalid_turns_and_transfers_owner_when_leaving() {
        let mut store = NoituServiceStore::default();
        start(&mut store, "group-leave");
        execute(&mut store, "join", json!({
            "threadId": "group-leave", "uid": "p2", "name": "Player 2"
        }));
        execute(&mut store, "join", json!({
            "threadId": "group-leave", "uid": "p3", "name": "Player 3"
        }));
        assert_eq!(execute(&mut store, "play", json!({
            "threadId": "group-leave", "uid": "p2", "value": "sinh viên"
        }))["result"]["code"], "NOT_TURN");
        let left = execute(&mut store, "leave", json!({
            "threadId": "group-leave", "uid": "p1"
        }));
        assert_eq!(left["result"]["ok"], true);
        assert_eq!(left["session"]["ownerId"], "p2");
        assert_eq!(left["session"]["turnUid"], "p2");
    }

    #[test]
    fn pass_stop_import_and_clear_keep_store_consistent() {
        let mut store = NoituServiceStore::default();
        start(&mut store, "group-pass");
        execute(&mut store, "join", json!({
            "threadId": "group-pass", "uid": "p2", "name": "Player 2"
        }));
        assert_eq!(execute(&mut store, "pass", json!({
            "threadId": "group-pass", "uid": "p1"
        }))["result"]["nextPlayer"]["uid"], "p2");
        let mut snapshot = execute(&mut store, "get", json!({ "threadId": "group-pass" }));
        snapshot["mode"] = json!("solo_bot");
        execute(&mut store, "replace", json!({
            "threadId": "group-pass", "session": snapshot
        }));
        assert_eq!(execute(&mut store, "get", json!({ "threadId": "group-pass" }))["mode"], "solo_bot");
        assert_eq!(execute(&mut store, "stop", json!({ "threadId": "group-pass" }))["status"], "stopped");
        assert!(execute(&mut store, "get", json!({ "threadId": "group-pass" })).is_null());
        start(&mut store, "group-clear");
        assert_eq!(execute(&mut store, "clear", json!([])), 1);
    }
}
