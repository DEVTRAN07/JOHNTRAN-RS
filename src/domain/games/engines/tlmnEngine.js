"use strict";

// Compatibility adapter only. Tiến Lên card rules, parsing, AI and scoring run in Rust.
const nativeCore = require("../../../../native");

const SUITS = Object.freeze([
  { code: "b", name: "Bích", symbol: "♠", weight: 0 },
  { code: "ch", name: "Chuồn", symbol: "♣", weight: 1 },
  { code: "r", name: "Rô", symbol: "♦", weight: 2 },
  { code: "c", name: "Cơ", symbol: "♥", weight: 3 }
]);
const SUIT_WEIGHT = Object.freeze({ b: 0, ch: 1, t: 1, r: 2, c: 3 });
const RANKS = Object.freeze([
  { value: 3, label: "3" }, { value: 4, label: "4" },
  { value: 5, label: "5" }, { value: 6, label: "6" },
  { value: 7, label: "7" }, { value: 8, label: "8" },
  { value: 9, label: "9" }, { value: 10, label: "10" },
  { value: 11, label: "J" }, { value: 12, label: "Q" },
  { value: 13, label: "K" }, { value: 14, label: "A" },
  { value: 15, label: "2" }
]);
const RANK_LABEL = Object.freeze(Object.fromEntries(RANKS.map(item => [item.value, item.label])));
const COMBO_LABEL = Object.freeze({
  single: "Bài lẻ", pair: "Đôi", triple: "Sám cô",
  straight: "Sảnh", fourKind: "Tứ quý", pairRun: "Đôi thông"
});
const WHITE_HAND_PRIORITY = Object.freeze([
  "dragonStraight", "sixPairRun", "fourTriples", "twoFourKinds",
  "twelveSameSuit", "fivePairRun", "fourTwos", "sixPairs"
]);
const WHITE_HAND_LABEL = Object.freeze({
  dragonStraight: "SẢNH RỒNG 3 ĐẾN A",
  sixPairRun: "6 ĐÔI THÔNG",
  fourTriples: "4 BỘ BA",
  twoFourKinds: "2 TỨ QUÝ",
  twelveSameSuit: "12 LÁ ĐỒNG CHẤT",
  fivePairRun: "5 ĐÔI THÔNG",
  fourTwos: "TỨ QUÝ 2",
  sixPairs: "6 ĐÔI"
});

function requireRust(operation, args = []) {
  const response = nativeCore.tryTlmnOperation(operation, args);
  if (!response?.used) {
    const diagnostics = nativeCore.getTlmnEngineDiagnostics?.() || {};
    throw new Error(
      "Rust Tiến Lên engine không khả dụng (" + operation + "): " +
      (diagnostics.lastError || diagnostics.loadError || "native addon chưa được build")
    );
  }
  return response.value;
}

function parseJsonResult(value, operation, validate) {
  if (typeof value !== "string") {
    throw new TypeError("Rust Tiến Lên trả về dữ liệu " + operation + " không hợp lệ");
  }
  let parsed;
  try { parsed = JSON.parse(value); }
  catch (error) {
    throw new Error("Không thể đọc kết quả Rust Tiến Lên " + operation + ": " + error.message);
  }
  if (!validate(parsed)) throw new TypeError("Rust Tiến Lên trả về schema không hợp lệ: " + operation);
  return parsed;
}

function toNativeCard(card) {
  const rank = Number(card?.rank);
  const suit = String(card?.suit || "b");
  const safeRank = Number.isFinite(rank) ? rank : 0;
  const id = typeof card?.id === "string" && card.id
    ? card.id
    : String(safeRank) + suit;
  return { rank: safeRank, suit, id };
}

function toNativeCards(cards) {
  return (toNativeCards(cards)).map(toNativeCard);
}

