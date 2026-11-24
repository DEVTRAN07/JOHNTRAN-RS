"use strict";

const nativeCore = require("../../../native");

const queues = new Map();
const jobs = new Map();
let nextTaskId = 0;
let nativeScheduler = null;
let nativeLastError = null;

try {
  if (typeof nativeCore.NativeThreadQueueScheduler === "function") {
    nativeScheduler = new nativeCore.NativeThreadQueueScheduler();
  }
} catch (error) {
  nativeLastError = String(error?.message || error);
}

function parseSchedulerResult(raw, operation) {
  let result;
  try {
    result = JSON.parse(raw);
  } catch {
    throw new Error("Rust thread queue returned invalid JSON during " + operation);
  }
  if (!result || typeof result !== "object" || Array.isArray(result)) {
    throw new Error("Rust thread queue returned an invalid result during " + operation);
  }
  return result;
}

function removePending(lane, taskId) {
  const index = lane.pending.indexOf(taskId);
  if (index >= 0) lane.pending.splice(index, 1);
}

function removeAbortListener(entry) {
  if (!entry?.signal || !entry.onAbort) return;
  try {
    entry.signal.removeEventListener("abort", entry.onAbort);
  } catch {}
  entry.signal = null;
  entry.onAbort = null;
}

function makeAbortError(reason) {
  const message = reason instanceof Error
    ? reason.message
    : reason == null
      ? "Tác vụ đã được hủy."
      : String(reason);
  const error = new Error(message);
  error.name = "AbortError";
  return error;
}

function drainFallback(threadId) {
  const lane = queues.get(threadId);
  if (!lane || lane.active) return;
  const taskId = lane.pending[0];
  if (!taskId) {
    queues.delete(threadId);
    return;
  }
  lane.active = true;
  executeTask(taskId);
}

function disableNativeScheduler(error, deferThreadId = null) {
  nativeLastError = String(error?.stack || error?.message || error || "Rust thread queue failed");
  nativeScheduler = null;
  for (const [threadId, lane] of queues) {
    // Let the current completion path restart its own lane exactly once.
    if (threadId !== deferThreadId && !lane.active) drainFallback(threadId);
  }
}

function completeTask(taskId, entry, succeeded, value) {
  entry.status = "settled";
  removeAbortListener(entry);
  jobs.delete(taskId);

  const lane = queues.get(entry.threadId);
  if (lane) removePending(lane, taskId);

  let nativeAdvanced = false;
  if (nativeScheduler) {
    try {
      const result = parseSchedulerResult(nativeScheduler.finish(taskId), "finish");
      if (result.ok !== true) {
        throw new Error("Rust thread queue could not finish task: " + String(result.reason || "unknown"));
      }

      if (result.started) {
        if (lane) lane.active = true;
        executeTask(String(result.started));
      } else if (lane) {
        lane.active = false;
        if (lane.pending.length === 0) queues.delete(entry.threadId);
      }
      nativeAdvanced = true;
    } catch (error) {
      disableNativeScheduler(error, entry.threadId);
    }
  }

  if (!nativeAdvanced && lane) {
    lane.active = false;
    drainFallback(entry.threadId);
  }

  // Resolve only after Rust has advanced/closed the lane. Callers observing
  // Promise settlement can rely on the queue state already being consistent.
  if (succeeded) entry.resolve(value);
  else entry.reject(value);
}

function executeTask(taskId) {
  const entry = jobs.get(taskId);
  if (!entry) {
    // A stale/missing callback mirror must not leave a Rust-active lane stuck.
    // Find the affected lane, disable native scheduling and resume from the
    // JavaScript callback queue rather than dropping the remaining operations.
    for (const [threadId, lane] of queues) {
      if (!lane.pending.includes(taskId)) continue;
      removePending(lane, taskId);
      lane.active = false;
      disableNativeScheduler(new Error("Rust thread queue selected a missing task callback"));
      drainFallback(threadId);
      return;
    }
    disableNativeScheduler(new Error("Rust thread queue selected an unknown task id"));
    return;
  }

  entry.status = "running";
  Promise.resolve()
    .then(() => entry.operation())
    .then(
      value => completeTask(taskId, entry, true, value),
      error => completeTask(taskId, entry, false, error)
    );
}

