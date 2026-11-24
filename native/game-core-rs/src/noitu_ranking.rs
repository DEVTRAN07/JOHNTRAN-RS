use serde_json::{json, Value};
use std::cmp::Ordering;

fn number_or_zero(value: Option<&Value>) -> f64 {
    let number = match value {
        Some(Value::Number(number)) => number.as_f64().unwrap_or(0.0),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() { 0.0 } else { trimmed.parse::<f64>().unwrap_or(0.0) }
        }
        Some(Value::Bool(value)) => if *value { 1.0 } else { 0.0 },
        Some(Value::Null) | None => 0.0,
        Some(Value::Array(_)) | Some(Value::Object(_)) => 0.0,
    };
    if number.is_finite() { number } else { 0.0 }
}

fn js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(value)) => value.as_f64().unwrap_or(0.0) != 0.0,
        Some(Value::String(value)) => !value.is_empty(),
        Some(Value::Array(_)) | Some(Value::Object(_)) => true,
    }
}

fn js_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => value.clone(),
        Value::Array(values) => values.iter().map(|value| {
            if value.is_null() { String::new() } else { js_string(value) }
        }).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

fn first_truthy_string(values: &[Option<&Value>], fallback: &str) -> String {
    values.iter()
        .find(|value| js_truthy(**value))
        .map(|value| js_string(value.unwrap()))
        .unwrap_or_else(|| fallback.to_string())
}

fn selected_points(profile: &Value, mode: &str, month: Option<&str>) -> f64 {
    let selected = if let Some(month_key) = month {
        let month_row = profile.get("months").and_then(|months| months.get(month_key));
        month_row.and_then(|row| row.get(mode))
            .or_else(|| if mode == "all" { month_row.and_then(|row| row.get("all")) } else { None })
    } else if mode == "all" {
        profile.get("points")
    } else {
        profile.get("modes").and_then(|modes| modes.get(mode))
    };
    number_or_zero(selected).max(0.0)
}

pub(crate) fn leaderboard(rows: &Value, mode: &str, month: Option<&str>) -> Value {
    let Some(rows) = rows.as_array() else {
        return Value::Array(Vec::new());
    };

    let mut ranked: Vec<(Value, f64, f64, usize)> = rows.iter().enumerate()
        .filter_map(|(index, row)| {
            let uid_value = row.get("userId");
            if !js_truthy(uid_value) { return None; }
            let uid = js_string(uid_value.unwrap());
            if uid.is_empty() { return None; }

            let data = row.get("data").unwrap_or(&Value::Null);
            let profile = data.get("noitu").unwrap_or(&Value::Null);
            let points = selected_points(profile, mode, month);
            if points <= 0.0 { return None; }

            let name = first_truthy_string(&[
                profile.get("name"),
                data.get("name"),
                uid_value
            ], "Người chơi");
            let moves = number_or_zero(profile.get("moves")).max(0.0);
            let bot_wins = number_or_zero(profile.get("botWins")).max(0.0);
            Some((json!({
                "uid": uid,
                "name": name,
                "points": points,
                "moves": moves,
                "botWins": bot_wins
            }), points, moves, index))
        })
        .collect();

    // Rust's stable sort preserves the database order when both points and
    // move-count tie, matching JavaScript's stable Array.sort behavior.
    ranked.sort_by(|left, right| {
        right.1.partial_cmp(&left.1).unwrap_or(Ordering::Equal)
            .then_with(|| right.2.partial_cmp(&left.2).unwrap_or(Ordering::Equal))
    });

    Value::Array(ranked.into_iter().take(10).map(|row| row.0).collect())
}



pub(crate) fn add_score(
    data: &Value,
    points: &Value,
    mode: &str,
    month_key: &str,
    add_move: bool,
    add_bot_win: bool,
) -> Value {
    let mut updated_data = data.as_object().cloned().unwrap_or_default();
    let mut profile = updated_data.get("noitu")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let delta = number_or_zero(Some(points)).max(0.0);
    let total = number_or_zero(profile.get("points")).max(0.0);
    profile.insert("points".to_string(), json!(total + delta));

    if add_move {
        let moves = number_or_zero(profile.get("moves")).max(0.0);
        profile.insert("moves".to_string(), json!(moves + 1.0));
    }
    if add_bot_win {
        let wins = number_or_zero(profile.get("botWins")).max(0.0);
        profile.insert("botWins".to_string(), json!(wins + 1.0));
    }

    if !mode.is_empty() && mode != "all" {
        let mut modes = profile.get("modes")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mode_total = number_or_zero(modes.get(mode)).max(0.0);
        modes.insert(mode.to_string(), json!(mode_total + delta));
        profile.insert("modes".to_string(), Value::Object(modes));

        let mut months = profile.get("months")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut month_row = months.get(month_key)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let month_mode_total = number_or_zero(month_row.get(mode)).max(0.0);
        let month_total = number_or_zero(month_row.get("all")).max(0.0);
        month_row.insert(mode.to_string(), json!(month_mode_total + delta));
        month_row.insert("all".to_string(), json!(month_total + delta));
        months.insert(month_key.to_string(), Value::Object(month_row));
        profile.insert("months".to_string(), Value::Object(months));
    }

    let profile_value = Value::Object(profile);
    updated_data.insert("noitu".to_string(), profile_value.clone());
    json!({
        "changed": true,
        "data": Value::Object(updated_data),
        "profile": profile_value
    })
}

