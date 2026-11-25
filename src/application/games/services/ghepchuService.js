"use strict";

// Ghép Chữ gameplay lives in Rust. This JS module keeps only dictionary HTTP I/O,
// response caching and the adapter boundary used by the unchanged Canvas/UI layer.
const ROUND_SECONDS = 90;
const CORRECT_POINTS = 10;
const API_BASE = "https://dict.minhqnd.com/api/v1";
const API_TIMEOUT_MS = 1800;
const API_PREFIX_ATTEMPTS = 4;
const API_LOOKUP_BATCH = 8;
const API_POOL_MAX = 160;
const API_CACHE_TTL_MS = 10 * 60 * 1000;
const LOOKUP_CACHE_TTL_MS = 6 * 60 * 60 * 1000;
const HINT_TEXT = "Chữ cái VIẾT HOA là chữ cái đầu tiên của từ cần tìm!";

const nativeCore = require("../../../../native");
const { LRUCache } = require("../../../../core/cache/lru");

const diagnostics = nativeCore.getGhepchuServiceDiagnostics?.() || { active: false };
if (!diagnostics.active) {
  throw new Error(
    "Rust Ghép Chữ service bắt buộc phải được build và kích hoạt: " +
    (diagnostics.lastError || diagnostics.loadError || "native addon chưa hoạt động")
  );
}

const suggestionCache = new LRUCache({ max: 256, ttl: API_CACHE_TTL_MS });
const lookupCache = new LRUCache({ max: 512, ttl: API_CACHE_TTL_MS });
const termLookupCache = new LRUCache({ max: 1024, ttl: API_CACHE_TTL_MS });
const apiWordPool = new LRUCache({ max: API_POOL_MAX, ttl: Number.MAX_SAFE_INTEGER });
let refreshPromise = null;

function invokeRust(operation, payload = {}) {
  const response = nativeCore.tryGhepchuServiceOperation(operation, payload);
  if (!response?.used) {
    const status = nativeCore.getGhepchuServiceDiagnostics?.() || {};
    throw new Error(
      "Rust Ghép Chữ helper không khả dụng (" + operation + "): " +
      (status.lastError || status.loadError || "native addon chưa hoạt động")
    );
  }
  return response.value;
}

function expectString(value, operation) {
  if (typeof value !== "string") {
    throw new TypeError("Rust Ghép Chữ trả về chuỗi không hợp lệ: " + operation);
  }
  return value;
}

function expectArray(value, operation) {
  if (!Array.isArray(value)) {
    throw new TypeError("Rust Ghép Chữ trả về mảng không hợp lệ: " + operation);
  }
  return value;
}

const FALLBACK_WORD_BANK = Object.freeze(
  expectArray(invokeRust("fallback_word_bank"), "fallback_word_bank")
    .map(item => Object.freeze({
      answer: String(item?.answer || ""),
      definition: String(item?.definition || "")
    }))
);
const PREFIXES = Object.freeze(
  expectArray(invokeRust("suggestion_prefixes"), "suggestion_prefixes").map(String)
);

function normalizeAnswer(value) {
  return expectString(
    invokeRust("normalize_answer", { value: String(value || "") }),
    "normalize_answer"
  );
}

function normalizePhrase(value) {
  return expectString(
    invokeRust("normalize_phrase", { value: String(value || "") }),
    "normalize_phrase"
  );
}

function isPlayablePhrase(value) {
  const result = invokeRust("is_playable_phrase", { value: String(value || "") });
  if (typeof result !== "boolean") throw new TypeError("Rust Ghép Chữ is_playable_phrase không hợp lệ");
  return result;
}

function formatPuzzleLetters(answer) {
  return expectArray(
    invokeRust("format_puzzle_letters", { value: String(answer || "") }),
    "format_puzzle_letters"
  ).map(String);
}

function randomize(items, random) {
  const values = Array.isArray(items) ? items.map(String) : [];
  if (values.length < 2) return values;
  const payload = { letters: values };
  if (typeof random === "function") {
    payload.samples = Array.from({ length: values.length - 1 }, () => {
      const sample = Number(random());
      return Number.isFinite(sample) ? sample : 0;
    });
  }
  return expectArray(invokeRust("shuffle_once", payload), "shuffle_once").map(String);
}

function shuffleLetters(answer, random) {
  const letters = formatPuzzleLetters(answer);
  if (letters.length < 2) return letters;
  for (let attempt = 0; attempt < 16; attempt += 1) {
    const shuffled = randomize(letters, random);
    if (shuffled.join("") !== letters.join("")) return shuffled;
  }
  throw new Error("Rust Ghép Chữ không thể tạo thứ tự chữ cái đã xáo trộn");
}

