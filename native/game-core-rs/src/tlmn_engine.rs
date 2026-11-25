// Tiến Lên domain engine: card/deck parsing, combinations, legal-play validation and AI.
// N-API wrappers and shared card/result data types stay in lib.rs for compatibility.
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;
use crate::{is_js_whitespace, sam_cards_to_value, sam_valid_rank, SamCard, SamCombo, SamValidationResult, TlmnAiMove};

pub(crate) fn tlmn_suit_weight(suit: &str) -> Option<i32> {
    match suit {
        "b" => Some(0),
        "ch" | "t" => Some(1),
        "r" => Some(2),
        "c" => Some(3),
        _ => None,
    }
}

pub(crate) fn tlmn_compare_cards_inner(left: &SamCard, right: &SamCard) -> f64 {
    let rank_difference = left.rank - right.rank;
    if rank_difference != 0.0 {
        return rank_difference;
    }
    match (tlmn_suit_weight(&left.suit), tlmn_suit_weight(&right.suit)) {
        (Some(left), Some(right)) => (left - right) as f64,
        _ => f64::NAN,
    }
}

pub(crate) fn tlmn_sort_hand_inner(mut cards: Vec<SamCard>) -> Vec<SamCard> {
    cards.sort_by(|left, right| {
        let difference = tlmn_compare_cards_inner(left, right);
        if difference.is_nan() || difference == 0.0 {
            std::cmp::Ordering::Equal
        } else if difference < 0.0 {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        }
    });
    cards
}

pub(crate) fn tlmn_create_deck_inner() -> Vec<SamCard> {
    let mut deck = Vec::with_capacity(52);
    for rank in 3..=15 {
        for suit in ["b", "ch", "r", "c"] {
            deck.push(SamCard {
                rank: rank as f64,
                suit: suit.to_string(),
                id: format!("{}{}", rank, suit),
            });
        }
    }
    deck
}

pub(crate) fn tlmn_normalize_text_inner(value: &str) -> String {
    value.nfd()
        .filter(|character| !('\u{0300}'..='\u{036F}').contains(character))
        .map(|character| if character == 'đ' || character == 'Đ' { 'd' } else { character })
        .collect::<String>()
        .to_lowercase()
        .trim_matches(is_js_whitespace)
        .to_string()
}

pub(crate) fn tlmn_rank_label_inner(rank: f64) -> String {
    match rank as i32 {
        3..=10 if sam_valid_rank(rank) => format!("{}", rank as i32),
        11 if rank == 11.0 => "J".to_string(),
        12 if rank == 12.0 => "Q".to_string(),
        13 if rank == 13.0 => "K".to_string(),
        14 if rank == 14.0 => "A".to_string(),
        15 if rank == 15.0 => "2".to_string(),
        _ => rank.to_string(),
    }
}

pub(crate) fn tlmn_card_code_inner(card: &SamCard) -> String {
    format!("{}{}", tlmn_rank_label_inner(card.rank).to_lowercase(), card.suit)
}

pub(crate) fn tlmn_build_card(rank_text: &str, suit_text: &str) -> Option<SamCard> {
    let rank = match rank_text {
        "j" => 11.0,
        "q" => 12.0,
        "k" => 13.0,
        "a" => 14.0,
        "2" => 15.0,
        _ => rank_text.parse::<f64>().ok()?,
    };
    let suit = match suit_text {
        "t" | "dt" => "ch",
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

pub(crate) fn tlmn_parse_card_code_inner(value: &str) -> Option<SamCard> {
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
        return tlmn_build_card(rank.to_string().as_str(), rest.as_str());
    };
    tlmn_build_card(rank_text, suit_text)
}

pub(crate) fn tlmn_parse_rank_inner(value: &str) -> Option<u32> {
    let raw = value.to_lowercase();
    let rank = match raw.as_str() {
        "j" => 11,
        "q" => 12,
        "k" => 13,
        "a" => 14,
        "2" => 15,
        _ => raw.parse::<u32>().ok()?,
    };
    if (3..=15).contains(&rank) { Some(rank) } else { None }
}

pub(crate) fn tlmn_parse_rank_sequence_inner(value: &str) -> Vec<u32> {
    let source: String = value.chars()
        .filter(|character| !(is_js_whitespace(*character) || matches!(*character, ',' | '.' | '_' | '-')))
        .flat_map(|character| character.to_lowercase())
        .collect();
    let chars: Vec<char> = source.chars().collect();
    let mut result = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        let (token, consumed) = if chars[index] == '1' && index + 1 < chars.len() && chars[index + 1] == '0' {
            ("10".to_string(), 2)
        } else {
            (chars[index].to_string(), 1)
        };
        let Some(rank) = tlmn_parse_rank_inner(&token) else { return Vec::new(); };
        result.push(rank);
        index += consumed;
    }
    result
}

