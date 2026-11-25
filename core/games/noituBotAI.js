"use strict";

// All opening, offline reply and curated-definition decisions are owned by Rust.
// JS is retained only for Zalo/service integration and external dictionary HTTP.
const engine = require("./noituEngine");
const dictionary = require("../runtime/services/games/ghepchuService");
const nativeCore = require("../../native");

const diagnostics = nativeCore.getNoituAiDiagnostics?.() || { active: false };
if (!diagnostics.active) {
  throw new Error(
    "Rust Nối Từ AI bắt buộc phải được build và kích hoạt: " +
    (diagnostics.lastError || diagnostics.loadError || "native addon chưa hoạt động")
  );
}

function invokeRust(operation, payload = {}) {
  const response = nativeCore.tryNoituAiOperation(operation, payload);
  if (!response?.used) {
    const status = nativeCore.getNoituAiDiagnostics?.() || {};
    throw new Error(
      "Rust Nối Từ AI không khả dụng (" + operation + "): " +
      (status.lastError || status.loadError || "native addon chưa hoạt động")
    );
  }
  return response.value;
}

function randomPayload(random) {
  if (typeof random !== "function") return {};
  const randomValue = Number(random());
  return Number.isFinite(randomValue) ? { randomValue } : {};
}

function requireParsedPhrase(value, operation) {
  if (value == null) return null;
  if (typeof value !== "object" ||
      typeof value.display !== "string" ||
      typeof value.normalized !== "string" ||
      typeof value.first !== "string" ||
      typeof value.last !== "string" ||
      !Array.isArray(value.syllables)) {
    throw new TypeError("Rust Nối Từ AI trả về ParsedNoituPhrase không hợp lệ: " + operation);
  }
  return value;
}

const openingData = invokeRust("opening_phrases");
const replyData = invokeRust("reply_bank");
const curatedData = invokeRust("curated_dictionary");
const OPENING_PHRASES = Object.freeze(
  Array.isArray(openingData?.phrases) ? openingData.phrases.map(String) : []
);
const REPLY_BANK = Object.freeze(replyData?.bank && typeof replyData.bank === "object"
  ? replyData.bank : {});
const CURATED_MEANINGS = Object.freeze(curatedData?.meanings && typeof curatedData.meanings === "object"
  ? curatedData.meanings : {});

function getCuratedMeaning(value) {
  const meaning = invokeRust("curated_meaning", { phrase: String(value || "") });
  if (meaning == null) return null;
  if (!meaning || typeof meaning !== "object" || typeof meaning.definition !== "string") {
    throw new TypeError("Rust Nối Từ AI trả về curated meaning không hợp lệ");
  }
  return meaning;
}

async function getPhraseMeaning(value, options = {}) {
  const curated = getCuratedMeaning(value);
  if (curated) return curated;
  return dictionary.lookupVietnameseTerm(value, {
    ...options,
    timeoutMs: options.timeoutMs || 700
  });
}

function chooseOpeningPhrase(random) {
  const selected = invokeRust("choose_opening", randomPayload(random));
  return typeof selected?.phrase === "string" ? selected.phrase : null;
}

function chooseReply(session, random) {
  const used = session?.used instanceof Set
    ? Array.from(session.used, String)
    : Array.isArray(session?.used) ? session.used.map(String) : [];
  return requireParsedPhrase(invokeRust("choose_reply", {
    required: String(session?.currentPhrase?.last || ""),
    used,
    ...randomPayload(random)
  }), "choose_reply");
}

function chooseReplyWithMeaning(session, random) {
  const used = session?.used instanceof Set
    ? Array.from(session.used, String)
    : Array.isArray(session?.used) ? session.used.map(String) : [];
  const selected = invokeRust("choose_reply_with_meaning", {
    required: String(session?.currentPhrase?.last || ""),
    used,
    ...randomPayload(random)
  });
  if (selected == null) return { reply: null, meaning: null };
  const reply = requireParsedPhrase(selected.reply, "choose_reply_with_meaning");
  if (!reply || !selected.meaning || typeof selected.meaning.definition !== "string") {
    throw new TypeError("Rust Nối Từ AI trả về reply/meaning không hợp lệ");
  }
  return { reply, meaning: selected.meaning };
}

async function findDynamicReply(session, options = {}) {
  const display = String(session?.currentPhrase?.display || "");
  const prefix = display.trim().split(/\s+/).at(-1);
  if (!prefix) return null;

  const required = engine.normalizeSyllable(prefix);
  const used = session?.used instanceof Set
    ? Array.from(session.used, String)
    : Array.isArray(session?.used) ? session.used.map(String) : [];
  const fetchSuggestions = options.fetchSuggestions || dictionary.fetchSuggestions;

  try {
    const suggestions = await fetchSuggestions(prefix, {
      getJson: options.getJson,
      timeoutMs: options.timeoutMs || 700,
      now: options.now
    });
    const selected = invokeRust("filter_dynamic_suggestions", {
      required,
      used,
      suggestions: Array.isArray(suggestions) ? suggestions.map(String) : [],
      ...randomPayload(options.random)
    });
    return requireParsedPhrase(selected, "filter_dynamic_suggestions");
  } catch {
    return null;
  }
}

module.exports = {
  OPENING_PHRASES,
  REPLY_BANK,
  chooseOpeningPhrase,
  chooseReply,
  chooseReplyWithMeaning,
  findDynamicReply,
  getCuratedMeaning,
  getPhraseMeaning,
  CURATED_MEANINGS,
  getNativeDiagnostics: nativeCore.getNoituAiDiagnostics
};
