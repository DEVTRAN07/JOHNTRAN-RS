"use strict";

const MAX_NODE_TIMEOUT_MS = 2_147_483_647;

function createGameTimerScheduler(nativeCore = {}, options = {}) {
  const now = typeof options.now === "function" ? options.now : () => Date.now();
  // Resolve globals when a timer is armed so tests/platform adapters may
  // replace the process timer functions after this module has loaded.
  const setTimer = options.setTimeout || ((callback, delay) => global.setTimeout(callback, delay));
  const clearTimerHandle = options.clearTimeout || (handle => global.clearTimeout(handle));
  const onError = typeof options.onError === "function" ? options.onError : () => {};

  const entries = new Map();
  const handles = new Map();
  let fallbackGeneration = 1;
  let nativeScheduler = null;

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

  function clearEntryHandle(entry) {
    if (!entry?.handle) return;
    try { clearTimerHandle(entry.handle); } catch {}
    entry.handle = null;
    handles.delete(entry.key);
  }

  function arm(entry) {
    const delay = Math.min(
      MAX_NODE_TIMEOUT_MS,
      Math.max(0, Number(entry.deadlineAt) - Number(now()))
    );
    const handle = setTimer(() => wake(entry), delay);
    entry.handle = handle;
    handles.set(entry.key, handle);
    handle?.unref?.();
    return handle;
  }

  function disableNativeScheduler() {
    if (!nativeScheduler) return;
    try { nativeScheduler.clear(); } catch {}
    nativeScheduler = null;
    for (const entry of entries.values()) clearEntryHandle(entry);
    for (const entry of entries.values()) arm(entry);
  }

  function dispatchDue(items) {
    for (const item of items) {
      const key = String(item?.key ?? "");
      const generation = Number(item?.generation);
      const entry = entries.get(key);
      if (!entry || entry.generation !== generation) continue;
      entries.delete(key);
      clearEntryHandle(entry);
      invoke(entry, generation);
    }
  }

  function wake(entry) {
    if (entries.get(entry.key) !== entry) return;
    entry.handle = null;
    handles.delete(entry.key);

    if (nativeScheduler) {
      let due;
      try {
        due = JSON.parse(nativeScheduler.takeDue(Number(now())));
        if (!Array.isArray(due)) throw new Error("Rust game timer returned a non-array due list");
      } catch {
        disableNativeScheduler();
        return;
      }
      dispatchDue(due);
      // OS timer precision is not authoritative. Re-arm early wakeups until
      // Rust confirms the absolute deadline has actually been reached.
      if (entries.get(entry.key) === entry) arm(entry);
      return;
    }

    if (Number(entry.deadlineAt) > Number(now())) {
      arm(entry);
      return;
    }
    entries.delete(entry.key);
    invoke(entry, entry.generation);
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
    entries.set(normalizedKey, entry);
    try {
      arm(entry);
      return true;
    } catch (error) {
      entries.delete(normalizedKey);
      handles.delete(normalizedKey);
      if (nativeScheduler) {
        try { nativeScheduler.cancel(normalizedKey); } catch { disableNativeScheduler(); }
      }
      reportError(error);
      return false;
    }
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
      clearEntryHandle(entry);
      return true;
    }
    handles.delete(normalizedKey);
    return nativeRemoved;
  }

  function clear() {
    if (nativeScheduler) {
      try { nativeScheduler.clear(); } catch { disableNativeScheduler(); }
    }
    for (const entry of entries.values()) clearEntryHandle(entry);
    const removed = entries.size;
    entries.clear();
    handles.clear();
    return removed;
  }

  function stats() {
    return { native: Boolean(nativeScheduler), active: entries.size, armed: handles.size };
  }

  return {
    schedule,
    cancel,
    clear,
    stats,
    get nativeEnabled() { return Boolean(nativeScheduler); },
    timers: handles
  };
}

module.exports = { createGameTimerScheduler };
