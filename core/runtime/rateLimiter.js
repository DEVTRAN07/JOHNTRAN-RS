"use strict";

const nativeCore = require("../../native");
const NATIVE_PRUNE_ITERATOR = Object.freeze({ native: true });

function createNativeLimiter(windowMs, max, maxKeys) {
  const diagnostics = nativeCore.getRateLimiterDiagnostics?.() || {};
  if (!diagnostics.active || typeof nativeCore.NativeSlidingWindowLimiter !== "function") {
    throw new Error(
      "Rust sliding-window limiter is required: " +
      (diagnostics.loadError || "native domain-core addon is unavailable")
    );
  }
  try {
    return new nativeCore.NativeSlidingWindowLimiter(windowMs, max, maxKeys);
  } catch (error) {
    throw new Error("Could not initialize Rust sliding-window limiter: " +
      (error?.message || error));
  }
}

class SlidingWindowLimiter {
  constructor({ windowMs = 10000, max = 12, maxKeys = 20000 } = {}) {
    this.windowMs = Number(windowMs);
    this.max = Number(max);
    this.maxKeys = Number(maxKeys);
    if (![this.windowMs, this.max, this.maxKeys].every(Number.isFinite) ||
        this.windowMs <= 0 || this.max <= 0 || this.maxKeys <= 0) {
      throw new RangeError("rate limiter window, max and maxKeys must be positive finite numbers");
    }
    // The Rust manager exclusively owns timestamp arrays, cursors, pruning and
    // capacity eviction. JS retains no shadow Map or alternate limiter.
    this._native = createNativeLimiter(this.windowMs, this.max, this.maxKeys);
  }

  get entries() {
    const snapshot = this._native.snapshot();
    return new Map((snapshot.entries || []).map(entry => [
      entry.key,
      {
        timestamps: Array.isArray(entry.timestamps) ? entry.timestamps.slice() : [],
        cursor: Number(entry.cursor) || 0,
        touchedAt: entry.touchedAt ?? entry.touched_at
      }
    ]));
  }

  get operations() {
    return Number(this._native.operations) || 0;
  }

  get pruneIterator() {
    return (this._native.hasPruneCursor ?? this._native.has_prune_cursor) ? NATIVE_PRUNE_ITERATOR : null;
  }

  allow(key, now = Date.now()) {
    if (key === undefined || key === null || key === "") return false;
    const timestamp = Number(now);
    if (!Number.isFinite(timestamp) || timestamp < 0) {
      throw new TypeError("rate limiter timestamp must be a finite non-negative number");
    }
    return Boolean(this._native.allow(String(key), timestamp));
  }

  prune(now = Date.now(), force = false) {
    const timestamp = Number(now);
    if (!Number.isFinite(timestamp) || timestamp < 0) {
      throw new TypeError("rate limiter prune timestamp must be a finite non-negative number");
    }
    this._native.prune(timestamp, Boolean(force));
  }

  clear() {
    this._native.clear();
  }
}

const commandLimiter = new SlidingWindowLimiter({ windowMs: 10000, max: 12 });

module.exports = {
  SlidingWindowLimiter,
  commandLimiter,
  getNativeDiagnostics: nativeCore.getRateLimiterDiagnostics
};
