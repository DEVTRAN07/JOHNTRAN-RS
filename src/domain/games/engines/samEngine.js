"use strict";

// Compatibility adapter only. Card rules, dealing, validation and ranking run in Rust.
const nativeCore = require("../../../../native");

const SUITS = Object.freeze([
  { code: "b", symbol: "♠", color: "black", weight: 0 },
  { code: "ch", symbol: "♣", color: "black", weight: 1 },
  { code: "r", symbol: "♦", color: "red", weight: 2 },
  { code: "c", symbol: "♥", color: "red", weight: 3 }
]);
const SUIT_WEIGHT = Object.freeze({ b: 0, ch: 1, r: 2, c: 3 });
const RANK_LABEL = Object.freeze({
  3: "3", 4: "4", 5: "5", 6: "6", 7: "7", 8: "8", 9: "9",
  10: "10", 11: "J", 12: "Q", 13: "K", 14: "A", 15: "2"
});
const WHITE_HAND_PRIORITY = Object.freeze([
  "longStraight", "fourTwos", "sameColor", "threeTriples", "fivePairs"
]);
const WHITE_HAND_LABEL = Object.freeze({
  longStraight: "SẢNH RỒNG 10 LÁ",
  fourTwos: "TỨ QUÝ 2",
  sameColor: "10 LÁ CÙNG MÀU",
  threeTriples: "3 SÁM CÔ",
  fivePairs: "5 ĐÔI"
});

function requireRust(operation, args = []) {
  const response = nativeCore.trySamOperation(operation, args);
  if (!response?.used) {
    const diagnostics = nativeCore.getSamEngineDiagnostics?.() || {};
    throw new Error(
      "Rust Sâm engine không khả dụng (" + operation + "): " +
      (diagnostics.lastError || diagnostics.loadError || "native addon chưa được build")
    );
  }
  return response.value;
}

function parseJsonResult(value, operation, validate) {
  if (typeof value !== "string") {
    throw new TypeError("Rust Sâm trả về dữ liệu " + operation + " không hợp lệ");
  }
  let parsed;
  try { parsed = JSON.parse(value); }
  catch (error) {
    throw new Error("Không thể đọc kết quả Rust Sâm " + operation + ": " + error.message);
  }
  if (!validate(parsed)) throw new TypeError("Rust Sâm trả về schema không hợp lệ: " + operation);
  return parsed;
}

function toNativeCombo(combo) {
  if (!combo || typeof combo !== "object") return null;
  const comboType = combo.type || combo.comboType || combo.combo_type;
  const mainRank = combo.mainRank ?? combo.main_rank;
  const highSuit = combo.highSuit ?? combo.high_suit;
  const cardCount = combo.cardCount ?? combo.card_count;
  return {
    ...combo,
    comboType,
    combo_type: comboType,
    mainRank,
    main_rank: mainRank,
    highSuit,
    high_suit: highSuit,
    cardCount,
    card_count: cardCount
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
  const deck = requireRust("sam_create_deck");
  if (!Array.isArray(deck) || deck.length !== 52) {
    throw new TypeError("Rust Sâm tạo bộ bài không hợp lệ");
  }
  return deck;
}

function sortHand(cards) {
  const sorted = requireRust("sam_sort_hand", [Array.isArray(cards) ? cards : []]);
  if (!Array.isArray(sorted)) throw new TypeError("Rust Sâm sort_hand không hợp lệ");
  return sorted;
}

function shuffleDeck(random = Math.random) {
  const samples = Array.from({ length: 51 }, () => {
    const sample = Number(random());
    return Number.isFinite(sample) ? sample : 0;
  });
  return parseJsonResult(
    requireRust("sam_shuffle_deck", [samples]),
    "shuffle_deck",
    value => Array.isArray(value) && value.length === 52
  );
}

function dealCards(playerIds, random = Math.random) {
  const ids = Array.isArray(playerIds) ? playerIds.map(String) : [];
  if (ids.length < 2 || ids.length > 4 || new Set(ids).size !== ids.length) {
    throw new RangeError("Sâm cần từ 2 đến 4 người chơi riêng biệt.");
  }
  const samples = Array.from({ length: 52 }, () => {
    const sample = Number(random());
    return Number.isFinite(sample) ? sample : 0;
  });
  return parseJsonResult(
    requireRust("sam_deal_cards", [ids, samples]),
    "deal_cards",
    value => value && value.hands && typeof value.firstPlayerId === "string" &&
      Array.isArray(value.remainingDeck)
  );
}

function normalizeText(value) {
  const result = requireRust("sam_normalize_text", [String(value || "")]);
  if (typeof result !== "string") throw new TypeError("Rust Sâm normalize_text không hợp lệ");
  return result;
}

function parseCardCode(value) {
  return requireRust("sam_parse_card_code", [String(value || "")]);
}

function parsePlayText(hand, input) {
  return parseJsonResult(
    requireRust("sam_parse_play_text", [Array.isArray(hand) ? hand : [], String(input || "")]),
    "parse_play_text",
    value => value && typeof value.ok === "boolean"
  );
}

function analyzeCombo(cards) {
  return fromNativeCombo(requireRust("sam_analyze_combo", [Array.isArray(cards) ? cards : []]));
}

function canBeat(candidate, current) {
  return Boolean(requireRust("sam_can_beat", [
    toNativeCombo(candidate),
    toNativeCombo(current)
  ]));
}

function validatePlay(hand, inputCards, currentCombo = null, options = {}) {
  const value = requireRust("sam_validate_play", [
    Array.isArray(hand) ? hand : [],
    Array.isArray(inputCards) ? inputCards : [],
    toNativeCombo(currentCombo),
    Boolean(options?.mustContainThreeOfSpades)
  ]);
  if (!value || typeof value.ok !== "boolean") {
    throw new TypeError("Rust Sâm validate_play không hợp lệ");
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

function removeCards(hand, playedCards) {
  const removed = requireRust("sam_remove_cards", [
    Array.isArray(hand) ? hand : [],
    Array.isArray(playedCards) ? playedCards : []
  ]);
  if (!Array.isArray(removed)) throw new TypeError("Rust Sâm remove_cards không hợp lệ");
  return removed;
}

function detectWhiteHand(hand) {
  const result = requireRust("sam_detect_white_hand", [Array.isArray(hand) ? hand : []]);
  return result == null ? null : String(result);
}

function compareWhiteHands(handA, typeA, handB, typeB) {
  return Number(requireRust("sam_compare_white_hands", [
    Array.isArray(handA) ? handA : [],
    String(typeA || ""),
    Array.isArray(handB) ? handB : [],
    String(typeB || "")
  ]));
}

function cardLabel(card) {
  return String(requireRust("sam_card_label", [card || {}]));
}

function formatCards(cards) {
  return String(requireRust("sam_format_cards", [Array.isArray(cards) ? cards : []]));
}

module.exports = {
  SUITS,
  SUIT_WEIGHT,
  RANK_LABEL,
  WHITE_HAND_PRIORITY,
  WHITE_HAND_LABEL,
  createDeck,
  sortHand,
  shuffleDeck,
  dealCards,
  normalizeText,
  parseCardCode,
  parsePlayText,
  analyzeCombo,
  canBeat,
  validatePlay,
  removeCards,
  detectWhiteHand,
  compareWhiteHands,
  cardLabel,
  formatCards,
  getNativeDiagnostics: nativeCore.getSamEngineDiagnostics
};
