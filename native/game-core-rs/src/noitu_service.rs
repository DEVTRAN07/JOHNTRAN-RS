use serde_json::{json, Value};
use std::collections::HashMap;

#[derive(Default)]
pub struct NoituServiceStore {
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

fn solo_turn_stages(now: i64, ends_at: i64) -> Vec<Value> {
    let remaining_ms = ends_at.saturating_sub(now);
    let mut stages = Vec::with_capacity(3);
    if remaining_ms > 30_000 {
        stages.push(json!({ "stage": "sleepy", "deadlineAt": now.saturating_add(30_000) }));
    }
    if remaining_ms > 10_000 {
        stages.push(json!({ "stage": "afraid", "deadlineAt": now.saturating_add(50_000) }));
    }
    stages.push(json!({ "stage": "expiry", "deadlineAt": ends_at }));
    stages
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
            "add_score" => {
                let data = payload.get("data").unwrap_or(&Value::Null);
                let points = payload.get("points").unwrap_or(&Value::Null);
                let mode = text_field(&payload, "mode", "");
                let month = text_field(&payload, "month", "");
                let add_move = payload.get("move").and_then(Value::as_bool).unwrap_or(false);
                let add_bot_win = payload.get("botWin").and_then(Value::as_bool).unwrap_or(false);
                Ok(crate::noitu_ranking::add_score(
                    data, points, &mode, &month, add_move, add_bot_win
                ))
            }
            "reset_profile" => {
                let data = payload.get("data").unwrap_or(&Value::Null);
                let mode = text_field(&payload, "mode", "all");
                Ok(crate::noitu_ranking::reset_profile(data, &mode))
            }
            "leaderboard" => {
                let mode = text_field(&payload, "mode", "all");
                let month = payload.get("month").and_then(Value::as_str);
                Ok(crate::noitu_ranking::leaderboard(
                    payload.get("rows").unwrap_or(&Value::Null),
                    &mode,
                    month
                ))
            }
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
            "solo_create" => {
                if thread_id.trim().is_empty() {
                    return Ok(failure("INVALID_INPUT", None));
                }
                if let Some(current) = self.sessions.get(&thread_id) {
                    if current.get("status").and_then(Value::as_str) == Some("active") {
                        return Ok(failure("RUNNING", Some(current)));
                    }
                }

                let owner_id = text_field(&payload, "ownerId", "");
                if owner_id.trim().is_empty() {
                    return Ok(failure("INVALID_INPUT", None));
                }
                let owner_name = text_field(&payload, "ownerName", "Người chơi");
                let bot_uid = text_field(&payload, "botUid", "");
                if bot_uid.trim().is_empty() || bot_uid == owner_id {
                    return Ok(failure("INVALID_INPUT", None));
                }
                let now = payload.get("now").cloned().unwrap_or_else(|| json!(0));
                let random_value = payload.get("randomValue").cloned().unwrap_or(Value::Null);
                let opening = crate::noitu_ai::execute("choose_opening", json!({
                    "randomValue": random_value
                }))?;
                let start_phrase = opening.get("phrase").and_then(Value::as_str)
                    .ok_or_else(|| "Rust Nối Từ AI không chọn được từ mở màn".to_string())?;

                let created = crate::noitu_session_operation_inner("create", json!({
                    "threadId": thread_id,
                    "ownerId": owner_id,
                    "ownerName": owner_name,
                    "startPhrase": start_phrase,
                    "now": now
                }))?;
                let Some(mut session) = created.get("session").cloned() else {
                    return Err("Rust Nối Từ Solo không tạo được session người chơi".to_string());
                };

                let joined = crate::noitu_session_operation_inner("join", json!({
                    "session": session,
                    "uid": bot_uid,
                    "name": "JOHNTRAN AI"
                }))?;
                let Some(joined_session) = joined.get("session").cloned() else {
                    return Err("Rust Nối Từ Solo không thêm được người chơi AI".to_string());
                };
                session = joined_session;
                let join_result = joined.get("result").cloned().unwrap_or(Value::Null);
                if join_result.get("ok").and_then(Value::as_bool) != Some(true) {
                    return Ok(failure("AI_INIT_FAILED", Some(&session)));
                }

                let opening_phrase = session.get("currentPhrase").cloned().unwrap_or(Value::Null);
                let opening_display = opening_phrase.get("display").cloned().unwrap_or(Value::Null);
                let opening_normalized = opening_phrase.get("normalized").cloned().unwrap_or(Value::Null);
                session["mode"] = json!("solo_bot");
                session["humanUid"] = json!(owner_id);
                session["botUid"] = json!(bot_uid);
                session["turnUid"] = json!(owner_id);
                session["currentPhrase"] = opening_phrase;
                session["used"] = json!([opening_normalized]);
                session["history"] = json!([opening_display]);
                session["soloWrongAttempts"] = json!(0);
                session["soloTurnToken"] = json!(0);
                session["processing"] = json!(false);
                session["soloTurnStartedAt"] = Value::Null;
                session["soloTurnEndsAt"] = Value::Null;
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
            "solo_start_turn" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(failure("NO_GAME", None));
                };
                if session.get("status").and_then(Value::as_str) != Some("active")
                    || session.get("mode").and_then(Value::as_str) != Some("solo_bot")
                {
                    return Ok(failure("NOT_SOLO_GAME", Some(&session)));
                }

                let token = number_field(&session, "soloTurnToken", 0).saturating_add(1);
                let started_at = number_field(&payload, "now", 0);
                let duration_ms = number_field(&payload, "durationMs", 60_000).max(0);
                let ends_at = started_at.saturating_add(duration_ms);
                session["soloTurnToken"] = json!(token);
                session["soloTurnStartedAt"] = json!(started_at);
                session["soloTurnEndsAt"] = json!(ends_at);
                session["processing"] = json!(false);
                let stages = solo_turn_stages(started_at, ends_at);
                self.save(session.clone());

                Ok(json!({
                    "ok": true,
                    "current": true,
                    "token": token,
                    "startedAt": started_at,
                    "endsAt": ends_at,
                    "stages": stages,
                    "session": session
                }))
            }
            "solo_begin_turn" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(failure("NO_GAME", None));
                };
                if session.get("status").and_then(Value::as_str) != Some("active")
                    || session.get("mode").and_then(Value::as_str) != Some("solo_bot")
                {
                    return Ok(failure("NOT_SOLO_GAME", Some(&session)));
                }

                let token = number_field(&session, "soloTurnToken", 0).saturating_add(1);
                let started_at = number_field(&payload, "now", 0);
                let duration_ms = number_field(&payload, "durationMs", 60_000).max(0);
                let ends_at = started_at.saturating_add(duration_ms);
                session["soloTurnToken"] = json!(token);
                session["soloTurnStartedAt"] = json!(started_at);
                session["soloTurnEndsAt"] = json!(ends_at);
                session["processing"] = json!(false);
                self.save(session.clone());

                Ok(json!({
                    "ok": true,
                    "token": token,
                    "startedAt": started_at,
                    "endsAt": ends_at,
                    "session": session
                }))
            }
            "solo_turn_deadlines" => {
                let Some(session) = self.sessions.get(&thread_id) else {
                    return Ok(failure("NO_GAME", None));
                };
                if session.get("status").and_then(Value::as_str) != Some("active")
                    || session.get("mode").and_then(Value::as_str) != Some("solo_bot")
                {
                    return Ok(failure("NOT_SOLO_GAME", Some(session)));
                }

                let expected_token = number_field(&payload, "token", -1);
                let actual_token = number_field(session, "soloTurnToken", 0);
                if expected_token < 0 || expected_token != actual_token {
                    return Ok(failure("STALE_TURN", Some(session)));
                }

                let Some(ends_at) = session.get("soloTurnEndsAt").and_then(Value::as_i64) else {
                    return Ok(failure("TURN_NOT_STARTED", Some(session)));
                };
                let now = number_field(&payload, "now", 0);
                let stages = solo_turn_stages(now, ends_at);

                Ok(json!({
                    "ok": true,
                    "current": true,
                    "token": actual_token,
                    "startedAt": session.get("soloTurnStartedAt").cloned().unwrap_or(Value::Null),
                    "endsAt": ends_at,
                    "stages": stages
                }))
            }
            "solo_expiry_decision" => {
                let Some(session) = self.sessions.get(&thread_id) else {
                    return Ok(failure("NO_GAME", None));
                };
                if session.get("status").and_then(Value::as_str) != Some("active")
                    || session.get("mode").and_then(Value::as_str) != Some("solo_bot")
                {
                    return Ok(failure("NOT_SOLO_GAME", Some(session)));
                }

                let expected_token = number_field(&payload, "token", -1);
                let actual_token = number_field(session, "soloTurnToken", 0);
                if expected_token < 0 || expected_token != actual_token {
                    return Ok(failure("STALE_TURN", Some(session)));
                }
                let Some(ends_at) = session.get("soloTurnEndsAt").and_then(Value::as_i64) else {
                    return Ok(failure("TURN_NOT_STARTED", Some(session)));
                };

                let now = number_field(&payload, "now", 0);
                let remaining_ms = ends_at.saturating_sub(now).max(0);
                let processing = session.get("processing").and_then(Value::as_bool).unwrap_or(false);
                let retry_after_ms = if remaining_ms > 0 {
                    Some(remaining_ms.max(100))
                } else if processing {
                    Some(250)
                } else {
                    None
                };

                if let Some(retry_after_ms) = retry_after_ms {
                    Ok(json!({
                        "ok": true, "current": true, "action": "retry",
                        "retryAfterMs": retry_after_ms, "remainingMs": remaining_ms,
                        "processing": processing, "token": actual_token
                    }))
                } else {
                    Ok(json!({
                        "ok": true, "current": true, "action": "expire",
                        "retryAfterMs": 0, "remainingMs": 0,
                        "processing": false, "token": actual_token
                    }))
                }
            }
            "solo_check_turn" => {
                let expected_token = number_field(&payload, "token", -1);
                let now = number_field(&payload, "now", 0);
                let Some(session) = self.sessions.get(&thread_id) else {
                    return Ok(json!({
                        "ok": true, "current": false, "expired": false,
                        "remainingMs": 0, "processing": false
                    }));
                };
                let current = session.get("status").and_then(Value::as_str) == Some("active")
                    && session.get("mode").and_then(Value::as_str) == Some("solo_bot")
                    && number_field(session, "soloTurnToken", 0) == expected_token
                    && expected_token >= 0;
                // Older command integrations may set the legacy JS field directly
                // before the first Rust-owned turn starts. Accept it only when Rust
                // has no deadline yet; once present, Rust remains authoritative.
                let deadline = session.get("soloTurnEndsAt").and_then(Value::as_i64)
                    .or_else(|| payload.get("legacyEndsAt").and_then(Value::as_i64));
                let remaining_ms = deadline
                    .map(|deadline| deadline.saturating_sub(now).max(0))
                    .unwrap_or(i64::MAX);
                let expired = current && deadline.is_some() && remaining_ms == 0;
                let processing = session.get("processing").and_then(Value::as_bool).unwrap_or(false);
                Ok(json!({
                    "ok": true,
                    "current": current,
                    "expired": expired,
                    "remainingMs": if current { remaining_ms } else { 0 },
                    "processing": current && processing,
                    "token": number_field(session, "soloTurnToken", 0)
                }))
            }
            "solo_prepare_submission" => {
                let expected_token = number_field(&payload, "token", -1);
                let now = number_field(&payload, "now", 0);
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(json!({
                        "ok": false, "current": false, "expired": false,
                        "remainingMs": 0, "processing": false, "claimed": false,
                        "code": "NO_GAME"
                    }));
                };
                if session.get("status").and_then(Value::as_str) != Some("active")
                    || session.get("mode").and_then(Value::as_str) != Some("solo_bot")
                {
                    return Ok(failure("NOT_SOLO_GAME", Some(&session)));
                }

                let current = number_field(&session, "soloTurnToken", 0) == expected_token
                    && expected_token >= 0;
                if !current {
                    return Ok(json!({
                        "ok": false, "current": false, "expired": false,
                        "remainingMs": 0, "processing": false, "claimed": false,
                        "code": "STALE_TURN"
                    }));
                }

                let already_processing = session.get("processing").and_then(Value::as_bool).unwrap_or(false);
                if already_processing {
                    return Ok(json!({
                        "ok": false, "current": true, "expired": false,
                        "remainingMs": 0, "processing": true, "claimed": false,
                        "code": "PROCESSING"
                    }));
                }

                let deadline = session.get("soloTurnEndsAt").and_then(Value::as_i64)
                    .or_else(|| payload.get("legacyEndsAt").and_then(Value::as_i64));
                let remaining_ms = deadline
                    .map(|deadline| deadline.saturating_sub(now).max(0))
                    .unwrap_or(i64::MAX);
                let expired = deadline.is_some() && remaining_ms == 0;
                if expired {
                    return Ok(json!({
                        "ok": false, "current": true, "expired": true,
                        "remainingMs": 0, "processing": false, "claimed": false,
                        "code": "TURN_EXPIRED"
                    }));
                }

                let uid = text_field(&payload, "uid", "");
                let turn_uid = text_field(&session, "turnUid", "");
                if uid.is_empty() || uid != turn_uid {
                    return Ok(json!({
                        "ok": false, "current": true, "expired": false,
                        "remainingMs": remaining_ms, "processing": false, "claimed": false,
                        "code": "NOT_TURN"
                    }));
                }

                let raw_value = text_field(&payload, "value", "");
                let Some(phrase) = super::parse_phrase_inner(&raw_value) else {
                    return Ok(json!({
                        "ok": false, "current": true, "expired": false,
                        "remainingMs": remaining_ms, "processing": false, "claimed": false,
                        "code": "INVALID_PHRASE"
                    }));
                };
                let expected = session.get("currentPhrase")
                    .and_then(|value| value.get("last"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if phrase.first != expected {
                    return Ok(json!({
                        "ok": false, "current": true, "expired": false,
                        "remainingMs": remaining_ms, "processing": false, "claimed": false,
                        "code": "WRONG_LINK", "expected": expected
                    }));
                }

                let duplicate = session.get("used")
                    .and_then(Value::as_array)
                    .map(|values| values.iter().any(|value| {
                        value.as_str() == Some(phrase.normalized.as_str())
                    }))
                    .unwrap_or(false);
                if duplicate {
                    return Ok(json!({
                        "ok": false, "current": true, "expired": false,
                        "remainingMs": remaining_ms, "processing": false, "claimed": false,
                        "code": "DUPLICATE"
                    }));
                }

                let wrong_attempts = number_field(&session, "soloWrongAttempts", 0)
                    .max(number_field(&payload, "legacyWrongAttempts", 0));
                session["processing"] = json!(true);
                session["soloWrongAttempts"] = json!(wrong_attempts);
                if session.get("soloTurnEndsAt").and_then(Value::as_i64).is_none() {
                    if let Some(deadline) = payload.get("legacyEndsAt").and_then(Value::as_i64) {
                        session["soloTurnEndsAt"] = json!(deadline);
                    }
                }
                self.save(session.clone());
                Ok(json!({
                    "ok": true,
                    "current": true,
                    "expired": false,
                    "remainingMs": remaining_ms,
                    "processing": true,
                    "claimed": true,
                    "token": expected_token,
                    "phrase": {
                        "display": phrase.display,
                        "normalized": phrase.normalized,
                        "first": phrase.first,
                        "last": phrase.last,
                        "syllables": phrase.syllables
                    },
                    "session": session
                }))
            }
            "solo_claim_turn" => {
                let expected_token = number_field(&payload, "token", -1);
                let now = number_field(&payload, "now", 0);
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(json!({
                        "ok": true, "current": false, "expired": false,
                        "remainingMs": 0, "processing": false
                    }));
                };
                let current = session.get("status").and_then(Value::as_str) == Some("active")
                    && session.get("mode").and_then(Value::as_str) == Some("solo_bot")
                    && number_field(&session, "soloTurnToken", 0) == expected_token
                    && expected_token >= 0;
                let deadline = session.get("soloTurnEndsAt").and_then(Value::as_i64)
                    .or_else(|| payload.get("legacyEndsAt").and_then(Value::as_i64));
                let remaining_ms = deadline
                    .map(|deadline| deadline.saturating_sub(now).max(0))
                    .unwrap_or(i64::MAX);
                let expired = current && deadline.is_some() && remaining_ms == 0;
                let already_processing = session.get("processing").and_then(Value::as_bool).unwrap_or(false);
                let claimed = current && !expired && !already_processing;
                if claimed {
                    session["processing"] = json!(true);
                    let wrong_attempts = number_field(&session, "soloWrongAttempts", 0)
                        .max(number_field(&payload, "legacyWrongAttempts", 0));
                    session["soloWrongAttempts"] = json!(wrong_attempts);
                    if session.get("soloTurnEndsAt").and_then(Value::as_i64).is_none() {
                        if let Some(deadline) = payload.get("legacyEndsAt").and_then(Value::as_i64) {
                            session["soloTurnEndsAt"] = json!(deadline);
                        }
                    }
                    self.save(session.clone());
                }
                Ok(json!({
                    "ok": claimed,
                    "current": current,
                    "expired": expired,
                    "remainingMs": if current { remaining_ms } else { 0 },
                    "processing": current && (already_processing || claimed),
                    "claimed": claimed,
                    "token": number_field(&session, "soloTurnToken", 0),
                    "session": if claimed { Some(session) } else { None }
                }))
            }
            "solo_set_processing" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(failure("NO_GAME", None));
                };
                if session.get("status").and_then(Value::as_str) != Some("active")
                    || session.get("mode").and_then(Value::as_str) != Some("solo_bot")
                {
                    return Ok(failure("NOT_SOLO_GAME", Some(&session)));
                }
                let processing = payload.get("processing").and_then(Value::as_bool).unwrap_or(false);
                session["processing"] = json!(processing);
                // Merge legacy fields before applying this Rust state transition.
                // This prevents a compatibility caller's direct session mutation
                // from being discarded by a preceding processing-lock update.
                let wrong_attempts = number_field(&session, "soloWrongAttempts", 0)
                    .max(number_field(&payload, "legacyWrongAttempts", 0));
                session["soloWrongAttempts"] = json!(wrong_attempts);
                if session.get("soloTurnEndsAt").and_then(Value::as_i64).is_none() {
                    if let Some(deadline) = payload.get("legacyEndsAt").and_then(Value::as_i64) {
                        session["soloTurnEndsAt"] = json!(deadline);
                    }
                }
                self.save(session.clone());
                Ok(json!({ "ok": true, "processing": processing, "session": session }))
            }
            "solo_register_mistake" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(failure("NO_GAME", None));
                };
                if session.get("status").and_then(Value::as_str) != Some("active")
                    || session.get("mode").and_then(Value::as_str) != Some("solo_bot")
                {
                    return Ok(failure("NOT_SOLO_GAME", Some(&session)));
                }
                let maximum = number_field(&payload, "maxWrong", 3).max(1);
                // Keep compatibility with callers that still mutate the legacy
                // session object directly; the counter itself is stored in Rust.
                let previous = number_field(&session, "soloWrongAttempts", 0)
                    .max(number_field(&payload, "legacyWrongAttempts", 0));
                let attempts = previous.saturating_add(1);
                session["soloWrongAttempts"] = json!(attempts);
                self.save(session.clone());
                Ok(json!({
                    "ok": true,
                    "wrongAttempts": attempts,
                    "maxWrong": maximum,
                    "remainingAttempts": maximum.saturating_sub(attempts).max(0),
                    "lost": attempts >= maximum,
                    "session": session
                }))
            }
            "solo_finish" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(failure("NO_GAME", None));
                };
                if session.get("status").and_then(Value::as_str) != Some("active")
                    || session.get("mode").and_then(Value::as_str) != Some("solo_bot")
                {
                    return Ok(failure("NOT_SOLO_GAME", Some(&session)));
                }

                let outcome = text_field(&payload, "outcome", "");
                let allowed = ["timeout", "loss", "forfeit", "stop", "ai_win", "ai_error", "aborted"];
                if !allowed.contains(&outcome.as_str()) {
                    return Ok(failure("INVALID_OUTCOME", Some(&session)));
                }

                if let Some(expected_token) = payload.get("token").and_then(Value::as_i64) {
                    let actual_token = number_field(&session, "soloTurnToken", 0);
                    if expected_token != actual_token {
                        return Ok(failure("STALE_TURN", Some(&session)));
                    }
                }

                let now = number_field(&payload, "now", 0);
                match outcome.as_str() {
                    "timeout" => {
                        let Some(ends_at) = session.get("soloTurnEndsAt").and_then(Value::as_i64) else {
                            return Ok(failure("TURN_NOT_STARTED", Some(&session)));
                        };
                        if now < ends_at {
                            return Ok(failure("TURN_NOT_EXPIRED", Some(&session)));
                        }
                        if session.get("processing").and_then(Value::as_bool).unwrap_or(false) {
                            return Ok(failure("PROCESSING", Some(&session)));
                        }
                    }
                    "loss" => {
                        let maximum = number_field(&payload, "maxWrong", 3).max(1);
                        let attempts = number_field(&session, "soloWrongAttempts", 0);
                        if attempts < maximum {
                            return Ok(failure("NOT_LOST", Some(&session)));
                        }
                    }
                    "ai_win" | "ai_error" => {
                        let bot_uid = text_field(&session, "botUid", "");
                        let turn_uid = text_field(&session, "turnUid", "");
                        if bot_uid.is_empty() || turn_uid != bot_uid {
                            return Ok(failure("NOT_AI_TURN", Some(&session)));
                        }
                    }
                    _ => {}
                }

                let human_uid = text_field(&session, "humanUid", "");
                let score = session.get("players")
                    .and_then(Value::as_array)
                    .and_then(|players| players.iter().find(|player| {
                        player.get("uid").and_then(Value::as_str) == Some(human_uid.as_str())
                    }))
                    .map(|player| number_field(player, "points", 0).max(0))
                    .unwrap_or(0);

                session["status"] = json!("stopped");
                session["soloFinished"] = json!(true);
                session["soloOutcome"] = json!(outcome);
                session["soloFinishedAt"] = json!(now);
                session["processing"] = json!(false);
                self.sessions.remove(&thread_id);

                Ok(json!({
                    "ok": true,
                    "outcome": outcome,
                    "score": score,
                    "session": session
                }))
            }
            "stop" => {
                let Some(mut session) = self.sessions.remove(&thread_id) else {
                    return Ok(Value::Null);
                };
                session["status"] = json!("stopped");
                Ok(session)
            }}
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

    fn create_solo(store: &mut NoituServiceStore, thread_id: &str) -> Value {
        execute(store, "solo_create", json!({
            "threadId": thread_id,
            "ownerId": "human",
            "ownerName": "Human",
            "botUid": format!("bot:{thread_id}"),
            "randomValue": 0.0,
            "now": 100
        }))
    }

    #[test]
    fn solo_finish_rejects_premature_loss_and_commits_only_after_three_mistakes() {
        let mut store = NoituServiceStore::default();
        let created = create_solo(&mut store, "solo-finish-loss");
        assert_eq!(created["ok"], true);

        let premature = execute(&mut store, "solo_finish", json!({
            "threadId":"solo-finish-loss",
            "outcome":"loss",
            "maxWrong":3,
            "now":200
        }));
        assert_eq!(premature["ok"], false);
        assert_eq!(premature["code"], "NOT_LOST");

        for _ in 0..3 {
            let mistake = execute(&mut store, "solo_register_mistake", json!({
                "threadId":"solo-finish-loss",
                "maxWrong":3
            }));
            assert_eq!(mistake["ok"], true);
        }

        let finished = execute(&mut store, "solo_finish", json!({
            "threadId":"solo-finish-loss",
            "outcome":"loss",
            "maxWrong":3,
            "now":300
        }));
        assert_eq!(finished["ok"], true);
        assert_eq!(finished["outcome"], "loss");
        assert_eq!(finished["score"], 0);
        assert_eq!(finished["session"]["status"], "stopped");
        assert_eq!(finished["session"]["soloFinished"], true);
        assert_eq!(execute(&mut store, "get", json!({"threadId":"solo-finish-loss"})), Value::Null);
    }

    #[test]
    fn solo_timeout_finish_requires_current_token_expiry_and_no_processing() {
        let mut store = NoituServiceStore::default();
        let created = create_solo(&mut store, "solo-finish-timeout");
        assert_eq!(created["ok"], true);
        let turn = execute(&mut store, "solo_start_turn", json!({
            "threadId":"solo-finish-timeout",
            "now":1000,
            "durationMs":1000
        }));
        let token = turn["token"].as_i64().unwrap();

        let stale = execute(&mut store, "solo_finish", json!({
            "threadId":"solo-finish-timeout",
            "outcome":"timeout",
            "token":token - 1,
            "now":2000
        }));
        assert_eq!(stale["code"], "STALE_TURN");

        let early = execute(&mut store, "solo_finish", json!({
            "threadId":"solo-finish-timeout",
            "outcome":"timeout",
            "token":token,
            "now":1999
        }));
        assert_eq!(early["code"], "TURN_NOT_EXPIRED");

        execute(&mut store, "solo_set_processing", json!({
            "threadId":"solo-finish-timeout",
            "processing":true
        }));
        let processing = execute(&mut store, "solo_finish", json!({
            "threadId":"solo-finish-timeout",
            "outcome":"timeout",
            "token":token,
            "now":2000
        }));
        assert_eq!(processing["code"], "PROCESSING");

        execute(&mut store, "solo_set_processing", json!({
            "threadId":"solo-finish-timeout",
            "processing":false
        }));
        let finished = execute(&mut store, "solo_finish", json!({
            "threadId":"solo-finish-timeout",
            "outcome":"timeout",
            "token":token,
            "now":2000
        }));
        assert_eq!(finished["ok"], true);
        assert_eq!(finished["outcome"], "timeout");
        assert_eq!(finished["session"]["soloOutcome"], "timeout");
        assert_eq!(execute(&mut store, "get", json!({"threadId":"solo-finish-timeout"})), Value::Null);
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
    fn solo_start_turn_returns_token_and_deadlines_in_one_operation() {
        let mut store = NoituServiceStore::default();
        let started = start(&mut store, "solo-combined-start");
        let mut session = started["session"].clone();
        session["mode"] = json!("solo_bot");
        session["soloTurnToken"] = json!(0);
        execute(&mut store, "replace", json!({
            "threadId": "solo-combined-start", "session": session
        }));

        let result = execute(&mut store, "solo_start_turn", json!({
            "threadId": "solo-combined-start", "now": 2_000, "durationMs": 60_000
        }));
        assert_eq!(result["ok"], true);
        assert_eq!(result["token"], 1);
        assert_eq!(result["startedAt"], 2_000);
        assert_eq!(result["endsAt"], 62_000);
        assert_eq!(result["stages"].as_array().unwrap().len(), 3);
        assert_eq!(result["stages"][0]["deadlineAt"], 32_000);
        assert_eq!(result["stages"][1]["deadlineAt"], 52_000);
        assert_eq!(result["stages"][2]["deadlineAt"], 62_000);
        assert_eq!(execute(&mut store, "get", json!({
            "threadId": "solo-combined-start"
        }))["soloTurnToken"], 1);
    }

    #[test]
    fn solo_turn_deadline_generation_rejects_stale_callbacks_and_tracks_processing() {
        let mut store = NoituServiceStore::default();
        let started = start(&mut store, "solo-turn");
        let mut session = started["session"].clone();
        session["mode"] = json!("solo_bot");
        session["soloTurnToken"] = json!(0);
        session["soloWrongAttempts"] = json!(0);
        execute(&mut store, "replace", json!({ "threadId":"solo-turn", "session":session }));

        let first = execute(&mut store, "solo_begin_turn", json!({
            "threadId":"solo-turn","now":1_000,"durationMs":60_000
        }));
        assert_eq!(first["ok"], true);
        assert_eq!(first["token"], 1);
        assert_eq!(first["endsAt"], 61_000);

        let live = execute(&mut store, "solo_check_turn", json!({
            "threadId":"solo-turn","token":1,"now":60_999
        }));
        assert_eq!(live["current"], true);
        assert_eq!(live["expired"], false);
        assert_eq!(live["remainingMs"], 1);

        let processing = execute(&mut store, "solo_set_processing", json!({
            "threadId":"solo-turn","processing":true
        }));
        assert_eq!(processing["ok"], true);
        assert_eq!(execute(&mut store, "solo_check_turn", json!({
            "threadId":"solo-turn","token":1,"now":61_000
        }))["processing"], true);

        let second = execute(&mut store, "solo_begin_turn", json!({
            "threadId":"solo-turn","now":2_000,"durationMs":60_000
        }));
        assert_eq!(second["token"], 2);
        let stale = execute(&mut store, "solo_check_turn", json!({
            "threadId":"solo-turn","token":1,"now":2_001
        }));
        assert_eq!(stale["current"], false);
        assert_eq!(stale["expired"], false);

        let expired = execute(&mut store, "solo_check_turn", json!({
            "threadId":"solo-turn","token":2,"now":62_000
        }));
        assert_eq!(expired["current"], true);
        assert_eq!(expired["expired"], true);
        assert_eq!(expired["remainingMs"], 0);
    }

    #[test]
    fn solo_turn_stage_deadlines_are_rust_owned_and_reject_stale_tokens() {
        let mut store = NoituServiceStore::default();
        let started = start(&mut store, "solo-stage-plan");
        let mut session = started["session"].clone();
        session["mode"] = json!("solo_bot");
        session["soloTurnToken"] = json!(0);
        execute(&mut store, "replace", json!({
            "threadId": "solo-stage-plan", "session": session
        }));

        let before_turn = execute(&mut store, "solo_turn_deadlines", json!({
            "threadId": "solo-stage-plan", "token": 0, "now": 500
        }));
        assert_eq!(before_turn["code"], "TURN_NOT_STARTED");

        let turn = execute(&mut store, "solo_begin_turn", json!({
            "threadId": "solo-stage-plan", "now": 1_000, "durationMs": 60_000
        }));
        assert_eq!(turn["token"], 1);

        let plan = execute(&mut store, "solo_turn_deadlines", json!({
            "threadId": "solo-stage-plan", "token": 1, "now": 1_000
        }));
        assert_eq!(plan["ok"], true);
        assert_eq!(plan["current"], true);
        assert_eq!(plan["stages"].as_array().unwrap().len(), 3);
        assert_eq!(plan["stages"][0]["stage"], "sleepy");
        assert_eq!(plan["stages"][0]["deadlineAt"], 31_000);
        assert_eq!(plan["stages"][1]["stage"], "afraid");
        assert_eq!(plan["stages"][1]["deadlineAt"], 51_000);
        assert_eq!(plan["stages"][2]["stage"], "expiry");
        assert_eq!(plan["stages"][2]["deadlineAt"], 61_000);

        let stale = execute(&mut store, "solo_turn_deadlines", json!({
            "threadId": "solo-stage-plan", "token": 0, "now": 1_000
        }));
        assert_eq!(stale["ok"], false);
        assert_eq!(stale["code"], "STALE_TURN");

        let missing = execute(&mut store, "solo_turn_deadlines", json!({
            "threadId": "missing", "token": 1, "now": 1_000
        }));
        assert_eq!(missing["code"], "NO_GAME");
    }

    #[test]
    fn solo_expiry_decision_keeps_processing_turn_alive_and_rejects_stale_tokens() {
        let mut store = NoituServiceStore::default();
        let started = start(&mut store, "solo-expiry-decision");
        let mut session = started["session"].clone();
        session["mode"] = json!("solo_bot");
        session["soloTurnToken"] = json!(0);
        execute(&mut store, "replace", json!({
            "threadId": "solo-expiry-decision", "session": session
        }));
        execute(&mut store, "solo_begin_turn", json!({
            "threadId": "solo-expiry-decision", "now": 1_000, "durationMs": 60_000
        }));

        let active = execute(&mut store, "solo_expiry_decision", json!({
            "threadId": "solo-expiry-decision", "token": 1, "now": 1_000
        }));
        assert_eq!(active["action"], "retry");
        assert_eq!(active["retryAfterMs"], 60_000);
        assert_eq!(active["remainingMs"], 60_000);

        execute(&mut store, "solo_set_processing", json!({
            "threadId": "solo-expiry-decision", "processing": true
        }));
        let processing = execute(&mut store, "solo_expiry_decision", json!({
            "threadId": "solo-expiry-decision", "token": 1, "now": 61_000
        }));
        assert_eq!(processing["action"], "retry");
        assert_eq!(processing["retryAfterMs"], 250);
        assert_eq!(processing["processing"], true);

        execute(&mut store, "solo_set_processing", json!({
            "threadId": "solo-expiry-decision", "processing": false
        }));
        let expired = execute(&mut store, "solo_expiry_decision", json!({
            "threadId": "solo-expiry-decision", "token": 1, "now": 61_000
        }));
        assert_eq!(expired["action"], "expire");

        let stale = execute(&mut store, "solo_expiry_decision", json!({
            "threadId": "solo-expiry-decision", "token": 0, "now": 61_000
        }));
        assert_eq!(stale["code"], "STALE_TURN");
    }

    #[test]
    fn solo_mistake_counter_is_rust_owned_and_loses_after_three_attempts() {
        let mut store = NoituServiceStore::default();
        let started = start(&mut store, "solo-mistakes");
        let mut session = started["session"].clone();
        session["mode"] = json!("solo_bot");
        execute(&mut store, "replace", json!({ "threadId":"solo-mistakes", "session":session }));

        for expected in 1..=3 {
            let result = execute(&mut store, "solo_register_mistake", json!({
                "threadId":"solo-mistakes","maxWrong":3
            }));
            assert_eq!(result["wrongAttempts"], expected);
            assert_eq!(result["lost"], expected == 3);
            assert_eq!(result["remainingAttempts"], 3 - expected);
        }
        assert_eq!(execute(&mut store, "get", json!({"threadId":"solo-mistakes"}))["soloWrongAttempts"], 3);
    }

    #[test]
    fn solo_operations_reject_non_solo_or_missing_sessions() {
        let mut store = NoituServiceStore::default();
        start(&mut store, "classic-game");
        assert_eq!(execute(&mut store, "solo_begin_turn", json!({
            "threadId":"classic-game","now":100,"durationMs":60_000
        }))["code"], "NOT_SOLO_GAME");
        assert_eq!(execute(&mut store, "solo_set_processing", json!({
            "threadId":"missing","processing":true
        }))["code"], "NO_GAME");
        assert_eq!(execute(&mut store, "solo_check_turn", json!({
            "threadId":"missing","token":1,"now":100
        }))["current"], false);
    }

    #[test]
    fn solo_create_builds_a_complete_two_player_session_and_rejects_duplicates() {
        let mut store = NoituServiceStore::default();
        let created = execute(&mut store, "solo_create", json!({
            "threadId": "solo-create",
            "ownerId": "human-1",
            "ownerName": "Human",
            "botUid": "johntran-ai:solo-create",
            "randomValue": 0.0,
            "now": 500
        }));

        assert_eq!(created["ok"], true);
        let session = created.get("session").expect("Solo create should return a session");
        assert_eq!(session["mode"], "solo_bot");
        assert_eq!(session["humanUid"], "human-1");
        assert_eq!(session["botUid"], "johntran-ai:solo-create");
        assert_eq!(session["turnUid"], "human-1");
        assert_eq!(session["status"], "active");
        assert_eq!(session["soloWrongAttempts"], 0);
        assert_eq!(session["soloTurnToken"], 0);
        assert_eq!(session["processing"], false);
        assert!(session["soloTurnStartedAt"].is_null());
        assert!(session["soloTurnEndsAt"].is_null());

        let players = session["players"].as_array().expect("Solo players should be an array");
        assert_eq!(players.len(), 2);
        assert!(players.iter().any(|player| player["uid"] == "human-1" && player["name"] == "Human"));
        assert!(players.iter().any(|player| player["uid"] == "johntran-ai:solo-create" && player["name"] == "JOHNTRAN AI"));

        let display = session["currentPhrase"]["display"].as_str().unwrap();
        let normalized = session["currentPhrase"]["normalized"].as_str().unwrap();
        assert!(!display.is_empty());
        assert!(!normalized.is_empty());
        assert_eq!(session["history"], json!([display]));
        assert_eq!(session["used"], json!([normalized]));
        let persisted = execute(&mut store, "get", json!({"threadId":"solo-create"}));
        assert_eq!(&persisted, session);

        let duplicate = execute(&mut store, "solo_create", json!({
            "threadId": "solo-create",
            "ownerId": "another-human",
            "ownerName": "Another",
            "botUid": "johntran-ai:solo-create-2",
            "randomValue": 0.5,
            "now": 600
        }));
        assert_eq!(duplicate["ok"], false);
        assert_eq!(duplicate["code"], "RUNNING");
        assert_eq!(duplicate["session"]["humanUid"], "human-1");
    }

    #[test]
    fn solo_claim_turn_is_atomic_for_duplicate_stale_and_expired_callbacks() {
        let mut store = NoituServiceStore::default();
        let created = execute(&mut store, "solo_create", json!({
            "threadId": "solo-claim-atomic",
            "ownerId": "human-1",
            "ownerName": "Human",
            "botUid": "johntran-ai:solo-claim-atomic",
            "randomValue": 0.0,
            "now": 100
        }));
        assert_eq!(created["ok"], true);

        let turn = execute(&mut store, "solo_begin_turn", json!({
            "threadId": "solo-claim-atomic",
            "now": 1_000,
            "durationMs": 60_000
        }));
        assert_eq!(turn["ok"], true);
        assert_eq!(turn["token"], 1);
        assert_eq!(turn["endsAt"], 61_000);

        let first = execute(&mut store, "solo_claim_turn", json!({
            "threadId": "solo-claim-atomic",
            "token": 1,
            "now": 1_001
        }));
        assert_eq!(first["current"], true);
        assert_eq!(first["claimed"], true);
        assert_eq!(first["processing"], true);
        assert_eq!(first["session"]["processing"], true);

        let duplicate = execute(&mut store, "solo_claim_turn", json!({
            "threadId": "solo-claim-atomic",
            "token": 1,
            "now": 1_002
        }));
        assert_eq!(duplicate["current"], true);
        assert_eq!(duplicate["claimed"], false);
        assert_eq!(duplicate["processing"], true);

        let stale = execute(&mut store, "solo_claim_turn", json!({
            "threadId": "solo-claim-atomic",
            "token": 0,
            "now": 1_002
        }));
        assert_eq!(stale["current"], false);
        assert_eq!(stale["claimed"], false);

        execute(&mut store, "solo_set_processing", json!({
            "threadId": "solo-claim-atomic",
            "processing": false
        }));
        let expired = execute(&mut store, "solo_claim_turn", json!({
            "threadId": "solo-claim-atomic",
            "token": 1,
            "now": 61_000
        }));
        assert_eq!(expired["current"], true);
        assert_eq!(expired["expired"], true);
        assert_eq!(expired["remainingMs"], 0);
        assert_eq!(expired["claimed"], false);
        assert_eq!(expired["processing"], false);
    }

    #[test]
    fn solo_prepare_submission_validates_and_claims_under_one_state_transition() {
        let mut store = NoituServiceStore::default();
        let created = execute(&mut store, "solo_create", json!({
            "threadId": "solo-prepare",
            "ownerId": "human-1",
            "ownerName": "Human",
            "botUid": "johntran-ai:solo-prepare",
            "randomValue": 0.0,
            "now": 100
        }));
        assert_eq!(created["ok"], true);

        let turn = execute(&mut store, "solo_begin_turn", json!({
            "threadId": "solo-prepare", "now": 1_000, "durationMs": 60_000
        }));
        assert_eq!(turn["token"], 1);

        let invalid = execute(&mut store, "solo_prepare_submission", json!({
            "threadId": "solo-prepare", "uid": "human-1", "token": 1,
            "value": "sinh", "now": 1_001
        }));
        assert_eq!(invalid["code"], "INVALID_PHRASE");
        assert_eq!(invalid["current"], true);
        assert_eq!(invalid["claimed"], false);

        let wrong_uid = execute(&mut store, "solo_prepare_submission", json!({
            "threadId": "solo-prepare", "uid": "other-user", "token": 1,
            "value": "sinh viên", "now": 1_001
        }));
        assert_eq!(wrong_uid["code"], "NOT_TURN");

        let wrong_link = execute(&mut store, "solo_prepare_submission", json!({
            "threadId": "solo-prepare", "uid": "human-1", "token": 1,
            "value": "hoa hồng", "now": 1_001
        }));
        assert_eq!(wrong_link["code"], "WRONG_LINK");
        assert_eq!(wrong_link["expected"], "sinh");

        let mut session = execute(&mut store, "get", json!({"threadId":"solo-prepare"}));
        session["used"] = json!(["hoc sinh", "sinh vien"]);
        execute(&mut store, "replace", json!({
            "threadId": "solo-prepare", "session": session
        }));
        let duplicate = execute(&mut store, "solo_prepare_submission", json!({
            "threadId": "solo-prepare", "uid": "human-1", "token": 1,
            "value": "sinh viên", "now": 1_001
        }));
        assert_eq!(duplicate["code"], "DUPLICATE");

        let mut session = execute(&mut store, "get", json!({"threadId":"solo-prepare"}));
        session["used"] = json!(["hoc sinh"]);
        execute(&mut store, "replace", json!({
            "threadId": "solo-prepare", "session": session
        }));
        let valid = execute(&mut store, "solo_prepare_submission", json!({
            "threadId": "solo-prepare", "uid": "human-1", "token": 1,
            "value": "sinh viên", "now": 1_001
        }));
        assert_eq!(valid["ok"], true);
        assert_eq!(valid["claimed"], true);
        assert_eq!(valid["processing"], true);
        assert_eq!(valid["phrase"]["display"], "sinh viên");
        assert_eq!(valid["phrase"]["normalized"], "sinh vien");

        let duplicate_claim = execute(&mut store, "solo_prepare_submission", json!({
            "threadId": "solo-prepare", "uid": "human-1", "token": 1,
            "value": "sinh viên", "now": 1_002
        }));
        assert_eq!(duplicate_claim["code"], "PROCESSING");
        assert_eq!(duplicate_claim["claimed"], false);

        let next_turn = execute(&mut store, "solo_begin_turn", json!({
            "threadId": "solo-prepare", "now": 2_000, "durationMs": 10_000
        }));
        assert_eq!(next_turn["token"], 2);
        let stale = execute(&mut store, "solo_prepare_submission", json!({
            "threadId": "solo-prepare", "uid": "human-1", "token": 1,
            "value": "sinh viên", "now": 2_001
        }));
        assert_eq!(stale["code"], "STALE_TURN");
        assert_eq!(stale["current"], false);

        let expired = execute(&mut store, "solo_prepare_submission", json!({
            "threadId": "solo-prepare", "uid": "human-1", "token": 2,
            "value": "sinh viên", "now": 12_000
        }));
        assert_eq!(expired["code"], "TURN_EXPIRED");
        assert_eq!(expired["expired"], true);
        assert_eq!(expired["claimed"], false);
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