function toNativeCombo(combo) {
  if (!combo || typeof combo !== "object") return null;
  const comboType = String(combo.type || combo.comboType || combo.combo_type || "");
  const cards = toNativeCards(combo.cards);
  const cardCount = Number(combo.cardCount ?? combo.card_count ?? cards.length);
  const length = Number(combo.length ?? cards.length);
  const ranks = cards.map(card => card.rank).filter(Number.isFinite);
  const mainRank = Number(combo.mainRank ?? combo.main_rank ?? Math.max(0, ...ranks));
  const suits = cards.map(card => SUIT_WEIGHT[card.suit] ?? 0);
  const highSuit = Number(combo.highSuit ?? combo.high_suit ?? Math.max(0, ...suits));
  return {
    comboType,
    cards,
    length: Number.isFinite(length) ? length : cards.length,
    mainRank: Number.isFinite(mainRank) ? mainRank : 0,
    highSuit: Number.isFinite(highSuit) ? highSuit : 0,
    cardCount: Number.isFinite(cardCount) ? cardCount : cards.length
  };
}

function fromNativeCombo(combo) {
  if (!combo || typeof combo !== "object") return null;
  return {
    type: combo.type || combo.comboType || combo.combo_type,
    cards: Array.isArray(combo.cards) ? combo.cards : [],
    length: Number(combo.length) || 0,
    mainRank: Number(combo.mainRank ?? combo.main_rank) || 0,
    highSuit: Number(combo.highSuit ?? combo.high_suit) || 0,
    cardCount: Number(combo.cardCount ?? combo.card_count) || 0
  };
}

function createDeck() {
  const deck = requireRust("tlmn_create_deck");
  if (!Array.isArray(deck) || deck.length !== 52) {
    throw new TypeError("Rust Tiến Lên tạo bộ bài không hợp lệ");
  }
  return deck;
}

function shuffleDeck(random = Math.random) {
  const samples = Array.from({ length: 51 }, () => {
    const sample = Number(random());
    return Number.isFinite(sample) ? sample : 0;
  });
  return parseJsonResult(
    requireRust("tlmn_shuffle_deck", [samples]),
    "shuffle_deck",
    value => Array.isArray(value) && value.length === 52
  );
}

function dealCards(playerIds, random = Math.random) {
  const ids = Array.isArray(playerIds) ? playerIds.map(String) : [];
  if (ids.length < 2 || ids.length > 4 || new Set(ids).size !== ids.length) {
    throw new RangeError("Tiến Lên cần từ 2 đến 4 người chơi riêng biệt.");
  }
  const samples = Array.from({ length: 52 }, () => {
    const sample = Number(random());
    return Number.isFinite(sample) ? sample : 0;
  });
  return parseJsonResult(
    requireRust("tlmn_deal_cards", [ids, samples]),
    "deal_cards",
    value => value && value.hands && typeof value.firstPlayerId === "string" &&
      Array.isArray(value.remainingDeck)
  );
}

function normalizeText(value) {
  return String(requireRust("tlmn_normalize_text", [String(value || "")]));
}

function cardCode(card) {
  return String(requireRust("tlmn_card_code", [toNativeCard(card)]));
}

function parseCardCode(value) {
  return requireRust("tlmn_parse_card_code", [String(value || "")]);
}

function compareCards(left, right) {
  return Number(requireRust("tlmn_compare_cards", [toNativeCard(left), toNativeCard(right)]));
}

function sortHand(cards) {
  const sorted = requireRust("tlmn_sort_hand", [toNativeCards(cards)]);
  if (!Array.isArray(sorted)) throw new TypeError("Rust Tiến Lên sort_hand không hợp lệ");
  return sorted;
}

function parseRank(value) {
  const result = requireRust("tlmn_parse_rank", [String(value || "")]);
  return result == null ? null : Number(result);
}

function parseRankSequence(value) {
  const result = requireRust("tlmn_parse_rank_sequence", [String(value || "")]);
  if (!Array.isArray(result)) throw new TypeError("Rust Tiến Lên parse_rank_sequence không hợp lệ");
  return result.map(Number);
}

function parsePlayText(hand, input) {
  return parseJsonResult(
    requireRust("tlmn_parse_play_text", [
      toNativeCards(hand),
      String(input || "")
    ]),
    "parse_play_text",
    value => value && typeof value.ok === "boolean"
  );
}

function analyzeCombo(cards) {
  return fromNativeCombo(requireRust("tlmn_analyze_combo", [toNativeCards(cards)]));
}

function canBeat(candidate, current) {
  return Boolean(requireRust("tlmn_can_beat", [
    toNativeCombo(candidate),
    toNativeCombo(current)
  ]));
}

