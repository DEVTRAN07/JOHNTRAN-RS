// Sâm domain engine: card parsing, combination rules, validation, deck and play-text parsing.
// Public N-API adapters and shared card/result types remain at the crate boundary in lib.rs.
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;
use std::collections::HashSet;
use crate::{is_js_whitespace, SamCard, SamCombo, SamValidationResult};

pub(crate) fn sam_suit_weight(suit: &str) -> i32 {
    match suit {
        "b" => 0,
        "ch" => 1,
        "r" => 2,
        "c" => 3,
        _ => -1,
    }
}

pub(crate) fn sam_valid_rank(rank: f64) -> bool {
    rank.is_finite() && rank.fract() == 0.0 && (3.0..=15.0).contains(&rank)
}

pub(crate) fn sam_sort_hand_inner(mut cards: Vec<SamCard>) -> Vec<SamCard> {
    cards.sort_by(|left, right| {
        left.rank.partial_cmp(&right.rank).unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| sam_suit_weight(&left.suit).cmp(&sam_suit_weight(&right.suit)))
    });
    cards
}

pub(crate) fn sam_parse_card_code_inner(value: &str) -> Option<SamCard> {
    let source = value.trim_matches(is_js_whitespace).to_ascii_lowercase();
    let (rank_text, suit_text) = if let Some(rest) = source.strip_prefix("10") {
        ("10", rest)
    } else {
        let mut chars = source.chars();
        let rank = chars.next()?;
        let rest: String = chars.collect();
        if !matches!(rank, '3'..='9' | 'j' | 'q' | 'k' | 'a' | '2') {
            return None;
        }
        return sam_build_card(rank.to_string().as_str(), rest.as_str());
    };
    sam_build_card(rank_text, suit_text)
}

pub(crate) fn sam_build_card(rank_text: &str, suit_text: &str) -> Option<SamCard> {
    let rank = match rank_text {
        "j" => 11.0,
        "q" => 12.0,
        "k" => 13.0,
        "a" => 14.0,
        "2" => 15.0,
        _ => rank_text.parse::<f64>().ok()?,
    };
    let suit = match suit_text {
        "t" => "ch",
        "b" | "ch" | "r" | "c" => suit_text,
        _ => return None,
    };
    if !sam_valid_rank(rank) {
        return None;
    }
    Some(SamCard {
        rank,
        suit: suit.to_string(),
        id: format!("{}{}", rank as u32, suit),
    })
}

pub(crate) fn sam_analyze_combo_inner(input_cards: Vec<SamCard>) -> Option<SamCombo> {
    let cards = sam_sort_hand_inner(input_cards);
    if cards.is_empty() || cards.iter().any(|card| !sam_valid_rank(card.rank) || sam_suit_weight(&card.suit) < 0) {
        return None;
    }

    let mut counts: Vec<(i64, usize)> = Vec::new();
    for card in &cards {
        let rank = card.rank as i64;
        if let Some((_, count)) = counts.iter_mut().find(|(existing, _)| *existing == rank) {
            *count += 1;
        } else {
            counts.push((rank, 1));
        }
    }
    counts.sort_by_key(|(rank, _)| *rank);
    let ranks: Vec<i64> = counts.iter().map(|(rank, _)| *rank).collect();

    let max_card = cards.last()?;
    let mut combo_type = String::new();
    let mut main_rank = max_card.rank;
    if cards.len() == 1 {
        combo_type = "single".to_string();
    } else if cards.len() == 2 && counts.len() == 1 {
        combo_type = "pair".to_string();
    } else if cards.len() == 3 && counts.len() == 1 {
        combo_type = "triple".to_string();
    } else if cards.len() == 4 && counts.len() == 1 {
        combo_type = "fourKind".to_string();
    } else if cards.len() >= 3 && counts.len() == cards.len()
        && !ranks.contains(&15)
        && ranks.iter().enumerate().all(|(index, rank)| index == 0 || *rank == ranks[index - 1] + 1)
    {
        combo_type = "straight".to_string();
        main_rank = *ranks.last()? as f64;
    }
    if combo_type.is_empty() {
        return None;
    }

    let high_suit = cards.iter().map(|card| sam_suit_weight(&card.suit)).max().unwrap_or(-1);
    Some(SamCombo {
        combo_type,
        length: cards.len() as u32,
        main_rank,
        high_suit,
        card_count: cards.len() as u32,
        cards,
    })
}

