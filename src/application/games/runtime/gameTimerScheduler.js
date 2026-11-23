"use strict";

const MAX_NODE_TIMEOUT_MS = 2_147_483_647;

function createGameTimerScheduler(nativeCore = {}, options = {}) {
  const now = typeof options.now === "function" ? options.now : () => Date.now();
  const setTimer = options.setTimeout || ((callback, delay) => global.setTimeout(callback, delay));
  const clearTimerHandle = options.clearTimeout || (handle => global.clearTimeout(handle));
  const onError = typeof options.onError === "function" ? options.onError : () => {};

  const entries = new Map();
  // Compatibility handles are virtual per game key. Only one real Node timer
  // wakes the complete Rust registry, regardless of how many games are active.
  const handles = new Map();
  let fallbackGeneration = 1;
  let nativeScheduler = null;
  let rustWakeLoopActive = false;
  let wakeHandle = null;
  let wakeToken = null;

  if (process.env.JT_RUST_GAME_TIMERS !== "0" &&
      typeof nativeCore.NativeGameTimerScheduler === "function") {
    try {
      nativeScheduler = new nativeCore.NativeGameTimerScheduler();
    } catch {
      nativeScheduler = null;
    }
  }

  function reportError(error) {
    try { onError(error); } catch {}
  }

  function clearWake() {
    if (wakeHandle) {
      try { clearTimerHandle(wakeHandle); } catch {}
    }
    wakeHandle = null;
    wakeToken = null;
  }

  function invoke(entry, generation) {
    try {
      Promise.resolve(entry.callback({
        key: entry.key,
        deadlineAt: entry.deadlineAt,
        generation
      })).catch(reportError);
    } catch (error) {
      reportError(error);
    }
  }

  function markHandleCleared(entry) {
    if (!entry?.handle) return;
    entry.handle.cleared = true;
    handles.delete(entry.key);
  }

  function disableNativeScheduler() {
    if (!nativeScheduler) return;
    try { nativeScheduler.stopWakeLoop?.(); } catch {}
    try { nativeScheduler.clear(); } catch {}
    rustWakeLoopActive = false;
    nativeScheduler = null;
  }

  function handleRustWake(payload) {
    if (!rustWakeLoopActive || !nativeScheduler) return;
    try {
      const due = JSON.parse(String(payload || "[]"));
      if (!Array.isArray(due)) throw new Error("Rust game timer returned a non-array due list");
      dispatchDue(due);
    } catch (error) {
      reportError(error);
      disableNativeScheduler();
      armNext();
    }
  }

  function fallbackNextDelay(nowValue) {
    let nextDeadline = Infinity;
    for (const entry of entries.values()) {
      if (entry.deadlineAt < nextDeadline) nextDeadline = entry.deadlineAt;
    }
    return Number.isFinite(nextDeadline) ? nextDeadline - nowValue : -1;
  }

  function fallbackDue(nowValue) {
    return [...entries.values()]
      .filter(entry => entry.deadlineAt <= nowValue)
      .sort((left, right) =>
        left.deadlineAt - right.deadlineAt ||
        left.generation - right.generation ||
        (left.key < right.key ? -1 : left.key > right.key ? 1 : 0)
      )
      .map(entry => ({
        key: entry.key,
        deadlineAt: entry.deadlineAt,
        generation: entry.generation
      }));
  }

  function dispatchDue(items) {
    const ready = [];
    for (const item of items) {
      const key = String(item?.key ?? "");
      const generation = Number(item?.generation);
      const entry = entries.get(key);
      if (!entry || entry.generation !== generation) continue;

      entries.delete(key);
      markHandleCleared(entry);
      ready.push({ entry, generation });
    }

    // Do not run user callbacks until all due tickets have been removed from
    // the JS mirror. One callback may schedule a new deadline during dispatch.
    for (const item of ready) invoke(item.entry, item.generation);
  }

  function nextDelay(nowValue) {
    if (nativeScheduler) {
      try {
        const delay = Number(nativeScheduler.nextDelay(nowValue));
        if (Number.isFinite(delay) && delay >= 0) return delay;
        if (delay === -1 && entries.size === 0) return -1;
        // Rust lost or rejected an active ticket. Keep callbacks safe by
        // falling back to the JavaScript mirror rather than dropping a game.
        disableNativeScheduler();
      } catch {
        disableNativeScheduler();
      }
    }
    return fallbackNextDelay(nowValue);
  }

  function armNext() {
    clearWake();
    if (!entries.size) return true;
    if (rustWakeLoopActive) return true;

    const currentTime = Number(now());
    const delayValue = nextDelay(currentTime);
    if (!Number.isFinite(delayValue) || delayValue < 0) {
      reportError(new Error("No valid next deadline for active game timers"));
      return false;
    }

    const delay = Math.min(MAX_NODE_TIMEOUT_MS, Math.max(0, delayValue));
    const token = {};
    wakeToken = token;
    try {
      wakeHandle = setTimer(() => wake(token), delay);
      wakeHandle?.unref?.();
      return true;
    } catch (error) {
      wakeHandle = null;
      wakeToken = null;
      reportError(error);
      return false;
    }
  }

  function wake(token) {
    // A cleared/older Node wakeup must never consume the current deadline set.
    if (token !== wakeToken) return;
    wakeHandle = null;
    wakeToken = null;

    const currentTime = Number(now());
    if (nativeScheduler) {
      let due;
      try {
        due = JSON.parse(nativeScheduler.takeDue(currentTime));
        if (!Array.isArray(due)) throw new Error("Rust game timer returned a non-array due list");
      } catch {
        disableNativeScheduler();
        due = fallbackDue(currentTime);
      }
      dispatchDue(due);
    } else {
      dispatchDue(fallbackDue(currentTime));
    }

    armNext();
  }

  function createCompatibilityHandle(entry) {
    return {
      key: entry.key,
      generation: entry.generation,
      delay: Math.max(0, entry.deadlineAt - Number(now())),
      cleared: false,
      unref() { return this; },
      // Kept for deterministic adapter tests and older integrations that used
      // timer.callback(); the token check still rejects stale generations.
      callback() {
        if (entries.get(entry.key) !== entry) return;
        if (rustWakeLoopActive && nativeScheduler) {
          try {
            const due = JSON.parse(nativeScheduler.takeDue(Number(now())));
            dispatchDue(Array.isArray(due) ? due : []);
          } catch (error) {
            reportError(error);
            disableNativeScheduler();
            armNext();
          }
          return;
        }
        if (wakeToken) wake(wakeToken);
      }
    };
  }

  function schedule(key, deadlineAt, callback) {
    const normalizedKey = String(key ?? "");
    const deadline = Number(deadlineAt);
    if (!normalizedKey.trim() || !Number.isSafeInteger(deadline) ||
        deadline < 0 || typeof callback !== "function") return false;

    cancel(normalizedKey);
    let generation = 0;
    if (nativeScheduler) {
      try {
        generation = Number(nativeScheduler.schedule(normalizedKey, deadline)) || 0;
      } catch {
        disableNativeScheduler();
      }
    }
    if (!Number.isSafeInteger(generation) || generation <= 0) {
      generation = fallbackGeneration++;
    }

    const entry = {
      key: normalizedKey,
      deadlineAt: deadline,
      generation,
      callback,
      handle: null
    };
    entry.handle = createCompatibilityHandle(entry);
    entries.set(normalizedKey, entry);
    handles.set(normalizedKey, entry.handle);

    if (!armNext()) {
      entries.delete(normalizedKey);
      markHandleCleared(entry);
      if (nativeScheduler) {
        try { nativeScheduler.cancel(normalizedKey); } catch { disableNativeScheduler(); }
      }
      armNext();
      return false;
    }
    return true;
  }

  function cancel(key) {
    const normalizedKey = String(key ?? "");
    let nativeRemoved = false;
    if (nativeScheduler) {
      try {
        nativeRemoved = nativeScheduler.cancel(normalizedKey);
      } catch {
        disableNativeScheduler();
      }
    }

    const entry = entries.get(normalizedKey);
    if (entry) {
      entries.delete(normalizedKey);
      markHandleCleared(entry);
      armNext();
      return true;
    }
    handles.delete(normalizedKey);
    return nativeRemoved;
  }

  function clear() {
    if (nativeScheduler) {
      try { nativeScheduler.clear(); } catch { disableNativeScheduler(); }
    }
    for (const entry of entries.values()) markHandleCleared(entry);
    const removed = entries.size;
    entries.clear();
    handles.clear();
    clearWake();
    return removed;
  }

  const rustWakeRequested = options.rustWake === true ||
    process.env.JT_RUST_GAME_TIMER_RUNTIME === "1";
  if (nativeScheduler && rustWakeRequested &&
      typeof nativeScheduler.startWakeLoop === "function") {
    try {
      rustWakeLoopActive = nativeScheduler.startWakeLoop(handleRustWake) === true;
    } catch (error) {
      reportError(error);
      rustWakeLoopActive = false;
    }
  }

  function shutdown() {
    const removed = clear();
    if (nativeScheduler) {
      try { nativeScheduler.stopWakeLoop?.(); } catch {}
    }
    rustWakeLoopActive = false;
    return removed;
  }

  function stats() {
    return {
      native: Boolean(nativeScheduler),
      active: entries.size,
      armed: rustWakeLoopActive ? (entries.size ? 1 : 0) : wakeHandle ? 1 : 0,
      wakeBackend: rustWakeLoopActive ? "rust" : "node"
    };
  }

  return {
    schedule,
    cancel,
    clear,
    shutdown,
    stats,
    get nativeEnabled() { return Boolean(nativeScheduler); },
    get rustWakeEnabled() { return rustWakeLoopActive; },
    timers: handles
  };
}