function validatePlay(hand, inputCards, currentCombo = null, options = {}) {
  const value = requireRust("tlmn_validate_play", [
    toNativeCards(hand),
    toNativeCards(inputCards),
    toNativeCombo(currentCombo),
    Boolean(options?.mustContainThreeOfSpades)
  ]);
  if (!value || typeof value.ok !== "boolean") {
    throw new TypeError("Rust Tiến Lên validate_play không hợp lệ");
  }
  if (value.ok) return { ok: true, combo: fromNativeCombo(value.combo) };
  if (value.code === "CANNOT_BEAT") {
    return {
      ok: false,
      code: value.code,
      combo: fromNativeCombo(value.combo),
      currentCombo: fromNativeCombo(value.currentCombo ?? value.current_combo)
    };
  }
  return { ok: false, code: value.code };
}

function tryChooseAiMove(hand, currentCombo = null, passed = false, quick = false) {
  const value = requireRust("tlmn_choose_ai_move", [
    Array.isArray(hand) ? hand : [],
    toNativeCombo(currentCombo),
    Boolean(passed),
    Boolean(quick)
  ]);
  if (value == null) return { used: true, value: null };
  const combo = fromNativeCombo(value.combo);
  if (!combo) throw new TypeError("Rust Tiến Lên AI trả về tổ hợp không hợp lệ");
  return {
    used: true,
    value: {
      cards: Array.isArray(value.cards) ? value.cards : combo.cards.map(card => ({ ...card })),
      input: String(value.input || ""),
      combo,
      score: Number(value.score)
    }
  };
}

function removeCards(hand, playedCards) {
  const cards = requireRust("tlmn_remove_cards", [
    Array.isArray(hand) ? hand : [],
    toNativeCards(playedCards)
  ]);
  if (!Array.isArray(cards)) throw new TypeError("Rust Tiến Lên remove_cards không hợp lệ");
  return cards;
}

function detectWhiteHand(hand) {
  const result = requireRust("tlmn_detect_white_hand", [Array.isArray(hand) ? hand : []]);
  return result == null ? null : String(result);
}

function whiteHandHighCard(hand, type) {
  return requireRust("tlmn_white_hand_high_card", [
    Array.isArray(hand) ? hand : [],
    String(type || "")
  ]);
}

function whiteHandCompareCards(hand, type) {
  const result = requireRust("tlmn_white_hand_compare_cards", [
    Array.isArray(hand) ? hand : [],
    String(type || "")
  ]);
  if (!Array.isArray(result)) throw new TypeError("Rust Tiến Lên white_hand_compare_cards không hợp lệ");
  return result;
}

function compareWhiteHands(handA, typeA, handB, typeB) {
  return Number(requireRust("tlmn_compare_white_hands", [
    toNativeCards(handA),
    String(typeA || ""),
    toNativeCards(handB),
    String(typeB || "")
  ]));
}

function rankLabel(rank) {
  const numeric = Number(rank);
  if (!Number.isFinite(numeric) || !RANK_LABEL[numeric]) return String(rank);
  return String(requireRust("tlmn_rank_label", [numeric]));
}

function cardLabel(card) {
  return String(requireRust("tlmn_card_label", [toNativeCard(card)]));
}

function formatCards(cards) {
  return String(requireRust("tlmn_format_cards", [Array.isArray(cards) ? cards : []]));
}

module.exports = {
  SUITS,
  RANKS,
  RANK_LABEL,
  SUIT_WEIGHT,
  COMBO_LABEL,
  createDeck,
  cardCode,
  parseCardCode,
  compareCards,
  sortHand,
  shuffleDeck,
  dealCards,
  normalizeText,
  parseRank,
  parseRankSequence,
  parsePlayText,
  analyzeCombo,
  canBeat,
  validatePlay,
  tryChooseAiMove,
  removeCards,
  WHITE_HAND_PRIORITY,
  WHITE_HAND_LABEL,
  detectWhiteHand,
  whiteHandHighCard,
  whiteHandCompareCards,
  compareWhiteHands,
  rankLabel,
  cardLabel,
  formatCards,
  getNativeDiagnostics: nativeCore.getTlmnEngineDiagnostics
};