pub(crate) fn sam_can_beat_inner(candidate: Option<&SamCombo>, current: Option<&SamCombo>) -> bool {
    let Some(candidate) = candidate else { return false; };
    let Some(current) = current else { return true; };

    if candidate.combo_type == "fourKind" && current.combo_type == "single" && current.main_rank == 15.0 {
        return true;
    }
    if candidate.combo_type == "fourKind" && current.combo_type == "fourKind" {
        return candidate.main_rank > current.main_rank;
    }
    if candidate.combo_type != current.combo_type || candidate.length != current.length {
        return false;
    }
    candidate.main_rank > current.main_rank
}

pub(crate) fn sam_validation_error(code: &str, combo: Option<SamCombo>, current_combo: Option<SamCombo>) -> SamValidationResult {
    SamValidationResult {
        ok: false,
        code: Some(code.to_string()),
        combo,
        current_combo,
    }
}

pub(crate) fn sam_validate_play_inner(
    hand: Vec<SamCard>,
    input_cards: Vec<SamCard>,
    current_combo: Option<SamCombo>,
    must_contain_three_of_spades: bool,
) -> SamValidationResult {
    let selected = sam_sort_hand_inner(input_cards);
    if selected.is_empty() {
        return sam_validation_error("EMPTY_PLAY", None, None);
    }

    let mut ids = std::collections::HashSet::new();
    if selected.iter().any(|card| !ids.insert(card.id.clone())) {
        return sam_validation_error("DUPLICATE_CARD", None, None);
    }

    let hand_ids: std::collections::HashSet<String> = hand.into_iter().map(|card| card.id).collect();
    if selected.iter().any(|card| !hand_ids.contains(&card.id)) {
        return sam_validation_error("CARD_NOT_IN_HAND", None, None);
    }

    let Some(combo) = sam_analyze_combo_inner(selected.clone()) else {
        return sam_validation_error("INVALID_COMBINATION", None, None);
    };

    if must_contain_three_of_spades && !ids.contains("3b") {
        return sam_validation_error("MUST_PLAY_THREE_SPADES", None, None);
    }

    if let Some(current) = current_combo.as_ref() {
        if !sam_can_beat_inner(Some(&combo), Some(current)) {
            return SamValidationResult {
                ok: false,
                code: Some("CANNOT_BEAT".to_string()),
                combo: Some(combo),
                current_combo,
            };
        }
    }

    SamValidationResult {
        ok: true,
        code: None,
        combo: Some(combo),
        current_combo: None,
    }
}

pub(crate) fn sam_detect_white_hand_inner(input_hand: Vec<SamCard>) -> Option<String> {
    let cards = sam_sort_hand_inner(input_hand);
    if cards.len() != 10 {
        return None;
    }

    let mut counts: Vec<(i64, usize)> = Vec::new();
    for card in &cards {
        let rank = card.rank as i64;
        if let Some((_, count)) = counts.iter_mut().find(|(existing, _)| *existing == rank) {
            *count += 1;
        } else {
            counts.push((rank, 1));
        }
    }
    counts.sort_by_key(|(rank, _)| *rank);
    let ranks: Vec<i64> = counts.iter().map(|(rank, _)| *rank).collect();
    let mut priorities: Vec<&str> = Vec::new();

    if ranks.len() == 10 && !ranks.contains(&15)
        && ranks.iter().enumerate().all(|(index, rank)| index == 0 || *rank == ranks[index - 1] + 1)
    {
        priorities.push("longStraight");
    }
    if counts.iter().any(|(rank, count)| *rank == 15 && *count == 4) {
        priorities.push("fourTwos");
    }
    let is_red = |suit: &str| suit != "b" && suit != "ch";
    if cards.iter().all(|card| is_red(&card.suit)) || cards.iter().all(|card| !is_red(&card.suit)) {
        priorities.push("sameColor");
    }
    if counts.iter().filter(|(_, count)| *count == 3).count() >= 3 {
        priorities.push("threeTriples");
    }
    let pair_units: usize = counts.iter().map(|(_, count)| count / 2).sum();
    if pair_units >= 5 {
        priorities.push("fivePairs");
    }

    ["longStraight", "fourTwos", "sameColor", "threeTriples", "fivePairs"]
        .iter()
        .find(|kind| priorities.contains(kind))
        .map(|kind| (*kind).to_string())
}