const sharedSchedulers = new WeakMap();

function createSharedGameTimerScheduler(namespace, nativeCore = {}, options = {}) {
  if (!nativeCore || (typeof nativeCore !== "object" && typeof nativeCore !== "function")) {
    throw new TypeError("nativeCore must be an object when creating a shared game timer scheduler");
  }

  const prefix = String(namespace || "").trim();
  if (!prefix) {
    throw new TypeError("game timer namespace cannot be empty");
  }

  let shared = sharedSchedulers.get(nativeCore);
  if (!shared) {
    shared = createGameTimerScheduler(nativeCore, options);
    sharedSchedulers.set(nativeCore, shared);
    process.once("exit", () => {
      try { shared.shutdown(); } catch {}
    });
  }

  const timers = new Map();

  function namespacedKey(key) {
    return prefix + ":" + String(key ?? "");
  }

  function schedule(key, deadlineAt, callback) {
    const localKey = String(key ?? "");
    const deadline = Number(deadlineAt);
    if (!localKey.trim() || !Number.isSafeInteger(deadline) ||
        deadline < 0 || typeof callback !== "function") return false;
    cancel(localKey);

    const globalKey = namespacedKey(localKey);
    const accepted = shared.schedule(globalKey, deadline, metadata => {
      timers.delete(localKey);
      return callback({ ...metadata, key: localKey });
    });
    if (accepted) {
      const handle = shared.timers.get(globalKey);
      if (handle) timers.set(localKey, handle);
    }
    return accepted;
  }

  function cancel(key) {
    const localKey = String(key ?? "");
    const removed = shared.cancel(namespacedKey(localKey));
    timers.delete(localKey);
    return removed;
  }

  function clear() {
    const keys = [...timers.keys()];
    let removed = 0;
    for (const key of keys) {
      if (shared.cancel(namespacedKey(key))) removed++;
    }
    timers.clear();
    return removed;
  }

  return {
    schedule,
    cancel,
    clear,
    // Clearing one service namespace must not stop the shared Rust worker.
    shutdown: clear,
    stats: () => shared.stats(),
    get nativeEnabled() { return shared.nativeEnabled; },
    get rustWakeEnabled() { return shared.rustWakeEnabled; },
    timers
  };
}

function shutdownSharedGameTimerScheduler(nativeCore) {
  const shared = sharedSchedulers.get(nativeCore);
  if (!shared) return false;
  shared.shutdown();
  sharedSchedulers.delete(nativeCore);
  return true;
}

module.exports = {
  createGameTimerScheduler,
  createSharedGameTimerScheduler,
  shutdownSharedGameTimerScheduler
};
