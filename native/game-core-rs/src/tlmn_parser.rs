use serde_json::{json, Value};
use std::collections::HashSet;

use super::{
    is_js_whitespace, tlmn_normalize_text_inner, tlmn_parse_card_code_inner,
    tlmn_parse_rank_inner, tlmn_parse_rank_sequence_inner, tlmn_sort_hand_inner,
    SamCard,
};

fn error(code: &str) -> Value {
    json!({ "ok": false, "code": code })
}

fn success(cards: Vec<SamCard>) -> Value {
    let values: Vec<Value> = cards.into_iter().map(|card| json!({
        "rank": card.rank,
        "suit": card.suit,
        "id": card.id
    })).collect();
    json!({ "ok": true, "cards": values })
}

fn valid_rank_token(value: &str) -> Option<u32> {
    let token = value.trim_matches(is_js_whitespace);
    let valid = token == "10" || (token.len() == 1 && matches!(
        token.as_bytes()[0],
        b'3'..=b'9' | b'j' | b'q' | b'k' | b'a' | b'2'
    ));
    if valid { tlmn_parse_rank_inner(token) } else { None }
}

fn rank_after_prefix(source: &str, prefixes: &[&str]) -> Option<u32> {
    for prefix in prefixes {
        if let Some(rest) = source.strip_prefix(prefix) {
            if let Some(rank) = valid_rank_token(rest) {
                return Some(rank);
            }
        }
    }
    None
}

fn select_by_rank(hand: &[SamCard], rank: u32, count: usize) -> Vec<SamCard> {
    let mut selected: Vec<SamCard> = hand.iter()
        .filter(|card| card.rank == rank as f64)
        .cloned()
        .collect();
    selected = tlmn_sort_hand_inner(selected);
    if selected.len() > count {
        selected.drain(0..selected.len() - count);
    }
    selected
}

fn starts_with_command<'a>(source: &'a str, prefix: &str) -> Option<&'a str> {
    let rest = source.strip_prefix(prefix)?;
    let first = rest.chars().next()?;
    if !is_js_whitespace(first) { return None; }
    Some(rest.trim_start_matches(is_js_whitespace))
}

fn selection_argument(source: &str) -> Option<&str> {
    for prefix in ["chon", "select", "vitri"] {
        if let Some(rest) = starts_with_command(source, prefix) {
            return Some(rest);
        }
    }
    if let Some(rest) = source.strip_prefix("vi") {
        let rest = rest.trim_start_matches(is_js_whitespace);
        if let Some(after_tri) = rest.strip_prefix("tri") {
            let first = after_tri.chars().next()?;
            if is_js_whitespace(first) {
                return Some(after_tri.trim_start_matches(is_js_whitespace));
            }
        }
    }
    None
}

fn parse_selection(hand: &[SamCard], argument: &str) -> Value {
    let tokens: Vec<&str> = argument.split(|character| {
        is_js_whitespace(character) || matches!(character, ',' | ';')
    }).filter(|token| !token.is_empty()).collect();
    if tokens.is_empty() {
        return error("INVALID_SELECTION");
    }
    let mut indexes = Vec::with_capacity(tokens.len());
    let mut unique = HashSet::new();
    for token in tokens {
        let Ok(number) = token.parse::<f64>() else {
            return error("INVALID_SELECTION");
        };
        if !number.is_finite() || number.fract() != 0.0 || number < 1.0 || number > hand.len() as f64 {
            return error("INVALID_SELECTION");
        }
        let index = number as usize;
        if !unique.insert(index) {
            return error("INVALID_SELECTION");
        }
        indexes.push(index);
    }
    let selected = indexes.into_iter().map(|index| hand[index - 1].clone()).collect();
    success(tlmn_sort_hand_inner(selected))
}

fn consecutive_ranks(ranks: &[u32], minimum: usize, maximum: usize) -> bool {
    ranks.len() >= minimum && ranks.len() <= maximum &&
        ranks.iter().enumerate().all(|(index, rank)| {
            *rank != 15 && (index == 0 || *rank == ranks[index - 1] + 1)
        })
}

fn pair_run_from_hand(hand: &[SamCard], pair_count: usize) -> Value {
    let mut ranks: Vec<u32> = hand.iter()
        .filter_map(|card| {
            let rank = card.rank as u32;
            if rank == 15 { None } else { Some(rank) }
        })
        .collect();
    ranks.sort_unstable();
    ranks.dedup();
    ranks.retain(|rank| select_by_rank(hand, *rank, 2).len() == 2);

    let mut best: Option<Vec<u32>> = None;
    if ranks.len() >= pair_count {
        for index in 0..=ranks.len() - pair_count {
            let candidate = ranks[index..index + pair_count].to_vec();
            if consecutive_ranks(&candidate, pair_count, pair_count) &&
                best.as_ref().is_none_or(|current| candidate[candidate.len() - 1] > current[current.len() - 1]) {
                best = Some(candidate);
            }
        }
    }
    let Some(best) = best else { return error("NOT_ENOUGH_CARDS"); };
    let selected = best.into_iter()
        .flat_map(|rank| select_by_rank(hand, rank, 2))
        .collect();
    success(selected)
}