pub(crate) fn sam_white_hand_priority(kind: &str) -> i32 {
    match kind {
        "longStraight" => 0,
        "fourTwos" => 1,
        "sameColor" => 2,
        "threeTriples" => 3,
        "fivePairs" => 4,
        _ => -1,
    }
}

pub(crate) fn sam_white_hand_score(hand: Vec<SamCard>, kind: &str) -> f64 {
    let cards = sam_sort_hand_inner(hand);
    let mut counts: Vec<(f64, usize)> = Vec::new();
    for card in &cards {
        if let Some((_, count)) = counts.iter_mut().find(|(rank, _)| *rank == card.rank) {
            *count += 1;
        } else {
            counts.push((card.rank, 1));
        }
    }
    cards.iter()
        .filter(|card| {
            let count = counts.iter().find(|(rank, _)| *rank == card.rank).map(|(_, count)| *count).unwrap_or(0);
            if kind == "threeTriples" { count == 3 }
            else if kind == "fivePairs" { count >= 2 }
            else { true }
        })
        .map(|card| card.rank)
        .fold(0.0_f64, f64::max)
}

pub(crate) fn sam_card_label_inner(card: &SamCard) -> String {
    let rank = match card.rank as i32 {
        3..=10 if sam_valid_rank(card.rank) => format!("{}", card.rank as i32),
        11 if card.rank == 11.0 => "J".to_string(),
        12 if card.rank == 12.0 => "Q".to_string(),
        13 if card.rank == 13.0 => "K".to_string(),
        14 if card.rank == 14.0 => "A".to_string(),
        15 if card.rank == 15.0 => "2".to_string(),
        _ => card.rank.to_string(),
    };
    let suit = match card.suit.as_str() {
        "b" => "♠",
        "ch" => "♣",
        "r" => "♦",
        "c" => "♥",
        _ => card.suit.as_str(),
    };
    format!("{}{}", rank, suit)
}


pub(crate) fn sam_cards_to_value(cards: &[SamCard]) -> Value {
    Value::Array(cards.iter().map(|card| json!({
        "rank": card.rank,
        "suit": card.suit,
        "id": card.id
    })).collect())
}

pub(crate) fn sam_parse_rank_token_inner(token: &str) -> Option<i64> {
    match token {
        "j" => Some(11),
        "q" => Some(12),
        "k" => Some(13),
        "a" => Some(14),
        "2" => Some(15),
        "10" => Some(10),
        _ => {
            let rank = token.parse::<i64>().ok()?;
            (3..=9).contains(&rank).then_some(rank)
        }
    }
}

pub(crate) fn sam_is_play_separator(character: char) -> bool {
    is_js_whitespace(character)
        || matches!(character, ',' | ';' | '.' | '+' | '/' | '|')
}

pub(crate) fn sam_is_sequence_separator(character: char) -> bool {
    is_js_whitespace(character) || matches!(character, ',' | '.' | '_' | '-')
}

pub(crate) fn sam_parse_command_rank(source: &str, aliases: &[&str]) -> Option<i64> {
    for alias in aliases {
        if let Some(rest) = source.strip_prefix(alias) {
            let token = rest.trim_matches(is_js_whitespace);
            if let Some(rank) = sam_parse_rank_token_inner(token) {
                return Some(rank);
            }
        }
    }
    None
}

pub(crate) fn sam_parse_selection_inner(hand: &[SamCard], source: &str) -> Option<Value> {
    let aliases = ["chon", "select", "vitri", "vi tri"];
    let mut remainder = None;
    for alias in aliases {
        if let Some(rest) = source.strip_prefix(alias) {
            if rest.chars().next().is_some_and(is_js_whitespace) {
                remainder = Some(rest);
                break;
            }
        }
    }
    let Some(remainder) = remainder else { return None; };

    let tokens: Vec<&str> = remainder
        .split(|character: char| is_js_whitespace(character) || matches!(character, ',' | ';'))
        .filter(|token| !token.is_empty())
        .collect();
    if tokens.is_empty() {
        return Some(json!({ "ok": false, "code": "INVALID_SELECTION" }));
    }

    let mut indexes = Vec::with_capacity(tokens.len());
    for token in tokens {
        let parsed = token.parse::<f64>().ok();
        let Some(number) = parsed.filter(|number| number.is_finite() && number.fract() == 0.0
            && *number >= 1.0 && *number <= hand.len() as f64) else {
            return Some(json!({ "ok": false, "code": "INVALID_SELECTION" }));
        };
        let index = number as usize - 1;
        if indexes.contains(&index) {
            return Some(json!({ "ok": false, "code": "INVALID_SELECTION" }));
        }
        indexes.push(index);
    }
    let cards = sam_sort_hand_inner(indexes.into_iter().map(|index| hand[index].clone()).collect());
    Some(json!({ "ok": true, "cards": sam_cards_to_value(&cards) }))
}