function cancelTask(taskId, reason) {
  const entry = jobs.get(taskId);
  if (!entry || entry.status !== "queued") return false;

  const lane = queues.get(entry.threadId);
  if (!lane) return false;
  const pendingIndex = lane.pending.indexOf(taskId);
  if (pendingIndex < 0) return false;

  if (nativeScheduler) {
    try {
      const result = parseSchedulerResult(nativeScheduler.cancel(taskId), "cancel");
      if (result.ok === true && result.canceled === true) {
        // Rust confirmed the state transition; mirror it below.
      } else if (result.reason === "task-running") {
        return false;
      } else {
        throw new Error("Rust thread queue could not cancel task: " + String(result.reason || "unknown"));
      }
    } catch (error) {
      // An old addon or a broken bridge is isolated; the JS fallback keeps FIFO intact.
      disableNativeScheduler(error, entry.threadId);
    }
  }

  const index = lane.pending.indexOf(taskId);
  if (index < 0) return false;
  // The first item is the running callback whenever the lane is active.
  if (lane.active && index === 0) return false;
  lane.pending.splice(index, 1);

  entry.status = "settled";
  removeAbortListener(entry);
  jobs.delete(taskId);
  if (!lane.active && lane.pending.length === 0) {
    queues.delete(entry.threadId);
  } else if (!lane.active) {
    drainFallback(entry.threadId);
  }
  entry.reject(makeAbortError(reason));
  return true;
}

function runThreadQueue(threadId, operation, options = {}) {
  const key = String(threadId || "");
  if (!key || typeof operation !== "function") {
    return Promise.reject(new TypeError("runThreadQueue requires threadId and operation"));
  }

  const signal = options && typeof options === "object" ? options.signal : null;
  if (signal != null && (
    typeof signal.aborted !== "boolean" ||
    typeof signal.addEventListener !== "function" ||
    typeof signal.removeEventListener !== "function"
  )) {
    return Promise.reject(new TypeError("runThreadQueue signal must be an AbortSignal"));
  }
  if (signal?.aborted) return Promise.reject(makeAbortError(signal.reason));

  const taskId = String(++nextTaskId);
  const lane = queues.get(key) || { active: false, pending: [] };
  lane.pending.push(taskId);
  queues.set(key, lane);

  const promise = new Promise((resolve, reject) => {
    jobs.set(taskId, {
      threadId: key,
      operation,
      resolve,
      reject,
      status: "queued",
      signal: null,
      onAbort: null
    });
  });
  const entry = jobs.get(taskId);
  promise.cancel = reason => cancelTask(taskId, reason);

  const attachAbortSignal = () => {
    if (!signal || !jobs.has(taskId)) return;
    entry.signal = signal;
    entry.onAbort = () => cancelTask(taskId, signal.reason);
    try {
      signal.addEventListener("abort", entry.onAbort, { once: true });
      if (signal.aborted) entry.onAbort();
    } catch {
      removeAbortListener(entry);
    }
  };

  if (nativeScheduler) {
    try {
      const result = parseSchedulerResult(nativeScheduler.enqueue(key, taskId), "enqueue");
      if (result.accepted !== true) {
        throw new Error("Rust thread queue rejected task: " + String(result.reason || "unknown"));
      }
      if (result.started === true) {
        lane.active = true;
        executeTask(taskId);
      }
      attachAbortSignal();
      return promise;
    } catch (error) {
      disableNativeScheduler(error);
    }
  }

  drainFallback(key);
  attachAbortSignal();
  return promise;
}

function getNativeDiagnostics() {
  return {
    loaded: typeof nativeCore.NativeThreadQueueScheduler === "function",
    active: nativeScheduler !== null,
    cancelSupported: nativeScheduler !== null && typeof nativeScheduler.cancel === "function",
    queuedThreads: queues.size,
    queuedTasks: [...queues.values()].reduce((sum, lane) => sum + lane.pending.length, 0),
    lastError: nativeLastError
  };
}

module.exports = { runThreadQueue, queues, getNativeDiagnostics };