fn pair_run_argument(source: &str) -> Option<&str> {
    if let Some(rest) = starts_with_command(source, "doithong") {
        return Some(rest);
    }
    if let Some(rest) = starts_with_command(source, "doi") {
        if let Some(after_thong) = starts_with_command(rest, "thong") {
            return Some(after_thong);
        }
    }
    None
}

fn straight_argument(source: &str) -> Option<&str> {
    starts_with_command(source, "sanh")
        .or_else(|| starts_with_command(source, "straight"))
}

fn explicit_single_argument(source: &str) -> Option<&str> {
    for prefix in ["le", "single"] {
        if let Some(rest) = source.strip_prefix(prefix) {
            return Some(rest.trim_matches(is_js_whitespace));
        }
    }
    None
}

fn parse_plain_cards(hand: &[SamCard], source: &str) -> Value {
    let bytes = source.as_bytes();
    let mut index = 0usize;
    let mut selected = Vec::new();

    while index < bytes.len() {
        let rest = &source[index..];
        let character = rest.chars().next().unwrap_or('\0');
        if is_js_whitespace(character) || matches!(character, ',' | ';' | '.' | '+' | '/' | '|') {
            index += character.len_utf8();
            continue;
        }

        let rank_start = index;
        let rank_length = if rest.starts_with("10") {
            2
        } else if matches!(bytes[index], b'3'..=b'9' | b'j' | b'q' | b'k' | b'a' | b'2') {
            1
        } else {
            return error("UNRECOGNIZED_PLAY");
        };
        index += rank_length;
        let after_rank = &source[index..];
        let suit_length = if after_rank.starts_with("ch") || after_rank.starts_with("dt") {
            2
        } else if after_rank.as_bytes().first().is_some_and(|byte| matches!(byte, b'b' | b'r' | b'c' | b't')) {
            1
        } else {
            return error("UNRECOGNIZED_PLAY");
        };
        index += suit_length;
        let code = &source[rank_start..index];
        let Some(card) = tlmn_parse_card_code_inner(code) else {
            return error("INVALID_CARD");
        };
        selected.push(card);
    }

    if selected.is_empty() {
        return error("UNRECOGNIZED_PLAY");
    }
    let mut unique = HashSet::new();
    if selected.iter().any(|card| !unique.insert(card.id.clone())) {
        return error("DUPLICATE_CARD");
    }
    if selected.iter().any(|selected_card| !hand.iter().any(|card| card.id == selected_card.id)) {
        return error("CARD_NOT_IN_HAND");
    }
    success(tlmn_sort_hand_inner(selected))
}