pub(crate) fn sam_parse_rank_group_inner(hand: &[SamCard], source: &str) -> Option<Value> {
    let commands: [(&[&str], usize, bool); 4] = [
        (&["doi", "pair"], 2, false),
        (&["samco", "sam co", "sam", "triple"], 3, false),
        (&["tuquy", "tu quy", "four"], 4, true),
        (&[], 0, false),
    ];
    for (aliases, required, exact_count) in commands {
        if aliases.is_empty() { continue; }
        if let Some(rank) = sam_parse_command_rank(source, aliases) {
            let mut cards: Vec<SamCard> = sam_sort_hand_inner(hand.to_vec())
                .into_iter().filter(|card| card.rank == rank as f64).collect();
            let valid = if exact_count { cards.len() == required } else { cards.len() >= required };
            if !valid {
                return Some(json!({ "ok": false, "code": "NOT_ENOUGH_CARDS" }));
            }
            if !exact_count {
                cards = cards.into_iter().rev().take(required).collect();
                cards.reverse();
            }
            let cards = sam_sort_hand_inner(cards);
            return Some(json!({ "ok": true, "cards": sam_cards_to_value(&cards) }));
        }
    }
    None
}

pub(crate) fn sam_parse_straight_inner(hand: &[SamCard], source: &str) -> Option<Value> {
    let rest = if let Some(rest) = source.strip_prefix("sanh") {
        rest
    } else if let Some(rest) = source.strip_prefix("straight") {
        rest
    } else {
        return None;
    };
    if !rest.chars().next().is_some_and(is_js_whitespace) {
        return None;
    }
    let compact: String = rest.chars()
        .filter(|character| !sam_is_sequence_separator(*character))
        .flat_map(char::to_lowercase)
        .collect();

    let chars: Vec<char> = compact.chars().collect();
    let mut index = 0usize;
    let mut ranks: Vec<i64> = Vec::new();
    let mut invalid = false;
    while index < chars.len() {
        let token = if chars[index] == '1' && chars.get(index + 1) == Some(&'0') {
            index += 2;
            "10".to_string()
        } else {
            let token = chars[index].to_string();
            index += 1;
            token
        };
        if let Some(rank) = sam_parse_rank_token_inner(&token) {
            ranks.push(rank);
        } else {
            invalid = true;
            break;
        }
    }

    let invalid_sequence = invalid || ranks.len() < 3 || ranks.contains(&15)
        || ranks.iter().enumerate().any(|(position, rank)| {
            position > 0 && *rank != ranks[position - 1] + 1
        });
    if invalid_sequence {
        return Some(json!({ "ok": false, "code": "INVALID_STRAIGHT" }));
    }

    let sorted = sam_sort_hand_inner(hand.to_vec());
    let mut selected = Vec::with_capacity(ranks.len());
    for rank in ranks {
        let Some(card) = sorted.iter().rev().find(|card| card.rank == rank as f64) else {
            return Some(json!({ "ok": false, "code": "NOT_ENOUGH_CARDS" }));
        };
        selected.push(card.clone());
    }
    let selected = sam_sort_hand_inner(selected);
    Some(json!({ "ok": true, "cards": sam_cards_to_value(&selected) }))
}