pub(crate) fn tlmn_analyze_combo_inner(input_cards: Vec<SamCard>) -> Option<SamCombo> {
    let cards = tlmn_sort_hand_inner(input_cards);
    if cards.is_empty() || cards.iter().any(|card| !sam_valid_rank(card.rank) || tlmn_suit_weight(&card.suit).is_none()) {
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
    let unique_ranks: Vec<i64> = counts.iter().map(|(rank, _)| *rank).collect();
    let rank_counts: Vec<usize> = counts.iter().map(|(_, count)| *count).collect();
    let top = cards.last()?;
    let mut combo_type = String::new();
    let mut main_rank = top.rank;
    let mut length = cards.len();

    if cards.len() == 1 {
        combo_type = "single".to_string();
    } else if cards.len() == 2 && counts.len() == 1 && rank_counts[0] == 2 {
        combo_type = "pair".to_string();
    } else if cards.len() == 3 && counts.len() == 1 && rank_counts[0] == 3 {
        combo_type = "triple".to_string();
    } else if cards.len() == 4 && counts.len() == 1 && rank_counts[0] == 4 {
        combo_type = "fourKind".to_string();
    } else if cards.len() >= 3 && unique_ranks.len() == cards.len()
        && !unique_ranks.contains(&15)
        && unique_ranks.iter().enumerate().all(|(index, rank)| index == 0 || *rank == unique_ranks[index - 1] + 1)
    {
        combo_type = "straight".to_string();
        main_rank = *unique_ranks.last()? as f64;
    } else if cards.len() >= 6 && cards.len() <= 8 && cards.len() % 2 == 0
        && unique_ranks.len() == cards.len() / 2
        && rank_counts.iter().all(|count| *count == 2)
        && unique_ranks.iter().enumerate().all(|(index, rank)| *rank != 15 && (index == 0 || *rank == unique_ranks[index - 1] + 1))
    {
        combo_type = "pairRun".to_string();
        main_rank = *unique_ranks.last()? as f64;
        length = unique_ranks.len();
    }

    if combo_type.is_empty() {
        return None;
    }

    Some(SamCombo {
        combo_type,
        cards: cards.clone(),
        length: length as u32,
        main_rank,
        high_suit: tlmn_suit_weight(&top.suit).unwrap_or(-1),
        card_count: cards.len() as u32,
    })
}

pub(crate) fn tlmn_can_beat_inner(candidate: Option<&SamCombo>, current: Option<&SamCombo>) -> bool {
    let Some(candidate) = candidate else { return false; };
    let Some(current) = current else { return true; };

    if candidate.combo_type == current.combo_type && candidate.length == current.length {
        return candidate.main_rank > current.main_rank
            || (candidate.main_rank == current.main_rank && candidate.high_suit > current.high_suit);
    }
    if candidate.combo_type == "fourKind" && current.combo_type == "fourKind" {
        return candidate.main_rank > current.main_rank;
    }

    let target_is_two = current.combo_type == "single" && current.main_rank == 15.0;
    let target_is_two_pair = current.combo_type == "pair" && current.main_rank == 15.0;

    if candidate.combo_type == "pairRun" && candidate.length == 3
        && (target_is_two || (current.combo_type == "pairRun" && current.length == 3)) {
        return true;
    }
    if candidate.combo_type == "fourKind" && (target_is_two
        || (current.combo_type == "pairRun" && current.length == 3)) {
        return true;
    }
    if candidate.combo_type == "pairRun" && candidate.length >= 4
        && (target_is_two || target_is_two_pair || current.combo_type == "fourKind"
            || (current.combo_type == "pairRun" && current.length >= 3)) {
        return true;
    }
    false
}

pub(crate) fn tlmn_validation_error(code: &str, combo: Option<SamCombo>, current_combo: Option<SamCombo>) -> SamValidationResult {
    SamValidationResult {
        ok: false,
        code: Some(code.to_string()),
        combo,
        current_combo,
    }
}

pub(crate) fn tlmn_validate_play_inner(
    hand: Vec<SamCard>,
    input_cards: Vec<SamCard>,
    current_combo: Option<SamCombo>,
    must_contain_three_of_spades: bool,
) -> SamValidationResult {
    let selected = tlmn_sort_hand_inner(input_cards);
    if selected.is_empty() {
        return tlmn_validation_error("EMPTY_PLAY", None, None);
    }

    let mut ids = std::collections::HashSet::new();
    if selected.iter().any(|card| !ids.insert(card.id.clone())) {
        return tlmn_validation_error("DUPLICATE_CARD", None, None);
    }

    let hand_ids: std::collections::HashSet<String> = hand.into_iter().map(|card| card.id).collect();
    if selected.iter().any(|card| !hand_ids.contains(&card.id)) {
        return tlmn_validation_error("CARD_NOT_IN_HAND", None, None);
    }

    let Some(combo) = tlmn_analyze_combo_inner(selected.clone()) else {
        return tlmn_validation_error("INVALID_COMBINATION", None, None);
    };
    if must_contain_three_of_spades && !ids.contains("3b") {
        return tlmn_validation_error("MUST_PLAY_THREE_SPADES", None, None);
    }
    if let Some(current) = current_combo.as_ref() {
        if !tlmn_can_beat_inner(Some(&combo), Some(current)) {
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

pub(crate) fn tlmn_detect_white_hand_inner(hand: Vec<SamCard>) -> Option<String> {
    let cards = tlmn_sort_hand_inner(hand);
    if cards.len() != 13 { return None; }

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

    let has_run = |length: usize| -> bool {
        let paired: Vec<i64> = counts.iter()
            .filter(|(rank, count)| *rank != 15 && *count >= 2)
            .map(|(rank, _)| *rank)
            .collect();
        (0..=paired.len().saturating_sub(length))
            .any(|index| index + length <= paired.len()
                && paired[index..index + length].iter().enumerate()
                    .all(|(offset, rank)| offset == 0 || *rank == paired[index + offset - 1] + 1))
    };

    let mut priorities: Vec<&str> = Vec::new();
    let has_dragon = (3..=14).all(|rank| ranks.contains(&rank));
    if has_dragon { priorities.push("dragonStraight"); }
    if has_run(6) { priorities.push("sixPairRun"); }
    if counts.iter().filter(|(_, count)| *count >= 3).count() >= 4 { priorities.push("fourTriples"); }
    if counts.iter().filter(|(_, count)| *count == 4).count() >= 2 { priorities.push("twoFourKinds"); }
    if ["b", "ch", "r", "c"].iter().any(|suit| cards.iter().filter(|card| card.suit == suit.to_string()).count() >= 12) {
        priorities.push("twelveSameSuit");
    }
    if has_run(5) { priorities.push("fivePairRun"); }
    if counts.iter().any(|(rank, count)| *rank == 15 && *count == 4) { priorities.push("fourTwos"); }
    if counts.iter().map(|(_, count)| count / 2).sum::<usize>() >= 6 { priorities.push("sixPairs"); }

    [
        "dragonStraight", "sixPairRun", "fourTriples", "twoFourKinds",
        "twelveSameSuit", "fivePairRun", "fourTwos", "sixPairs"
    ].iter().find(|kind| priorities.contains(kind)).map(|kind| (*kind).to_string())
}

pub(crate) fn tlmn_white_hand_high_card_inner(hand: Vec<SamCard>, kind: &str) -> Option<SamCard> {
    let cards = tlmn_sort_hand_inner(hand);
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

    let pick_highest_card_of_rank = |rank: i64| -> Option<SamCard> {
        cards.iter().filter(|card| card.rank as i64 == rank).last().cloned()
    };

    if kind == "dragonStraight" { return pick_highest_card_of_rank(14); }
    if kind == "fourTwos" { return pick_highest_card_of_rank(15); }
    if kind == "twelveSameSuit" {
        let suit = ["b", "ch", "r", "c"].iter().find(|suit| cards.iter().filter(|card| card.suit == suit.to_string()).count() >= 12)?;
        return cards.iter().filter(|card| card.suit == suit.to_string()).last().cloned();
    }
    if kind == "fourTriples" || kind == "twoFourKinds" {
        let minimum = if kind == "fourTriples" { 3 } else { 4 };
        let rank = counts.iter().filter(|(_, count)| *count >= minimum).map(|(rank, _)| *rank).max()?;
        return pick_highest_card_of_rank(rank);
    }
    if kind == "sixPairs" {
        let rank = counts.iter().filter(|(_, count)| *count >= 2).map(|(rank, _)| *rank).max()?;
        return pick_highest_card_of_rank(rank);
    }
    if kind == "sixPairRun" || kind == "fivePairRun" {
        let length = if kind == "sixPairRun" { 6 } else { 5 };
        let paired: Vec<i64> = counts.iter().filter(|(rank, count)| *rank != 15 && *count >= 2).map(|(rank, _)| *rank).collect();
        let mut highest: Option<i64> = None;
        for index in 0..paired.len() {
            if index + length > paired.len() { break; }
            let run = &paired[index..index + length];
            if run.iter().enumerate().all(|(offset, rank)| offset == 0 || *rank == run[offset - 1] + 1) {
                highest = Some(highest.map_or(run[length - 1], |value| value.max(run[length - 1])));
            }
        }
        if let Some(rank) = highest { return pick_highest_card_of_rank(rank); }
    }
    cards.last().cloned()
}

pub(crate) fn tlmn_white_hand_priority(kind: &str) -> i32 {
    match kind {
        "dragonStraight" => 0,
        "sixPairRun" => 1,
        "fourTriples" => 2,
        "twoFourKinds" => 3,
        "twelveSameSuit" => 4,
        "fivePairRun" => 5,
        "fourTwos" => 6,
        "sixPairs" => 7,
        _ => -1,
    }
}

pub(crate) fn tlmn_compare_white_hands_inner(hand_a: Vec<SamCard>, type_a: &str, hand_b: Vec<SamCard>, type_b: &str) -> f64 {
    let priority = tlmn_white_hand_priority(type_a) - tlmn_white_hand_priority(type_b);
    if priority != 0 { return priority as f64; }
    let a = tlmn_white_hand_high_card_inner(hand_a, type_a);
    let b = tlmn_white_hand_high_card_inner(hand_b, type_b);
    match (a.as_ref(), b.as_ref()) {
        (None, None) => 0.0,
        (None, Some(_)) => 1.0,
        (Some(_), None) => -1.0,
        (Some(a), Some(b)) => tlmn_compare_cards_inner(b, a),
    }
}

pub(crate) fn tlmn_card_label_inner(card: &SamCard) -> String {
    let suit = match card.suit.as_str() {
        "b" => "♠",
        "ch" => "♣",
        "r" => "♦",
        "c" => "♥",
        _ => card.suit.as_str(),
    };
    format!("{}{}", tlmn_rank_label_inner(card.rank), suit)
}

pub(crate) fn tlmn_random_index_inner(sample: f64, maximum: usize) -> usize {
    let scaled = (sample * (maximum as f64 + 1.0)).floor();
    if scaled.is_nan() { 0 } else { scaled.max(0.0).min(maximum as f64) as usize }
}

pub(crate) fn tlmn_shuffle_deck_with_samples(mut deck: Vec<SamCard>, random_values: &[f64]) -> Vec<SamCard> {
    let mut sample_index = 0usize;
    for index in (1..deck.len()).rev() {
        let sample = random_values.get(sample_index).copied().unwrap_or(0.0);
        let next = tlmn_random_index_inner(sample, index);
        deck.swap(index, next);
        sample_index += 1;
    }
    deck
}

pub(crate) fn tlmn_deal_cards_inner(player_ids: &[String], random_values: &[f64]) -> Result<Value, String> {
    if player_ids.len() < 2 || player_ids.len() > 4 {
        return Err("Tiến Lên cần từ 2 đến 4 người chơi riêng biệt.".to_string());
    }
    let unique: std::collections::HashSet<&str> = player_ids.iter().map(String::as_str).collect();
    if unique.len() != player_ids.len() || player_ids.iter().any(String::is_empty) {
        return Err("Tiến Lên cần từ 2 đến 4 người chơi riêng biệt.".to_string());
    }
    let deck = tlmn_shuffle_deck_with_samples(tlmn_create_deck_inner(), random_values);
    let dealt_count = player_ids.len() * 13;
    let mut hands: Vec<Vec<SamCard>> = vec![Vec::with_capacity(13); player_ids.len()];
    for index in 0..dealt_count {
        hands[index % player_ids.len()].push(deck[index].clone());
    }
    let mut output_hands = serde_json::Map::new();
    for (uid, hand) in player_ids.iter().zip(hands.iter_mut()) {
        let sorted = tlmn_sort_hand_inner(std::mem::take(hand));
        output_hands.insert(uid.clone(), sam_cards_to_value(&sorted));
    }
    let first_sample = random_values.get(51).copied().unwrap_or(0.0);
    let first_index = tlmn_random_index_inner(first_sample, player_ids.len() - 1);
    Ok(json!({
        "hands": Value::Object(output_hands),
        "firstPlayerId": player_ids[first_index],
        "remainingDeck": sam_cards_to_value(&deck[dealt_count..])
    }))
}

pub(crate) fn tlmn_ai_combo_priority(combo_type: &str) -> f64 {
    match combo_type {
        "pairRun" => 90.0,
        "straight" => 75.0,
        "fourKind" => 70.0,
        "triple" => 45.0,
        "pair" => 30.0,
        "single" => 10.0,
        _ => 0.0,
    }
}

pub(crate) fn tlmn_choose_ai_move_inner(
    hand: Vec<SamCard>,
    current_combo: Option<SamCombo>,
    passed: bool,
    quick: bool,
) -> Option<TlmnAiMove> {
    if hand.is_empty() || hand.len() > 13 {
        return None;
    }
    let limit = 1_usize.checked_shl(hand.len() as u32)?;
    let mut best: Option<TlmnAiMove> = None;
    let mut best_score = if quick { f64::NEG_INFINITY } else { f64::INFINITY };

    // A maximum 13-card hand has 8,191 non-empty subsets. Rust validates and
    // scores all candidates in one native call, avoiding thousands of JS↔N-API calls.
    for mask in 1..limit {
        let cards: Vec<SamCard> = hand.iter().enumerate()
            .filter_map(|(index, card)| {
                if mask & (1_usize << index) != 0 { Some(card.clone()) } else { None }
            })
            .collect();

        let validation = tlmn_validate_play_inner(
            hand.clone(),
            cards,
            current_combo.clone(),
            false,
        );
        if !validation.ok {
            continue;
        }
        let Some(combo) = validation.combo else { continue; };
        if passed && !(combo.combo_type == "pairRun" && combo.length >= 4) {
            continue;
        }

        let card_count = combo.cards.len() as f64;
        let score = if quick {
            card_count * 1_000.0
                + tlmn_ai_combo_priority(&combo.combo_type) * 10.0
                - combo.main_rank * 2.0
                - f64::from(combo.high_suit)
        } else {
            let lead_penalty = if current_combo.is_some() {
                0.0
            } else if combo.cards.len() == 1 {
                0.0
            } else {
                card_count * 100.0
            };
            lead_penalty
                + card_count * 10.0
                + combo.main_rank * 3.0
                + f64::from(combo.high_suit)
        };

        let is_better = if quick { score > best_score } else { score < best_score };
        if !is_better {
            continue;
        }

        let input = combo.cards.iter()
            .map(tlmn_card_code_inner)
            .collect::<Vec<_>>()
            .join(" ");
        best_score = score;
        best = Some(TlmnAiMove {
            cards: combo.cards.clone(),
            input,
            combo,
            score,
        });
    }
    best
}

#[cfg(test)]
mod tlmn_tests {
    use super::*;

    fn card(rank: f64, suit: &str) -> SamCard {
        SamCard { rank, suit: suit.to_string(), id: format!("{}{}", rank as u32, suit) }
    }

    #[test]
    fn creates_a_deck_and_parses_aliases() {
        let deck = tlmn_create_deck_inner();
        assert_eq!(deck.len(), 52);
        assert_eq!(tlmn_parse_card_code_inner("10dt").unwrap().id, "10ch");
        assert_eq!(tlmn_parse_card_code_inner("At").unwrap().id, "14ch");
        assert_eq!(tlmn_normalize_text_inner("  ĐIỆN THOẠI! "), "dien thoai!");
    }

    #[test]
    fn parses_rank_sequences_and_compares_high_card_suits() {
        assert_eq!(tlmn_parse_rank_inner("j"), Some(11));
        assert_eq!(tlmn_parse_rank_sequence_inner("10JQKA"), vec![10, 11, 12, 13, 14]);
        assert!(tlmn_parse_rank_sequence_inner("345x").is_empty());
        assert!(tlmn_parse_rank_sequence_inner("2 3 4").iter().eq([15, 3, 4].iter()));

        let low = card(9.0, "b");
        let high = card(9.0, "c");
        assert!(tlmn_compare_cards_inner(&high, &low) > 0.0);
    }

    #[test]
    fn analyzes_pair_runs_and_gamevh_chop_rules() {
        let three_pairs: Vec<SamCard> = (3..=5).flat_map(|rank| vec![card(rank as f64, "b"), card(rank as f64, "c")]).collect();
        let four_pairs: Vec<SamCard> = (4..=7).flat_map(|rank| vec![card(rank as f64, "b"), card(rank as f64, "c")]).collect();
        let pair_run_3 = tlmn_analyze_combo_inner(three_pairs).unwrap();
        let pair_run_4 = tlmn_analyze_combo_inner(four_pairs).unwrap();
        let two = tlmn_analyze_combo_inner(vec![card(15.0, "b")]).unwrap();
        assert_eq!(pair_run_3.combo_type, "pairRun");
        assert_eq!(pair_run_3.length, 3);
        assert!(tlmn_can_beat_inner(Some(&pair_run_3), Some(&two)));
        assert_eq!(pair_run_4.length, 4);
        assert!(tlmn_can_beat_inner(Some(&pair_run_4), Some(&two)));
    }

    #[test]
    fn white_hand_detector_prioritizes_dragon_and_pair_runs() {
        let dragon: Vec<SamCard> = (3..=14).map(|rank| card(rank as f64, "b")).chain(vec![card(15.0, "c")]).collect();
        assert_eq!(tlmn_detect_white_hand_inner(dragon.clone()), Some("dragonStraight".to_string()));
        let high = tlmn_white_hand_high_card_inner(dragon, "dragonStraight").unwrap();
        assert_eq!(high.rank, 14.0);

        let six_pair_run: Vec<SamCard> = (3..=8).flat_map(|rank| vec![card(rank as f64, "b"), card(rank as f64, "c")])
            .chain(vec![card(9.0, "b")]).collect();
        assert_eq!(tlmn_detect_white_hand_inner(six_pair_run), Some("sixPairRun".to_string()));
    }
}