pub(crate) fn reset_profile(data: &Value, mode: &str) -> Value {
    let Some(data_object) = data.as_object() else {
        return json!({ "changed": false, "data": data });
    };
    let Some(profile_object) = data_object.get("noitu").and_then(Value::as_object) else {
        return json!({ "changed": false, "data": data });
    };

    let mut updated_data = data_object.clone();
    if mode == "all" {
        updated_data.remove("noitu");
        return json!({
            "changed": true,
            "data": Value::Object(updated_data)
        });
    }

    let mut profile = profile_object.clone();
    let mut modes = profile.get("modes")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let removed = number_or_zero(modes.get(mode)).max(0.0);
    modes.insert(mode.to_string(), json!(0));
    let points = number_or_zero(profile.get("points"));
    profile.insert("points".to_string(), json!((points - removed).max(0.0)));
    profile.insert("modes".to_string(), Value::Object(modes));

    let mut months = profile.get("months")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for row_value in months.values_mut() {
        let Some(row_source) = row_value.as_object() else {
            *row_value = json!({ mode: 0 });
            continue;
        };
        let mut row = row_source.clone();
        let month_removed = number_or_zero(row.get(mode)).max(0.0);
        let month_total = number_or_zero(row.get("all"));
        row.insert(mode.to_string(), json!(0));
        row.insert("all".to_string(), json!((month_total - month_removed).max(0.0)));
        *row_value = Value::Object(row);
    }
    profile.insert("months".to_string(), Value::Object(months));

    if mode == "solo" {
        profile.insert("botWins".to_string(), json!(0));
    }

    updated_data.insert("noitu".to_string(), Value::Object(profile));
    json!({
        "changed": true,
        "data": Value::Object(updated_data)
    })
}

#[cfg(test)]
mod tests {
    use super::*;



    #[test]
    fn add_score_updates_total_mode_month_moves_and_bot_wins_without_mutating_input() {
        let data = json!({
            "name":"Player",
            "otherSetting":true,
            "noitu":{
                "points":11,
                "moves":-2,
                "botWins":"2",
                "modes":{"gc":7},
                "months":{"2026-11":{"gc":7,"all":11}}
            }
        });

        let result = add_score(&data, &json!(4), "solo", "2026-11", true, true);
        assert_eq!(result["changed"], true);
        assert_eq!(result["profile"]["points"], 15.0);
        assert_eq!(result["profile"]["moves"], 1.0);
        assert_eq!(result["profile"]["botWins"], 3.0);
        assert_eq!(result["profile"]["modes"]["gc"], 7);
        assert_eq!(result["profile"]["modes"]["solo"], 4.0);
        assert_eq!(result["profile"]["months"]["2026-11"]["gc"], 7);
        assert_eq!(result["profile"]["months"]["2026-11"]["solo"], 4.0);
        assert_eq!(result["profile"]["months"]["2026-11"]["all"], 15.0);
        assert_eq!(result["data"]["otherSetting"], true);
        assert_eq!(data["noitu"]["points"], 11, "input object must not be mutated");
    }

    #[test]
    fn add_score_without_a_mode_only_updates_aggregate_fields() {
        let data = json!({
            "noitu":{
                "points":5,
                "moves":2,
                "modes":{"gc":5},
                "months":{"2026-11":{"gc":5,"all":5}}
            }
        });
        let result = add_score(&data, &json!(3), "all", "2026-11", false, false);
        assert_eq!(result["profile"]["points"], 8.0);
        assert_eq!(result["profile"]["moves"], 2);
        assert_eq!(result["profile"]["modes"]["gc"], 5);
        assert_eq!(result["profile"]["months"]["2026-11"]["all"], 5);
    }

    #[test]
    fn reset_profile_mode_removes_only_selected_points_from_totals_and_months() {
        let data = json!({
            "name":"Player",
            "noitu":{
                "points":16,
                "moves":3,
                "botWins":2,
                "modes":{"gc":10,"q":2,"room":4},
                "months":{
                    "2026-11":{"gc":10,"q":2,"room":4,"all":16},
                    "2026-10":{"gc":3,"q":1,"all":4}
                }
            }
        });

        let result = reset_profile(&data, "gc");
        assert_eq!(result["changed"], true);
        assert_eq!(result["data"]["name"], "Player");
        assert_eq!(result["data"]["noitu"]["points"], 6.0);
        assert_eq!(result["data"]["noitu"]["modes"]["gc"], 0);
        assert_eq!(result["data"]["noitu"]["modes"]["q"], 2);
        assert_eq!(result["data"]["noitu"]["modes"]["room"], 4);
        assert_eq!(result["data"]["noitu"]["months"]["2026-11"]["all"], 6.0);
        assert_eq!(result["data"]["noitu"]["months"]["2026-11"]["gc"], 0);
        assert_eq!(result["data"]["noitu"]["months"]["2026-10"]["all"], 1.0);
        assert_eq!(result["data"]["noitu"]["botWins"], 2);
    }