pub(crate) fn sam_parse_card_tokens_inner(source: &str) -> Value {
    let characters: Vec<char> = source.chars().collect();
    let mut index = 0usize;
    let mut cards = Vec::new();

    while index < characters.len() {
        if sam_is_play_separator(characters[index]) {
            index += 1;
            continue;
        }

        let rank_token = if characters[index] == '1'
            && characters.get(index + 1) == Some(&'0')
        {
            index += 2;
            "10".to_string()
        } else if matches!(characters[index], '3'..='9' | 'j' | 'q' | 'k' | 'a' | '2') {
            let token = characters[index].to_string();
            index += 1;
            token
        } else {
            return json!({ "ok": false, "code": "UNRECOGNIZED_PLAY" });
        };

        let suit_token = if characters.get(index) == Some(&'c')
            && characters.get(index + 1) == Some(&'h')
        {
            index += 2;
            "ch".to_string()
        } else if characters.get(index).is_some_and(|character| matches!(character, 'b' | 'r' | 'c' | 't')) {
            let token = characters[index].to_string();
            index += 1;
            token
        } else {
            return json!({ "ok": false, "code": "UNRECOGNIZED_PLAY" });
        };

        let code = format!("{rank_token}{suit_token}");
        let Some(card) = sam_parse_card_code_inner(&code) else {
            return json!({ "ok": false, "code": "INVALID_CARD" });
        };
        cards.push(card);
    }

    if cards.is_empty() {
        return json!({ "ok": false, "code": "UNRECOGNIZED_PLAY" });
    }

    let mut seen = std::collections::HashSet::new();
    if cards.iter().any(|card| !seen.insert(card.id.clone())) {
        return json!({ "ok": false, "code": "DUPLICATE_CARD" });
    }
    let cards = sam_sort_hand_inner(cards);
    json!({ "ok": true, "cards": sam_cards_to_value(&cards) })
}

pub(crate) fn sam_parse_play_text_inner(hand: &[SamCard], input: &str) -> Value {
    let normalized = sam_normalize_text_inner(input);
    let mut source = normalized.as_str();
    for prefix in ["danh", "play"] {
        if let Some(rest) = source.strip_prefix(prefix) {
            if rest.chars().next().is_some_and(is_js_whitespace) {
                source = rest.trim_start_matches(is_js_whitespace);
                break;
            }
        }
    }
    source = source.trim_matches(is_js_whitespace);
    if source.is_empty() {
        return json!({ "ok": false, "code": "EMPTY_PLAY" });
    }

    if let Some(selection) = sam_parse_selection_inner(hand, source) {
        return selection;
    }
    if let Some(group) = sam_parse_rank_group_inner(hand, source) {
        return group;
    }
    if let Some(straight) = sam_parse_straight_inner(hand, source) {
        return straight;
    }

    let parsed = sam_parse_card_tokens_inner(source);
    if parsed.get("ok").and_then(Value::as_bool) != Some(true) {
        return parsed;
    }
    let cards = parsed.get("cards").and_then(Value::as_array).cloned().unwrap_or_default();
    let ids: std::collections::HashSet<&str> = hand.iter().map(|card| card.id.as_str()).collect();
    if cards.iter().any(|card| card.get("id").and_then(Value::as_str)
        .is_none_or(|id| !ids.contains(id)))
    {
        return json!({ "ok": false, "code": "CARD_NOT_IN_HAND" });
    }
    json!({ "ok": true, "cards": Value::Array(cards) })
}

pub(crate) fn sam_random_index_inner(sample: f64, maximum: usize) -> usize {
    let scaled = (sample * (maximum as f64 + 1.0)).floor();
    if scaled.is_nan() { 0 } else { scaled.max(0.0).min(maximum as f64) as usize }
}

pub(crate) fn sam_shuffle_deck_with_samples(mut deck: Vec<SamCard>, random_values: &[f64]) -> Vec<SamCard> {
    let mut sample_index = 0usize;
    for index in (1..deck.len()).rev() {
        let sample = random_values.get(sample_index).copied().unwrap_or(0.0);
        let next = sam_random_index_inner(sample, index);
        deck.swap(index, next);
        sample_index += 1;
    }
    deck
}