function extractSuggestionWords(payload) {
  return expectArray(
    invokeRust("extract_suggestion_words", { payload: payload ?? null }),
    "extract_suggestion_words"
  ).map(String);
}

function getHttpJson(options = {}) {
  if (typeof options.getJson === "function") return options.getJson;
  return require("../../../../core/runtime/queuedHttp").getJson;
}

function getApiTimeout(options = {}) {
  const requested = Number(options.timeoutMs);
  if (!Number.isFinite(requested) || requested <= 0) return API_TIMEOUT_MS;
  return Math.max(250, Math.min(API_TIMEOUT_MS, requested));
}

async function fetchSuggestions(prefix, options = {}) {
  const timeout = getApiTimeout(options);
  const key = normalizePhrase(prefix);
  const now = Number(options.now) || Date.now();
  const cached = suggestionCache.get(key, now);
  if (cached !== undefined) return cached;

  const url = API_BASE + "/suggest?q=" + encodeURIComponent(key) + "&limit=20";
  const response = await getHttpJson(options)(url, {
    timeout,
    retries: 0,
    headers: { Accept: "application/json" }
  });
  const payload = response?.data ?? response;
  const words = extractSuggestionWords(payload);
  suggestionCache.set(key, words, API_CACHE_TTL_MS, now);
  return words;
}

async function lookupVietnameseWord(word, options = {}) {
  const timeout = getApiTimeout(options);
  const key = normalizePhrase(word);
  const now = Number(options.now) || Date.now();
  const cached = lookupCache.get(key, now);
  if (cached !== undefined) return cached;

  const url = API_BASE + "/lookup?word=" + encodeURIComponent(key) +
    "&lang=vi&def_lang=vi";
  const response = await getHttpJson(options)(url, {
    timeout,
    retries: 0,
    headers: { Accept: "application/json" }
  });
  const payload = response?.data ?? response;
  if (!payload?.exists || !Array.isArray(payload.results)) {
    lookupCache.set(key, null, API_CACHE_TTL_MS, now);
    return null;
  }

  const vietnamese = payload.results.find(item => String(item?.lang_code || "").toLowerCase() === "vi");
  const meaning = (vietnamese?.meanings || []).find(item =>
    String(item?.definition_lang || "vi").toLowerCase() === "vi" &&
    typeof item?.definition === "string" &&
    item.definition.trim()
  );
  if (!vietnamese || !meaning) {
    lookupCache.set(key, null, API_CACHE_TTL_MS, now);
    return null;
  }

  const entry = {
    answer: normalizePhrase(payload.word || key),
    definition: meaning.definition.trim(),
    dictionarySource: meaning.source || "dict.minhqnd.com",
    source: "api"
  };
  if (!isPlayablePhrase(entry.answer)) return null;
  lookupCache.set(key, entry, LOOKUP_CACHE_TTL_MS, now);
  return entry;
}

async function refreshApiWordPool(options = {}) {
  if (refreshPromise) return refreshPromise;
  refreshPromise = (async () => {
    const random = typeof options.random === "function" ? options.random : null;
    const prefixPayload = { limit: API_PREFIX_ATTEMPTS };
    if (random) {
      prefixPayload.samples = Array.from(
        { length: Math.max(0, PREFIXES.length - 1) },
        () => {
          const sample = Number(random());
          return Number.isFinite(sample) ? sample : 0;
        }
      );
    }
    const prefixes = expectArray(
      invokeRust("select_suggestion_prefixes", prefixPayload),
      "select_suggestion_prefixes"
    ).map(String);

    // HTTP is the transport boundary. Rust still normalizes, filters,
    // deduplicates and validates every returned word before it enters a game.
    const suggestionGroups = await Promise.all(prefixes.map(async prefix => {
      try {
        return await fetchSuggestions(prefix, options);
      } catch (error) {
        options.onApiError?.(error);
        return [];
      }
    }));
    const suggestions = [...new Set(suggestionGroups.flat())];
    const candidates = randomize(
      suggestions.filter(word => !apiWordPool.has(normalizeAnswer(word))),
      random
    ).slice(0, API_LOOKUP_BATCH);

    const entries = await Promise.all(candidates.map(async candidate => {
      try {
        return await lookupVietnameseWord(candidate, options);
      } catch (error) {
        options.onApiError?.(error);
        return null;
      }
    }));

    let added = 0;
    for (const entry of entries) {
      if (!entry || !isPlayablePhrase(entry.answer)) continue;
      const key = normalizeAnswer(entry.answer);
      if (!apiWordPool.has(key)) {
        apiWordPool.set(key, entry);
        added++;
      }
    }
    return added;
  })().finally(() => {
    refreshPromise = null;
  });
  return refreshPromise;
}

