"use strict";

const nativeCore = require("../../native");

const INTENTIONAL_RECALL_TTL_MS = 10 * 60 * 1000;
const INTENTIONAL_RECALL_MAX = 10000;
const intentionalRecalls = new Map(); // Bounded mirror for safe N-API fallback.

let nativeCache = null;
let nativeCacheLastError = null;
const NativeLruCacheManager = nativeCore.NativeLruCacheManager;
if (process.env.JT_RUST_INTENTIONAL_RECALL === "1" &&
    typeof NativeLruCacheManager === "function") {
  try {
    nativeCache = new NativeLruCacheManager(INTENTIONAL_RECALL_MAX, INTENTIONAL_RECALL_TTL_MS);
  } catch (error) {
    nativeCacheLastError = String(error?.stack || error?.message || error);
  }
}

function normalize(value) {
  return value == null ? "" : String(value).trim();
}

function intentionalRecallKey(threadId, cliMsgId) {
  const thread = normalize(threadId);
  const clientId = normalize(cliMsgId);
  return thread && clientId ? thread + "\\u0000" + clientId : "";
}

function cacheSize() {
  if (nativeCache) {
    try {
      const stats = JSON.parse(nativeCache.stats());
      if (Number.isFinite(stats.size)) return stats.size;
    } catch (error) {
      nativeCacheLastError = String(error?.stack || error?.message || error);
    }
  }
  return intentionalRecalls.size;
}

function rememberIntentionalRecall(threadId, target, source = "command", now = Date.now()) {
  const key = intentionalRecallKey(threadId, target?.cliMsgId);
  if (!key) return [];

  // Keep a bounded mirror so native addon faults cannot silently drop markers
  // already stored in Rust.
  intentionalRecalls.delete(key);
  intentionalRecalls.set(key, {
    expiresAt: now + INTENTIONAL_RECALL_TTL_MS,
    source: String(source || "command")
  });
  while (intentionalRecalls.size > INTENTIONAL_RECALL_MAX) {
    const oldest = intentionalRecalls.keys().next().value;
    if (oldest === undefined) break;
    intentionalRecalls.delete(oldest);
  }

  if (nativeCache) {
    try {
      const evicted = nativeCache.set(key, INTENTIONAL_RECALL_TTL_MS, now);
      for (const evictedKey of evicted) intentionalRecalls.delete(evictedKey);
      nativeCacheLastError = null;
    } catch (error) {
      nativeCacheLastError = String(error?.stack || error?.message || error);
      nativeCache = null;
    }
  }
  return [key];
}

function forgetIntentionalRecall(keys) {
  for (const key of Array.isArray(keys) ? keys : []) {
    intentionalRecalls.delete(key);
    if (nativeCache) {
      try { nativeCache.invalidate(key); }
      catch (error) {
        nativeCacheLastError = String(error?.stack || error?.message || error);
        nativeCache = null;
      }
    }
  }
}

function pruneIntentionalRecalls(now = Date.now()) {
  if (nativeCache) {
    try {
      const expired = nativeCache.pruneExpired(now);
      for (const key of expired) intentionalRecalls.delete(key);
      nativeCacheLastError = null;
      return expired;
    } catch (error) {
      nativeCacheLastError = String(error?.stack || error?.message || error);
      nativeCache = null;
    }
  }

  const expired = [];
  for (const [key, value] of intentionalRecalls) {
    if (!value || value.expiresAt <= now) {
      intentionalRecalls.delete(key);
      expired.push(key);
    }
  }
  return expired;
}

function isIntentionalRecall(event, now = Date.now()) {
  const threadId = normalize(event?.threadId);
  const data = event?.data || {};
  const content = data.content && typeof data.content === "object" ? data.content : {};
  const cliMsgId = content.cliMsgId ?? data.cliMsgId;
  const key = intentionalRecallKey(threadId, cliMsgId);
  if (!key) return false;

  if (nativeCache) {
    try {
      const matched = nativeCache.getInclusive(key, now);
      const mirror = intentionalRecalls.get(key);
      if (mirror && mirror.expiresAt <= now) {
        intentionalRecalls.delete(key);
      } else if (matched && mirror) {
        // Keep the bounded mirror's eviction order aligned with Rust LRU hits.
        intentionalRecalls.delete(key);
        intentionalRecalls.set(key, mirror);
      }
      nativeCacheLastError = null;
      return matched;
    } catch (error) {
      nativeCacheLastError = String(error?.stack || error?.message || error);
      nativeCache = null;
    }
  }

  const marker = intentionalRecalls.get(key);
  if (!marker) return false;
  if (marker.expiresAt <= now) {
    intentionalRecalls.delete(key);
    return false;
  }
  return true;
}

async function recallIntentionally(api, target, threadId, type, source = "command") {
  if (typeof api?.undo !== "function") {
    throw new Error("Zalo API undo không khả dụng");
  }
  const message = {
    msgId: target?.msgId,
    cliMsgId: target?.cliMsgId
  };
  const markers = rememberIntentionalRecall(threadId, message, source);
  try {
    return await api.undo(message, threadId, type);
  } catch (error) {
    forgetIntentionalRecall(markers);
    throw error;
  }
}

function getNativeDiagnostics() {
  return {
    loaded: typeof NativeLruCacheManager === "function",
    active: Boolean(nativeCache),
    enabled: process.env.JT_RUST_INTENTIONAL_RECALL === "1",
    lastError: nativeCacheLastError
  };
}

module.exports = {
  INTENTIONAL_RECALL_TTL_MS,
  rememberIntentionalRecall,
  forgetIntentionalRecall,
  isIntentionalRecall,
  recallIntentionally,
  getNativeDiagnostics,
  _test: {
    clear() {
      intentionalRecalls.clear();
      if (nativeCache) {
        try { nativeCache.clear(); }
        catch (error) {
          nativeCacheLastError = String(error?.stack || error?.message || error);
          nativeCache = null;
        }
      }
    },
    size: cacheSize,
    prune: pruneIntentionalRecalls
  }
};