pub(crate) fn parse_play_text(hand: &[SamCard], input: &str) -> Value {
    let mut source = tlmn_normalize_text_inner(input);
    for prefix in ["danh", "play"] {
        if let Some(rest) = source.strip_prefix(prefix) {
            if rest.chars().next().is_some_and(is_js_whitespace) {
                source = rest.trim_start_matches(is_js_whitespace).to_string();
                break;
            }
        }
    }
    source = source.trim_matches(is_js_whitespace).to_string();
    if source.is_empty() {
        return error("EMPTY_PLAY");
    }

    if let Some(argument) = selection_argument(&source) {
        return parse_selection(hand, argument);
    }

    if let Some(rank) = rank_after_prefix(&source, &["doi", "pair", "double"]) {
        let selected = select_by_rank(hand, rank, 2);
        return if selected.len() == 2 { success(selected) } else { error("NOT_ENOUGH_CARDS") };
    }

    if let Some(rank) = rank_after_prefix(&source, &["sam co", "samco", "sam", "triple"]) {
        let mut selected: Vec<SamCard> = hand.iter()
            .filter(|card| card.rank == rank as f64)
            .cloned()
            .collect();
        selected = tlmn_sort_hand_inner(selected);
        return if selected.len() >= 3 {
            {
                let start = selected.len() - 3;
                success(selected.drain(start..).collect())
            }
        } else {
            error("NOT_ENOUGH_CARDS")
        };
    }

    if source == "3dt" {
        return pair_run_from_hand(hand, 3);
    }
    if source == "4dt" {
        return pair_run_from_hand(hand, 4);
    }

    if let Some(rank) = rank_after_prefix(&source, &["tu quy", "tuquy", "four"]) {
        let mut selected: Vec<SamCard> = hand.iter()
            .filter(|card| card.rank == rank as f64)
            .cloned()
            .collect();
        selected = tlmn_sort_hand_inner(selected);
        return if selected.len() == 4 { success(selected) } else { error("NOT_ENOUGH_CARDS") };
    }

    if let Some(argument) = pair_run_argument(&source) {
        let ranks = tlmn_parse_rank_sequence_inner(argument);
        if !consecutive_ranks(&ranks, 3, 4) {
            return error("INVALID_PAIR_RUN");
        }
        let mut selected = Vec::with_capacity(ranks.len() * 2);
        for rank in ranks {
            let pair = select_by_rank(hand, rank, 2);
            if pair.len() != 2 { return error("NOT_ENOUGH_CARDS"); }
            selected.extend(pair);
        }
        return success(selected);
    }

    if let Some(argument) = straight_argument(&source) {
        let ranks = tlmn_parse_rank_sequence_inner(argument);
        if !consecutive_ranks(&ranks, 3, usize::MAX) {
            return error("INVALID_STRAIGHT");
        }
        let mut selected = Vec::with_capacity(ranks.len());
        for rank in ranks {
            let Some(card) = tlmn_sort_hand_inner(hand.iter()
                .filter(|card| card.rank == rank as f64)
                .cloned()
                .collect()).into_iter().last() else {
                return error("NOT_ENOUGH_CARDS");
            };
            selected.push(card);
        }
        return success(selected);
    }

    if let Some(argument) = explicit_single_argument(&source) {
        if let Some(card) = tlmn_parse_card_code_inner(argument) {
            if !hand.iter().any(|item| item.id == card.id) {
                return error("CARD_NOT_IN_HAND");
            }
            return success(vec![card]);
        }
    }

    parse_plain_cards(hand, &source)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(rank: u32, suit: &str) -> SamCard {
        SamCard {
            rank: rank as f64,
            suit: suit.to_string(),
            id: format!("{}{}", rank, suit),
        }
    }

    #[test]
    fn parses_rank_groups_pair_runs_straights_and_numbered_selections() {
        let hand = vec![
            card(3, "b"), card(3, "ch"), card(3, "r"), card(3, "c"),
            card(4, "b"), card(4, "ch"),
            card(5, "b"), card(5, "ch"),
            card(6, "b"), card(6, "ch"),
            card(8, "b"), card(15, "b"),
        ];

        let pair = parse_play_text(&hand, "danh doi3");
        assert_eq!(pair["ok"], true);
        assert_eq!(pair["cards"].as_array().unwrap().len(), 2);
        let spaced_pair = parse_play_text(&hand, "doi 3");
        assert_eq!(spaced_pair["ok"], true);
        assert_eq!(spaced_pair["cards"].as_array().unwrap().len(), 2);

        let triple = parse_play_text(&hand, "sam co 3");
        assert_eq!(triple["ok"], true);
        let triple_ids: Vec<&str> = triple["cards"].as_array().unwrap()
            .iter().map(|card| card["id"].as_str().unwrap()).collect();
        let expected_triple_ids: Vec<String> = select_by_rank(&hand, 3, 3)
            .iter().map(|card| card.id.clone()).collect();
        assert_eq!(triple_ids, expected_triple_ids.iter().map(String::as_str).collect::<Vec<_>>());

        let pair_run = parse_play_text(&hand, "3dt");
        assert_eq!(pair_run["ok"], true);
        assert_eq!(pair_run["cards"].as_array().unwrap().len(), 6);

        let explicit_pair_run = parse_play_text(&hand, "doi thong 3 4 5");
        assert_eq!(explicit_pair_run["ok"], true);
        assert_eq!(explicit_pair_run["cards"].as_array().unwrap().len(), 6);

        let straight = parse_play_text(&hand, "sanh 4 5 6");
        assert_eq!(straight["ok"], true);
        assert_eq!(straight["cards"].as_array().unwrap().len(), 3);

        let selection = parse_play_text(&hand, "chon 1,2");
        assert_eq!(selection["ok"], true);
        assert_eq!(selection["cards"].as_array().unwrap().len(), 2);

        let plain = parse_play_text(&hand, "8b,2b");
        assert_eq!(plain["ok"], true);
        assert_eq!(plain["cards"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn preserves_tlmn_parser_error_codes_and_hand_membership_checks() {
        let hand = vec![card(3, "b"), card(3, "ch"), card(4, "b")];
        assert_eq!(parse_play_text(&hand, "").get("code").and_then(Value::as_str), Some("EMPTY_PLAY"));
        assert_eq!(parse_play_text(&hand, "chon 1,1").get("code").and_then(Value::as_str), Some("INVALID_SELECTION"));
        assert_eq!(parse_play_text(&hand, "doi 8").get("code").and_then(Value::as_str), Some("NOT_ENOUGH_CARDS"));
        assert_eq!(parse_play_text(&hand, "doi thong 3 5 6").get("code").and_then(Value::as_str), Some("INVALID_PAIR_RUN"));
        assert_eq!(parse_play_text(&hand, "8b 8b").get("code").and_then(Value::as_str), Some("DUPLICATE_CARD"));
        assert_eq!(parse_play_text(&hand, "9b").get("code").and_then(Value::as_str), Some("CARD_NOT_IN_HAND"));
        assert_eq!(parse_play_text(&hand, "not-a-card").get("code").and_then(Value::as_str), Some("UNRECOGNIZED_PLAY"));
    }
}