async function lookupVietnameseTerm(term, options = {}) {
  const key = normalizePhrase(term);
  if (!key) return null;
  const now = Number(options.now) || Date.now();
  const cached = termLookupCache.get(key, now);
  if (cached !== undefined) return cached;

  const url = API_BASE + "/lookup?word=" + encodeURIComponent(key) +
    "&lang=vi&def_lang=vi";
  const response = await getHttpJson(options)(url, {
    timeout: getApiTimeout(options),
    retries: 0,
    headers: { Accept: "application/json" }
  });
  const payload = response?.data ?? response;
  if (!payload?.exists || !Array.isArray(payload.results)) {
    termLookupCache.set(key, null, API_CACHE_TTL_MS, now);
    return null;
  }

  const vietnamese = payload.results.find(item => String(item?.lang_code || "").toLowerCase() === "vi");
  const meaning = (vietnamese?.meanings || []).find(item =>
    String(item?.definition_lang || "vi").toLowerCase() === "vi" &&
    typeof item?.definition === "string" &&
    item.definition.trim()
  );
  if (!vietnamese || !meaning) {
    termLookupCache.set(key, null, API_CACHE_TTL_MS, now);
    return null;
  }

  const entry = {
    answer: normalizePhrase(payload.word || key),
    definition: meaning.definition.trim(),
    dictionarySource: meaning.source || "dict.minhqnd.com",
    source: "api"
  };
  termLookupCache.set(key, entry, LOOKUP_CACHE_TTL_MS, now);
  return entry;
}

function getDictionaryStats() {
  const fallbackKeys = FALLBACK_WORD_BANK.map(item => normalizeAnswer(item.answer));
  const apiKeys = [...apiWordPool.keys()];
  return {
    apiCached: apiWordPool.size,
    fallbackWords: FALLBACK_WORD_BANK.length,
    totalCached: new Set([...fallbackKeys, ...apiKeys]).size,
    apiPoolLimit: API_POOL_MAX,
    source: "dict.minhqnd.com"
  };
}

function takePuzzleEntry(session, random) {
  const entries = [...apiWordPool.entries()];
  if (!entries.length) return null;
  const payload = {
    entries: entries.map(([key, entry]) => ({ key, entry })),
    usedAnswers: Array.from(session.usedAnswers || [], String)
  };
  if (typeof random === "function") {
    const sample = Number(random());
    payload.sample = Number.isFinite(sample) ? sample : 0;
  }
  const selected = invokeRust("select_api_entry", payload);
  return selected && typeof selected === "object" ? selected : null;
}

function takeFallbackEntry(session, random) {
  const payload = { usedAnswers: Array.from(session.usedAnswers || [], String) };
  if (typeof random === "function") {
    const sample = Number(random());
    payload.sample = Number.isFinite(sample) ? sample : 0;
  }
  const selected = invokeRust("select_fallback_entry", payload);
  if (!selected || typeof selected !== "object") {
    throw new Error("Rust Ghép Chữ không có từ dự phòng khả dụng");
  }
  return selected;
}

function preparePuzzle(session, options = {}) {
  const random = typeof options.random === "function" ? options.random : null;
  const selected = takePuzzleEntry(session, random) || takeFallbackEntry(session, random);
  const normalizedAnswer = normalizeAnswer(selected.answer);
  const letters = shuffleLetters(selected.answer, random);
  const puzzle = invokeRust("build_puzzle", {
    entry: selected,
    letters,
    clue: HINT_TEXT
  });
  if (!puzzle || typeof puzzle !== "object") {
    throw new TypeError("Rust Ghép Chữ trả về puzzle không hợp lệ");
  }
  if (apiWordPool.size < API_LOOKUP_BATCH && !refreshPromise) {
    void refreshApiWordPool(options).catch(error => options.onApiError?.(error));
  }
  return { puzzle, normalizedAnswer };
}

function clearDictionaryCache() {
  suggestionCache.clear();
  lookupCache.clear();
  termLookupCache.clear();
  apiWordPool.clear();
  refreshPromise = null;
}

const helpers = {
  ROUND_SECONDS,
  CORRECT_POINTS,
  HINT_TEXT,
  FALLBACK_WORD_BANK,
  API_BASE,
  normalizeAnswer,
  normalizePhrase,
  isPlayablePhrase,
  formatPuzzleLetters,
  shuffleLetters,
  extractSuggestionWords,
  fetchSuggestions,
  preparePuzzle,
  lookupVietnameseWord,
  getApiTimeout,
  lookupVietnameseTerm,
  getDictionaryStats,
  refreshApiWordPool,
  clearDictionaryCache
};

module.exports = {
  ...helpers,
  getNativeDiagnostics: nativeCore.getGhepchuServiceDiagnostics
};
Object.assign(
  module.exports,
  require("./ghepchuRustAdapter").createGhepchuRustAdapter(helpers, nativeCore)
);
