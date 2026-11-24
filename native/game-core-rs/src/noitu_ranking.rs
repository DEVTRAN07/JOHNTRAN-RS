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

#[cfg(test)]
mod tests {
    use super::*;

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
                "points":30,"modes":{"gc":30},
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