    #[test]
    fn reset_profile_solo_also_resets_bot_wins_and_all_removes_only_noitu() {
        let data = json!({
            "name":"Player",
            "otherSetting":true,
            "noitu":{
                "points":8,
                "botWins":3,
                "modes":{"solo":8,"gc":4},
                "months":{"2026-11":{"solo":8,"gc":4,"all":12}}
            }
        });

        let solo = reset_profile(&data, "solo");
        assert_eq!(solo["data"]["noitu"]["points"], 0.0);
        assert_eq!(solo["data"]["noitu"]["botWins"], 0);
        assert_eq!(solo["data"]["noitu"]["modes"]["gc"], 4);
        assert_eq!(solo["data"]["noitu"]["months"]["2026-11"]["all"], 4.0);

        let all = reset_profile(&data, "all");
        assert_eq!(all["changed"], true);
        assert_eq!(all["data"]["name"], "Player");
        assert_eq!(all["data"]["otherSetting"], true);
        assert!(all["data"].get("noitu").is_none());
    }

    #[test]
    fn reset_profile_ignores_missing_or_non_object_noitu_profiles() {
        assert_eq!(reset_profile(&json!({"name":"No score"}), "gc")["changed"], false);
        assert_eq!(reset_profile(&json!({"noitu":"legacy-invalid"}), "all")["changed"], false);
    }

    #[test]
    fn leaderboard_sorts_points_then_moves_and_keeps_stable_ties() {
        let rows = json!([
            {"userId":"a","data":{"name":"A","noitu":{"points":20,"moves":1,"botWins":1}}},
            {"userId":"b","data":{"name":"B","noitu":{"points":"20","moves":"4","botWins":"3"}}},
            {"userId":"c","data":{"noitu":{"points":3,"moves":50}}},
            {"userId":"d","data":{"noitu":{"points":0}}},
            {"userId":"e","data":{"noitu":{"points":-4,"moves":999}}},
            {"userId":"f","data":{"noitu":{"points":"NaN"}}},
            {"data":{"noitu":{"points":100}}}
        ]);

        let result = leaderboard(&rows, "all", None);
        let result = result.as_array().unwrap();
        assert_eq!(result.len(), 3);
        assert_eq!(result[0]["uid"], "b");
        assert_eq!(result[0]["name"], "B");
        assert_eq!(result[0]["points"], 20.0);
        assert_eq!(result[0]["moves"], 4.0);
        assert_eq!(result[0]["botWins"], 3.0);
        assert_eq!(result[1]["uid"], "a");
        assert_eq!(result[2]["uid"], "c");
        assert_eq!(result[2]["name"], "c");
    }

    #[test]
    fn leaderboard_selects_mode_and_month_columns_without_changing_other_scores() {
        let rows = json!([
            {"userId":"a","data":{"name":"A","noitu":{
                "points":20,"modes":{"gc":10,"q":2},
                "months":{"2026-11":{"gc":7,"all":12}}
            }}},
            {"userId":"b","data":{"noitu":{
                "points":21,"modes":{"gc":11},
                "months":{"2026-11":{"gc":11,"all":20}}
            }}},
            {"userId":"c","data":{"noitu":{
                "points":30,"modes":{"q":30},
                "months":{"2026-10":{"gc":30,"all":30}}
            }}}
        ]);

        let by_mode = leaderboard(&rows, "gc", None);
        assert_eq!(by_mode[0]["uid"], "b");
        assert_eq!(by_mode[0]["points"], 11.0);
        assert_eq!(by_mode[1]["uid"], "a");
        assert_eq!(by_mode[1]["points"], 10.0);

        let by_month = leaderboard(&rows, "all", Some("2026-11"));
        assert_eq!(by_month.as_array().unwrap().len(), 2);
        assert_eq!(by_month[0]["uid"], "b");
        assert_eq!(by_month[0]["points"], 20.0);
        assert_eq!(by_month[1]["uid"], "a");
        assert_eq!(by_month[1]["points"], 12.0);
    }

    #[test]
    fn leaderboard_caps_output_at_ten_and_normalizes_legacy_names() {
        let rows = Value::Array((0..15).map(|index| json!({
            "userId": format!("u{index:02}"),
            "data": {
                "name": if index == 0 { "Legacy name" } else { "" },
                "noitu": {"points": (15 - index) as i64}
            }
        })).collect());

        let result = leaderboard(&rows, "all", None);
        assert_eq!(result.as_array().unwrap().len(), 10);
        assert_eq!(result[0]["uid"], "u00");
        assert_eq!(result[0]["name"], "Legacy name");
        assert_eq!(result[9]["points"], 6.0);
    }
}
