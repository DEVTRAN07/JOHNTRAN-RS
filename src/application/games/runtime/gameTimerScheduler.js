"use strict";

const MAX_NODE_TIMEOUT_MS = 2_147_483_647;

function createGameTimerScheduler(nativeCore = {}, options = {}) {
  const Scheduler = nativeCore?.NativeGameTimerScheduler;
  if (typeof Scheduler !== "function") {
    throw new Error("Rust game timer scheduler is required; JavaScript timer fallback is disabled");
  }

  const now = typeof options.now === "function" ? options.now : () => Date.now();
  const setTimer = options.setTimeout || ((callback, delay) => global.setTimeout(callback, delay));
  const clearTimerHandle = options.clearTimeout || (handle => global.clearTimeout(handle));
  const onError = typeof options.onError === "function" ? options.onError : () => {};

  // Rust is the only deadline/generation/ready-queue owner. These maps only
  // retain JS callback references and compatibility handles for callers.
  const entries = new Map();
  const handles = new Map();
  let nativeScheduler;
  let rustWakeLoopActive = false;
  let wakeHandle = null;
  let wakeToken = null;
  let closed = false;

  try {
    nativeScheduler = new Scheduler();
  } catch (error) {
    throw new Error("Could not create required Rust game timer scheduler: " +
      (error?.message || error));
  }

  for (const method of ["scheduleBatch", "cancelBatch", "nextDelay", "takeDue", "clear"]) {
    if (typeof nativeScheduler[method] !== "function") {
      throw new Error("Rust game timer scheduler is missing required method: " + method);
    }
  }

  function reportError(error) {
    try { onError(error); } catch {}
  }

  function clearWake() {
    if (wakeHandle) {
      try { clearTimerHandle(wakeHandle); } catch (error) { reportError(error); }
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

  function dispatchDue(items) {
    if (!Array.isArray(items)) {
      throw new TypeError("Rust game timer returned a non-array due list");
    }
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

    // Remove every due callback reference before invoking user code. A callback
    // may synchronously schedule a replacement deadline for the same game.
    for (const item of ready) invoke(item.entry, item.generation);
  }

  function takeDue(nowValue) {
    const dueJson = nativeScheduler.takeDue(Number(nowValue));
    let due;
    try { due = JSON.parse(String(dueJson)); }
    catch (error) {
      throw new Error("Could not decode Rust game timer due queue: " + error.message);
    }
    dispatchDue(due);
    return due.length;
  }

  function nextDelay(nowValue) {
    const delay = Number(nativeScheduler.nextDelay(Number(nowValue)));
    if (!Number.isFinite(delay) || delay < -1) {
      throw new Error("Rust game timer returned an invalid next delay");
    }
    if (delay === -1 && entries.size > 0) {
      throw new Error("Rust game timer lost an active deadline; refusing JavaScript fallback");
    }
    return delay;
  }

  function armNext() {
    clearWake();
    if (closed || !entries.size || rustWakeLoopActive) return true;

    let delayValue;
    try {
      delayValue = nextDelay(now());
    } catch (error) {
      reportError(error);
      return false;
    }
    if (delayValue < 0) return true;

    const delay = Math.min(MAX_NODE_TIMEOUT_MS, Math.max(0, delayValue));
    const token = {};
    wakeToken = token;
    try {
      // This single Node timer only wakes the event loop so Rust can release
      // due tickets. It never calculates or owns deadlines.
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
    if (token !== wakeToken || closed) return;
    wakeHandle = null;
    wakeToken = null;

    try {
      takeDue(now());
    } catch (error) {
      // Do not evaluate deadlines in JavaScript after a Rust failure.
      reportError(error);
      return;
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
      // Older integrations and deterministic tests may call this handle
      // directly. It still asks Rust to consume due tickets.
      callback() {
        if (closed || entries.get(entry.key) !== entry) return;
        clearWake();
        try {
          takeDue(now());
          armNext();
        } catch (error) {
          reportError(error);
        }
      }
    };
  }

  function scheduleMany(items) {
    if (closed || !Array.isArray(items)) return false;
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

    // scheduleBatch is atomic in Rust: duplicate keys or invalid input cannot
    // partially replace tickets that are already active.
    let rows;
    try {
      rows = JSON.parse(String(nativeScheduler.scheduleBatch(JSON.stringify(
        normalized.map(item => ({ key: item.key, deadlineAt: item.deadlineAt }))
      ))));
    } catch (error) {
      reportError(new Error("Rust game timer rejected schedule batch: " + (error?.message || error)));
      return false;
    }
    if (!Array.isArray(rows) || rows.length !== normalized.length) {
      reportError(new Error("Rust game timer returned an invalid schedule batch"));
      return false;
    }

    const generations = rows.map((row, index) => {
      const generation = Number(row?.generation);
      if (row?.key !== normalized[index].key ||
          !Number.isSafeInteger(generation) || generation <= 0) {
        throw new Error("Rust game timer returned an invalid batch generation");
      }
      return generation;
    });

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
      try {
        nativeScheduler.cancelBatch(JSON.stringify(added.map(entry => entry.key)));
      } catch (error) {
        reportError(error);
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
    if (closed || !Array.isArray(keys)) return 0;
    const normalized = [...new Set(keys.map(key => String(key ?? "")))];
    if (normalized.length === 0) return 0;

    let nativeRemoved;
    try {
      nativeRemoved = Number(nativeScheduler.cancelBatch(JSON.stringify(normalized)));
    } catch (error) {
      reportError(new Error("Rust game timer rejected cancellation batch: " + (error?.message || error)));
      return 0;
    }
    if (!Number.isSafeInteger(nativeRemoved) || nativeRemoved < 0) {
      reportError(new Error("Rust game timer returned an invalid cancellation count"));
      return 0;
    }

    for (const key of normalized) {
      const entry = entries.get(key);
      if (!entry) {
        handles.delete(key);
        continue;
      }
      entries.delete(key);
      markHandleCleared(entry);
    }
    if (nativeRemoved > 0 || entries.size === 0) armNext();
    return nativeRemoved;
  }

  function cancel(key) {
    return cancelMany([key]) > 0;
  }

  function clear() {
    if (closed) return 0;
    let nativeRemoved = 0;
    try {
      nativeRemoved = Number(nativeScheduler.clear());
      if (!Number.isSafeInteger(nativeRemoved) || nativeRemoved < 0) {
        throw new Error("Rust game timer returned an invalid clear count");
      }
    } catch (error) {
      reportError(error);
    }
    for (const entry of entries.values()) markHandleCleared(entry);
    const mirrored = entries.size;
    entries.clear();
    handles.clear();
    clearWake();
    return Math.max(nativeRemoved, mirrored);
  }

  const rustWakeRequested = options.rustWake === true ||
    process.env.JT_RUST_GAME_TIMER_RUNTIME === "1";
  if (rustWakeRequested) {
    if (typeof nativeScheduler.startWakeLoop !== "function") {
      throw new Error("Rust game timer scheduler is missing startWakeLoop");
    }
    try {
      rustWakeLoopActive = nativeScheduler.startWakeLoop(handleRustWake) === true;
      if (!rustWakeLoopActive) {
        throw new Error("Rust game timer wake worker did not start");
      }
    } catch (error) {
      reportError(error);
      // The Rust queue remains authoritative. Node's single wake timer may
      // still poll that Rust queue if the optional worker cannot start.
      rustWakeLoopActive = false;
    }
  }

  function handleRustWake(payload) {
    if (!rustWakeLoopActive || closed) return;
    try {
      const due = JSON.parse(String(payload || "[]"));
      dispatchDue(due);
    } catch (error) {
      reportError(error);
      try { nativeScheduler.stopWakeLoop?.(); } catch (stopError) { reportError(stopError); }
      rustWakeLoopActive = false;
      armNext();
      return;
    }
    if (entries.size === 0) clearWake();
  }

  function shutdown() {
    if (closed) return 0;
    const removed = clear();
    closed = true;
    if (rustWakeLoopActive) {
      try { nativeScheduler.stopWakeLoop?.(); } catch (error) { reportError(error); }
    }
    rustWakeLoopActive = false;
    return removed;
  }

  function stats() {
    return {
      native: true,
      active: entries.size,
      armed: rustWakeLoopActive ? (entries.size ? 1 : 0) : wakeHandle ? 1 : 0,
      wakeBackend: rustWakeLoopActive ? "rust" : "node-rust-queue"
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
    get nativeEnabled() { return true; },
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
  if (!environment || typeof environment !== "object") return false;
  // This variable only chooses the background wake backend. Rust owns timer
  // state regardless, so the old global JS-timer opt-out is forced off.
  environment.JT_RUST_GAME_TIMERS = "1";
  if (environment.JT_RUST_GAME_TIMER_RUNTIME == null ||
      environment.JT_RUST_GAME_TIMER_RUNTIME === "") {
    environment.JT_RUST_GAME_TIMER_RUNTIME = "1";
  }
  return true;
}

module.exports = {
  createGameTimerScheduler,
  createSharedGameTimerScheduler,
  shutdownSharedGameTimerScheduler,
  enableRustGameTimerRuntime
};
