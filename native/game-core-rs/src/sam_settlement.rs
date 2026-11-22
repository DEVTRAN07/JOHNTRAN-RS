use serde_json::{json, Map, Value};
use std::collections::HashMap;

fn string_field(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn numeric_value(value: &Value) -> i64 {
    value.as_i64()
        .or_else(|| value.as_f64().map(|number| number.floor() as i64))
        .unwrap_or(0)
}

fn truthy_field(value: &Value, key: &str) -> bool {
    match value.get(key) {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().unwrap_or(0.0) != 0.0,
        Some(Value::String(text)) => !text.is_empty(),
        Some(_) => true,
    }
}

fn add_transfer(
    transfers: &mut Vec<Value>,
    from: &str,
    to: &str,
    amount: i64,
    reason: &str,
) {
    let value = amount.max(0);
    if !from.is_empty() && !to.is_empty() && from != to && value > 0 {
        transfers.push(json!({
            "from": from,
            "to": to,
            "amount": value,
            "reason": reason
        }));
    }
}

pub fn calculate_settlement(room: &Value, now: i64) -> Value {
    let players = room.get("players").and_then(Value::as_array).cloned().unwrap_or_default();
    let hands = room.get("hands").filter(|value| value.is_object());
    if players.is_empty() || hands.is_none() || hands.is_some_and(Value::is_null) {
        return Value::Null;
    }

    let raw_stake = numeric_value(room.get("stake").unwrap_or(&Value::Null));
    let stake = if raw_stake == 0 { 5_000 } else { raw_stake }.max(1);
    let winner_uid = string_field(room, "winnerUid");
    let mut transfers = Vec::new();

    if let Some(chops) = room.get("chopEvents").and_then(Value::as_array) {
        for chop in chops {
            let from = string_field(chop, "from");
            let to = string_field(chop, "to");
            let amount = numeric_value(chop.get("amount").unwrap_or(&Value::Null));
            let reason = {
                let reason = string_field(chop, "reason");
                if reason.is_empty() { "chop".to_string() } else { reason }
            };
            add_transfer(&mut transfers, &from, &to, amount, &reason);
        }
    }

    if let Some(violations) = room.get("baoOneViolations").and_then(Value::as_array) {
        for violation in violations {
            let from = string_field(violation, "from");
            let to = string_field(violation, "to");
            if to == winner_uid {
                let amount = numeric_value(violation.get("amount").unwrap_or(&Value::Null));
                add_transfer(&mut transfers, &from, &to, amount, "bao-one-penalty");
            }
        }
    }

    let white_hand = truthy_field(room, "whiteHand");
    let sam_success = string_field(room, "samStatus") == "success";
    if white_hand || sam_success {
        for player in &players {
            let uid = string_field(player, "uid");
            if uid != winner_uid {
                add_transfer(
                    &mut transfers,
                    &uid,
                    &winner_uid,
                    20_i64.saturating_mul(stake),
                    if white_hand { "white-hand-20x" } else { "bao-sam-success-20x" },
                );
            }
        }
    } else {
        for player in &players {
            let uid = string_field(player, "uid");
            if uid == winner_uid { continue; }
            let hand = hands.and_then(|all| all.get(&uid)).and_then(Value::as_array);
            let mut counts: HashMap<i64, i64> = HashMap::new();
            if let Some(cards) = hand {
                for card in cards {
                    let rank = numeric_value(card.get("rank").unwrap_or(&Value::Null));
                    *counts.entry(rank).or_insert(0) += 1;
                }
            }
            let played_count = room.get("playedByUid")
                .and_then(|map| map.get(&uid))
                .map(numeric_value)
                .unwrap_or(0);
            let cong = played_count <= 0;
            let mut amount = if cong { 15_i64.saturating_mul(stake) } else { 0 };
            for (rank, count) in counts {
                if rank == 15 {
                    amount = amount.saturating_add(count.saturating_mul(15).saturating_mul(stake));
                    if count == 4 { amount = amount.saturating_add(15_i64.saturating_mul(stake)); }
                } else if count == 4 {
                    amount = amount.saturating_add(15_i64.saturating_mul(stake));
                } else if !cong {
                    amount = amount.saturating_add(count.saturating_mul(stake));
                }
            }
            add_transfer(&mut transfers, &uid, &winner_uid, amount, "leftover-heo-quad-cong");
        }

        let caller_uid = string_field(room, "samCallerUid");
        let blocked_by_uid = string_field(room, "samBlockedByUid");
        if string_field(room, "samStatus") == "failed"
            && !caller_uid.is_empty()
            && !blocked_by_uid.is_empty()
        {
            let opponents = (players.len() as i64 - 1).max(1);
            let amount = 20_i64.saturating_mul(stake).saturating_mul(opponents);
            add_transfer(
                &mut transfers,
                &caller_uid,
                &blocked_by_uid,
                amount,
                "den-sam-20x-per-opponent",
            );
        }
    }

    let mut net = Map::new();
    for player in &players {
        let uid = string_field(player, "uid");
        net.insert(uid, json!(0));
    }
    for transfer in &transfers {
        let from = string_field(transfer, "from");
        let to = string_field(transfer, "to");
        let amount = numeric_value(transfer.get("amount").unwrap_or(&Value::Null));
        let from_total = net.get(&from).map(numeric_value).unwrap_or(0);
        let to_total = net.get(&to).map(numeric_value).unwrap_or(0);
        net.insert(from, json!(from_total.saturating_sub(amount)));
        net.insert(to, json!(to_total.saturating_add(amount)));
    }

    json!({
        "stake": stake,
        "winnerUid": winner_uid,
        "transfers": transfers,
        "net": Value::Object(net),
        "calculatedAt": now
    })
}

pub fn finish_room(room: &Value, winner_uid: &str, reason: &str, now: i64) -> Value {
    let mut finished = room.clone();
    if string_field(&finished, "status") == "finished" {
        return json!({
            "room": finished,
            "results": finished.get("results").cloned().unwrap_or_else(|| json!([]))
        });
    }

    finished["winnerUid"] = json!(winner_uid);
    finished["status"] = json!("finished");
    finished["finishedAt"] = json!(now);
    finished["turnUid"] = Value::Null;

    let players = finished.get("players").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut finish_order = vec![winner_uid.to_string()];
    finish_order.extend(players.iter()
        .map(|player| string_field(player, "uid"))
        .filter(|uid| uid != winner_uid));
    finished["finishOrder"] = json!(finish_order);

    let hands = finished.get("hands").filter(|value| value.is_object());
    let mut results = Vec::with_capacity(finish_order.len());
    for (index, uid) in finish_order.iter().enumerate() {
        let name = players.iter()
            .find(|player| string_field(player, "uid") == *uid)
            .map(|player| {
                let name = string_field(player, "name");
                if name.is_empty() { uid.clone() } else { name }
            })
            .unwrap_or_else(|| uid.clone());
        let cards_left = hands.and_then(|all| all.get(uid))
            .and_then(Value::as_array).map(|cards| cards.len()).unwrap_or(0);
        results.push(json!({
            "uid": uid,
            "name": name,
            "place": index + 1,
            "cardsLeft": cards_left
        }));
    }
    finished["results"] = json!(results);
    finished["finishReason"] = json!(reason);

    let caller_uid = string_field(&finished, "samCallerUid");
    if !caller_uid.is_empty() {
        let old_status = string_field(&finished, "samStatus");
        let caller_played = truthy_field(&finished, "samCallerHasPlayed");
        let sam_status = if old_status == "failed" {
            "failed"
        } else if winner_uid == caller_uid && caller_played {
            "success"
        } else {
            "failed"
        };
        finished["samStatus"] = json!(sam_status);
        if sam_status == "failed"
            && winner_uid != caller_uid
            && !truthy_field(&finished, "samBlockedByUid")
        {
            finished["samBlockedByUid"] = json!(winner_uid);
        }
    }

    let settlement = calculate_settlement(&finished, now);
    finished["settlement"] = settlement;
    json!({
        "room": finished,
        "results": finished.get("results").cloned().unwrap_or_else(|| json!([]))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room() -> Value {
        json!({
            "threadId": "sam-test",
            "id": "12345",
            "status": "playing",
            "players": [
                {"uid":"p1","name":"One"},
                {"uid":"p2","name":"Two"},
                {"uid":"p3","name":"Three"}
            ],
            "hands": {
                "p1": [],
                "p2": [{"rank":15},{"rank":3}],
                "p3": [{"rank":4}]
            },
            "stake": 10,
            "winnerUid": "p1",
            "finishOrder": [],
            "playedByUid": {"p2":1,"p3":0},
            "chopEvents": [],
            "baoOneViolations": [],
            "samStatus": null,
            "samCallerUid": null,
            "samBlockedByUid": null,
            "whiteHand": null
        })
    }

    #[test]
    fn charges_leftover_cards_and_cong_by_the_shared_stake_unit() {
        let settlement = calculate_settlement(&room(), 123);
        let transfers = settlement["transfers"].as_array().unwrap();
        let p2 = transfers.iter().find(|item| item["from"] == "p2").unwrap();
        assert_eq!(p2["amount"], 160);
        let p3 = transfers.iter().find(|item| item["from"] == "p3").unwrap();
        assert_eq!(p3["amount"], 150);
        assert_eq!(settlement["net"]["p1"], 310);
        assert_eq!(settlement["net"]["p2"], -160);
        assert_eq!(settlement["calculatedAt"], 123);
    }

    #[test]
    fn settles_chops_and_only_awards_bao_one_to_the_winner() {
        let mut value = room();
        value["chopEvents"] = json!([
            {"from":"p2","to":"p3","amount":150,"reason":"chop-four-kind"}
        ]);
        value["baoOneViolations"] = json!([
            {"from":"p2","to":"p1","amount":60},
            {"from":"p3","to":"p2","amount":70}
        ]);
        let settlement = calculate_settlement(&value, 123);
        let transfers = settlement["transfers"].as_array().unwrap();
        assert!(transfers.iter().any(|item| item["reason"] == "chop-four-kind" && item["amount"] == 150));
        assert!(transfers.iter().any(|item| item["reason"] == "bao-one-penalty" && item["to"] == "p1" && item["amount"] == 60));
        assert!(!transfers.iter().any(|item| item["reason"] == "bao-one-penalty" && item["to"] == "p2"));
    }

    #[test]
    fn handles_white_hand_and_successful_bao_sam_at_twenty_times_stake() {
        let mut value = room();
        value["whiteHand"] = json!({"uid":"p1","type":"fivePairs"});
        let white = calculate_settlement(&value, 1);
        assert_eq!(white["transfers"].as_array().unwrap().len(), 2);
        assert_eq!(white["transfers"][0]["amount"], 200);
        assert_eq!(white["transfers"][1]["amount"], 200);
        value["whiteHand"] = Value::Null;
        value["samStatus"] = json!("success");
        let sam = calculate_settlement(&value, 2);
        assert_eq!(sam["transfers"].as_array().unwrap()[0]["reason"], "bao-sam-success-20x");
        assert_eq!(sam["transfers"].as_array().unwrap()[0]["amount"], 200);
    }

    #[test]
    fn failed_bao_sam_scales_by_opponents_and_pays_the_blocker() {
        let mut value = room();
        value["samStatus"] = json!("failed");
        value["samCallerUid"] = json!("p2");
        value["samBlockedByUid"] = json!("p3");
        let settlement = calculate_settlement(&value, 3);
        assert!(settlement["transfers"].as_array().unwrap().iter().any(|item|
            item["from"] == "p2" && item["to"] == "p3" &&
            item["amount"] == 400 && item["reason"] == "den-sam-20x-per-opponent"
        ));
    }

    #[test]
    fn finish_sets_results_and_finalizes_bao_sam_once() {
        let mut value = room();
        value["samCallerUid"] = json!("p2");
        value["samCallerHasPlayed"] = json!(true);
        let output = finish_room(&value, "p2", "normal", 987);
        let finished = &output["room"];
        assert_eq!(finished["status"], "finished");
        assert_eq!(finished["finishedAt"], 987);
        assert_eq!(finished["turnUid"], Value::Null);
        assert_eq!(finished["samStatus"], "success");
        assert_eq!(finished["finishOrder"][0], "p2");
        assert_eq!(finished["results"][0]["place"], 1);
        assert_eq!(finished["settlement"]["transfers"][0]["reason"], "bao-sam-success-20x");
    }
}
