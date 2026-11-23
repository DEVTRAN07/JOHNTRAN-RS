"use strict";

const nativeCore = require("../../native");
const NativeLruCacheManager = nativeCore.NativeLruCacheManager;

class LRUCache {
  constructor({ max = 1000, ttl = 300000 } = {}) {
    this.max = max;
    this.ttl = ttl;
    this.store = new Map();
    this.hits = 0;
    this.misses = 0;
    this.lastPruned = 0;
    this.inFlight = new Map();
    this.nativeManager = null;

    if (process.env.JT_RUST_LRU_CACHE !== "0" &&
        typeof NativeLruCacheManager === "function" &&
        typeof max === "number" && !Number.isNaN(max) && max >= 0 &&
        typeof ttl === "number") {
      try {
        this.nativeManager = new NativeLruCacheManager(max, ttl);
      } catch {
        this.nativeManager = null;
      }
    }
  }

  get nativeEnabled() {
    return Boolean(this.nativeManager);
  }

  _disableNative() {
    if (this.nativeManager) {
      try {
        const nativeStats = JSON.parse(this.nativeManager.stats());
        this.hits = Number(nativeStats.hits) || 0;
        this.misses = Number(nativeStats.misses) || 0;
      } catch {
        // Keep the JS counters if the addon could not report them.
      }
    }
    this.nativeManager = null;
  }

  _isExpired(entry, now = Date.now()) {
    return entry.expiresAt < now;
  }

  get size() {
    return this.store.size;
  }

  keys() {
    return this.store.keys();
  }

  *entries() {
    for (const [key, entry] of this.store) yield [key, entry.value];
  }

  has(key, now = Date.now()) {
    const timestamp = Number.isFinite(Number(now)) ? Number(now) : Date.now();
    if (this.nativeManager) {
      if (typeof key !== "string") {
        this._disableNative();
      } else {
        try {
          const present = this.nativeManager.has(key, timestamp);
          if (!present || !this.store.has(key)) {
            if (present) this.nativeManager.invalidate(key);
            this.store.delete(key);
            return false;
          }
          return true;
        } catch {
          this._disableNative();
        }
      }
    }

    const entry = this.store.get(key);
    if (!entry) return false;
    if (this._isExpired(entry, timestamp)) {
      this.store.delete(key);
      return false;
    }
    return true;
  }

  get(key, now = Date.now()) {
    const timestamp = Number.isFinite(Number(now)) ? Number(now) : Date.now();
    if (this.nativeManager) {
      if (typeof key !== "string") {
        this._disableNative();
      } else {
        try {
          const hit = this.nativeManager.get(key, timestamp);
          if (!hit) {
            this.store.delete(key);
            return undefined;
          }
          const entry = this.store.get(key);
          if (!entry) {
            this._disableNative();
            return this.get(key, timestamp);
          }
          this.store.delete(key);
          this.store.set(key, entry);
          return entry.value;
        } catch {
          this._disableNative();
        }
      }
    }

    if (!this.has(key, timestamp)) {
      this.misses++;
      return undefined;
    }
    const entry = this.store.get(key);
    this.store.delete(key);
    this.store.set(key, entry);
    this.hits++;
    return entry.value;
  }

  set(key, value, ttl = this.ttl, now = Date.now()) {
    const timestamp = Number.isFinite(Number(now)) ? Number(now) : Date.now();
    if (this.nativeManager) {
      if (typeof key !== "string" || typeof ttl !== "number") {
        this._disableNative();
      } else {
        try {
          const evicted = this.nativeManager.set(key, ttl, timestamp);
          if (this.store.has(key)) this.store.delete(key);
          this.store.set(key, { value, expiresAt: timestamp + ttl });
          for (const expiredKey of evicted) this.store.delete(expiredKey);
          return;
        } catch {
          this._disableNative();
        }
      }
    }

    if (this.store.has(key)) this.store.delete(key);
    this.store.set(key, { value, expiresAt: timestamp + ttl });
    while (this.store.size > this.max) {
      const oldest = this.store.keys().next().value;
      this.store.delete(oldest);
    }
  }

  invalidate(key) {
    if (this.nativeManager) {
      if (typeof key !== "string") {
        this._disableNative();
      } else {
        try {
          const removed = this.nativeManager.invalidate(key);
          const jsRemoved = this.store.delete(key);
          return removed || jsRemoved;
        } catch {
          this._disableNative();
        }
      }
    }
    return this.store.delete(key);
  }

  delete(key) {
    return this.invalidate(key);
  }

  async remember(key, fn, ttl = this.ttl) {
    const cached = this.get(key);
    if (cached !== undefined) return cached;
    if (this.inFlight.has(key)) return this.inFlight.get(key);
    const pending = Promise.resolve().then(fn).then((value) => {
      this.set(key, value, ttl);
      return value;
    }).finally(() => {
      if (this.inFlight.get(key) === pending) this.inFlight.delete(key);
    });
    this.inFlight.set(key, pending);
    return pending;
  }

  clear() {
    if (this.nativeManager) {
      try {
        this.nativeManager.clear();
      } catch {
        this._disableNative();
      }
    }
    this.store.clear();
    this.inFlight.clear();
  }

  stats() {
    if (this.nativeManager) {
      try {
        const nativeStats = JSON.parse(this.nativeManager.stats());
        return {
          size: nativeStats.size,
          max: this.max,
          ttl: this.ttl,
          hits: nativeStats.hits,
          misses: nativeStats.misses,
          hitRate: nativeStats.hitRate
        };
      } catch {
        this._disableNative();
      }
    }

    const total = this.hits + this.misses;
    return {
      size: this.store.size,
      max: this.max,
      ttl: this.ttl,
      hits: this.hits,
      misses: this.misses,
      hitRate: total > 0 ? (this.hits / total).toFixed(2) : "0"
    };
  }

  pruneExpired(now = Date.now()) {
    const timestamp = Number.isFinite(Number(now)) ? Number(now) : Date.now();
    if (this.nativeManager) {
      try {
        const removedKeys = this.nativeManager.pruneExpired(timestamp);
        for (const key of removedKeys) this.store.delete(key);
        this.lastPruned = timestamp;
        return removedKeys.length;
      } catch {
        this._disableNative();
      }
    }

    let removed = 0;
    for (const [key, entry] of this.store) {
      if (entry.expiresAt <= timestamp) {
        this.store.delete(key);
        removed++;
      }
    }
    this.lastPruned = timestamp;
    return removed;
  }
}

function createCache(options = {}) {
  return new LRUCache(options);
}

function getNativeDiagnostics() {
  const enabled = process.env.JT_RUST_LRU_CACHE !== "0";
  return {
    loaded: typeof NativeLruCacheManager === "function",
    enabled,
    active: enabled && typeof NativeLruCacheManager === "function"
  };
}

module.exports = { LRUCache, createCache, getNativeDiagnostics };