pub(crate) fn sam_deal_cards_inner(player_ids: &[String], random_values: &[f64]) -> Result<Value, String> {
    if player_ids.len() < 2 || player_ids.len() > 4 {
        return Err("Sâm cần từ 2 đến 4 người chơi riêng biệt.".to_string());
    }
    let unique: std::collections::HashSet<&str> = player_ids.iter().map(String::as_str).collect();
    if unique.len() != player_ids.len() || player_ids.iter().any(String::is_empty) {
        return Err("Sâm cần từ 2 đến 4 người chơi riêng biệt.".to_string());
    }

    let deck = sam_shuffle_deck_with_samples(crate::sam_create_deck(), random_values);
    let dealt_count = player_ids.len() * 10;
    let mut hands: Vec<Vec<SamCard>> = vec![Vec::with_capacity(10); player_ids.len()];
    for index in 0..dealt_count {
        hands[index % player_ids.len()].push(deck[index].clone());
    }

    let mut output_hands = serde_json::Map::new();
    for (uid, hand) in player_ids.iter().zip(hands.iter_mut()) {
        let sorted = sam_sort_hand_inner(std::mem::take(hand));
        output_hands.insert(uid.clone(), sam_cards_to_value(&sorted));
    }

    let first_sample = random_values.get(51).copied().unwrap_or(0.0);
    let first_index = sam_random_index_inner(first_sample, player_ids.len() - 1);
    Ok(json!({
        "hands": Value::Object(output_hands),
        "firstPlayerId": player_ids[first_index],
        "remainingDeck": sam_cards_to_value(&deck[dealt_count..])
    }))
}

pub(crate) fn sam_normalize_text_inner(value: &str) -> String {
    value
        .nfd()
        .filter(|character| !('\u{0300}'..='\u{036F}').contains(character))
        .map(|character| if character == 'đ' || character == 'Đ' { 'd' } else { character })
        .collect::<String>()
        .to_lowercase()
        .trim_matches(is_js_whitespace)
        .to_string()
}

#[cfg(test)]
mod sam_tests {
    use super::*;

    fn card(rank: f64, suit: &str) -> SamCard {
        SamCard { rank, suit: suit.to_string(), id: format!("{}{}", rank as u32, suit) }
    }

    #[test]
    fn creates_and_sorts_the_standard_deck() {
        let deck = crate::sam_create_deck();
        assert_eq!(deck.len(), 52);
        let mut sorted = deck.clone();
        sorted.reverse();
        sorted = sam_sort_hand_inner(sorted);
        assert_eq!(sorted.first().unwrap().id, "3b");
        assert_eq!(sorted.last().unwrap().id, "15c");
    }

    #[test]
    fn parses_card_codes_and_normalizes_vietnamese_text() {
        assert_eq!(sam_parse_card_code_inner("10CH").unwrap().id, "10ch");
        assert_eq!(sam_parse_card_code_inner("At").unwrap().id, "14ch");
        assert!(sam_parse_card_code_inner("16b").is_none());
        assert_eq!(sam_normalize_text_inner("  ĐIỆN THOẠI! "), "dien thoai!");
    }

    #[test]
    fn analyzes_combinations_and_compares_four_of_a_kind() {
        let pair = sam_analyze_combo_inner(vec![card(3.0, "b"), card(3.0, "r")]).unwrap();
        assert_eq!(pair.combo_type, "pair");
        let four = sam_analyze_combo_inner(vec![
            card(7.0, "b"), card(7.0, "ch"), card(7.0, "r"), card(7.0, "c")
        ]).unwrap();
        let two = sam_analyze_combo_inner(vec![card(15.0, "c")]).unwrap();
        assert!(sam_can_beat_inner(Some(&four), Some(&two)));
        assert!(!sam_can_beat_inner(Some(&pair), Some(&two)));
    }

    #[test]
    fn white_hand_tiebreak_returns_the_full_rank_difference() {
        let low = vec![card(5.0, "b")];
        let high = vec![card(8.0, "b")];
        assert_eq!(crate::sam_compare_white_hands(low, "sameColor".to_string(), high, "sameColor".to_string()), 3);
    }

    #[test]
    fn detects_white_hand_priorities() {
        let long_straight: Vec<SamCard> = (3..=12).map(|rank| card(rank as f64, "b")).collect();
        assert_eq!(sam_detect_white_hand_inner(long_straight), Some("longStraight".to_string()));
        let five_pairs: Vec<SamCard> = (3..=7).flat_map(|rank| {
            vec![card(rank as f64, "b"), card(rank as f64, "c")]
        }).collect();
        assert_eq!(sam_detect_white_hand_inner(five_pairs), Some("fivePairs".to_string()));
    }
}
