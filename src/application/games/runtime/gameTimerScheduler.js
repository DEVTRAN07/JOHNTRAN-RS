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

  function scheduleMany(items) {
    if (!Array.isArray(items)) return false;
    if (items.length === 0) return true;
    const normalized = [];
    const seen = new Set();
    for (const item of items) {
      const key = String(item?.key ?? "");
      const deadlineAt = Number(item?.deadlineAt);
      if (!key.trim() || !Number.isSafeInteger(deadlineAt) || deadlineAt < 0 ||
          typeof item?.callback !== "function" || seen.has(key)) return false;
      seen.add(key);
      normalized.push({ key, deadlineAt, callback: item.callback });
    }

    let generations = null;
    if (nativeScheduler) {
      try {
        if (typeof nativeScheduler.scheduleBatch === "function") {
          const rows = JSON.parse(String(nativeScheduler.scheduleBatch(JSON.stringify(
            normalized.map(item => ({ key: item.key, deadlineAt: item.deadlineAt }))
          ))));
          if (!Array.isArray(rows) || rows.length !== normalized.length) {
            throw new Error("Rust game timer returned an invalid schedule batch");
          }
          generations = rows.map((row, index) => {
            const generation = Number(row?.generation);
            if (row?.key !== normalized[index].key ||
                !Number.isSafeInteger(generation) || generation <= 0) {
              throw new Error("Rust game timer returned an invalid batch generation");
            }
            return generation;
          });
        } else {
          generations = normalized.map(item => Number(nativeScheduler.schedule(item.key, item.deadlineAt)));
          if (generations.some(value => !Number.isSafeInteger(value) || value <= 0)) {
            throw new Error("Rust game timer returned an invalid generation");
          }
        }
      } catch (error) {
        reportError(error);
        disableNativeScheduler();
        generations = null;
      }
    }
    if (!generations) generations = normalized.map(() => fallbackGeneration++);

    const added = [];
    for (let index = 0; index < normalized.length; index++) {
      const item = normalized[index];
      const previous = entries.get(item.key);
      if (previous) markHandleCleared(previous);
      const entry = {
        key: item.key,
        deadlineAt: item.deadlineAt,
        generation: generations[index],
        callback: item.callback,
        handle: null
      };
      entry.handle = createCompatibilityHandle(entry);
      entries.set(item.key, entry);
      handles.set(item.key, entry.handle);
      added.push(entry);
    }

    if (!armNext()) {
      for (const entry of added) {
        if (entries.get(entry.key) === entry) {
          entries.delete(entry.key);
          markHandleCleared(entry);
        }
      }
      if (nativeScheduler) {
        try {
          if (typeof nativeScheduler.cancelBatch === "function") {
            nativeScheduler.cancelBatch(JSON.stringify(added.map(entry => entry.key)));
          } else {
            for (const entry of added) nativeScheduler.cancel(entry.key);
          }
        } catch {
          disableNativeScheduler();
        }
      }
      armNext();
      return false;
    }
    return true;
  }

  function schedule(key, deadlineAt, callback) {
    return scheduleMany([{ key, deadlineAt, callback }]);
  }

  function cancelMany(keys) {
    if (!Array.isArray(keys)) return 0;
    const normalized = [...new Set(keys.map(key => String(key ?? "")))];
    if (normalized.length === 0) return 0;
    let nativeRemoved = 0;
    if (nativeScheduler) {
      try {
        if (typeof nativeScheduler.cancelBatch === "function") {
          nativeRemoved = Number(nativeScheduler.cancelBatch(JSON.stringify(normalized)));
          if (!Number.isSafeInteger(nativeRemoved) || nativeRemoved < 0) {
            throw new Error("Rust game timer returned an invalid cancellation count");
          }
        } else {
          for (const key of normalized) {
            if (nativeScheduler.cancel(key)) nativeRemoved++;
          }
        }
      } catch (error) {
        reportError(error);
        disableNativeScheduler();
        nativeRemoved = 0;
      }
    }

    let removed = 0;
    for (const key of normalized) {
      const entry = entries.get(key);
      if (!entry) {
        handles.delete(key);
        continue;
      }
      entries.delete(key);
      markHandleCleared(entry);
      removed++;
    }
    if (removed > 0 || nativeRemoved > 0) armNext();
    return Math.max(removed, nativeRemoved);
  }

  function cancel(key) {
    return cancelMany([key]) > 0;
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
    scheduleMany,
    cancel,
    cancelMany,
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

  function scheduleMany(items) {
    if (!Array.isArray(items)) return false;
    if (items.length === 0) return true;
    const normalized = [];
    const seen = new Set();
    for (const item of items) {
      const localKey = String(item?.key ?? "");
      const deadlineAt = Number(item?.deadlineAt);
      if (!localKey.trim() || !Number.isSafeInteger(deadlineAt) || deadlineAt < 0 ||
          typeof item?.callback !== "function" || seen.has(localKey)) return false;
      seen.add(localKey);
      normalized.push({ localKey, globalKey: namespacedKey(localKey), deadlineAt, callback: item.callback });
    }
    const accepted = shared.scheduleMany(normalized.map(item => ({
      key: item.globalKey,
      deadlineAt: item.deadlineAt,
      callback: metadata => {
        timers.delete(item.localKey);
        return item.callback({ ...metadata, key: item.localKey });
      }
    })));
    if (!accepted) return false;
    for (const item of normalized) {
      const handle = shared.timers.get(item.globalKey);
      if (handle) timers.set(item.localKey, handle);
    }
    return true;
  }

  function schedule(key, deadlineAt, callback) {
    return scheduleMany([{ key, deadlineAt, callback }]);
  }

  function cancelMany(keys) {
    if (!Array.isArray(keys)) return 0;
    const localKeys = [...new Set(keys.map(key => String(key ?? "")))];
    if (localKeys.length === 0) return 0;
    const removed = shared.cancelMany(localKeys.map(namespacedKey));
    for (const key of localKeys) timers.delete(key);
    return removed;
  }

  function cancel(key) {
    return cancelMany([key]) > 0;
  }

  function clear() {
    return cancelMany([...timers.keys()]);
  }

  return {
    schedule,
    scheduleMany,
    cancel,
    cancelMany,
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

function enableRustGameTimerRuntime(environment = process.env) {
  if (!environment || environment.JT_RUST_GAME_TIMERS === "0") return false;
  const configured = environment.JT_RUST_GAME_TIMER_RUNTIME;
  if (configured == null || configured === "") {
    environment.JT_RUST_GAME_TIMER_RUNTIME = "1";
  }
  return environment.JT_RUST_GAME_TIMER_RUNTIME === "1";
}

module.exports = {
  createGameTimerScheduler,
  createSharedGameTimerScheduler,
  shutdownSharedGameTimerScheduler,
  enableRustGameTimerRuntime
};
