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

  Promise.resolve()
    .then(() => entry.operation())
    .then(entry.resolve, entry.reject)
    .finally(() => {
      jobs.delete(taskId);
      const lane = queues.get(entry.threadId);
      if (!lane) return;
      removePending(lane, taskId);

      if (nativeScheduler) {
        try {
          const result = parseSchedulerResult(nativeScheduler.finish(taskId), "finish");
          if (result.ok !== true) {
            throw new Error("Rust thread queue could not finish task: " + String(result.reason || "unknown"));
          }
          if (result.started) {
            executeTask(String(result.started));
            return;
          }
          lane.active = false;
          if (lane.pending.length === 0) queues.delete(entry.threadId);
          return;
        } catch (error) {
          disableNativeScheduler(error, entry.threadId);
        }
      }

      lane.active = false;
      drainFallback(entry.threadId);
    });
}

function runThreadQueue(threadId, operation) {
  const key = String(threadId || "");
  if (!key || typeof operation !== "function") {
    return Promise.reject(new TypeError("runThreadQueue requires threadId and operation"));
  }

  const taskId = String(++nextTaskId);
  const lane = queues.get(key) || { active: false, pending: [] };
  lane.pending.push(taskId);
  queues.set(key, lane);

  const promise = new Promise((resolve, reject) => {
    jobs.set(taskId, { threadId: key, operation, resolve, reject });
  });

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
      return promise;
    } catch (error) {
      disableNativeScheduler(error);
    }
  }

  drainFallback(key);
  return promise;
}

function getNativeDiagnostics() {
  return {
    loaded: typeof nativeCore.NativeThreadQueueScheduler === "function",
    active: nativeScheduler !== null,
    queuedThreads: queues.size,
    queuedTasks: [...queues.values()].reduce((sum, lane) => sum + lane.pending.length, 0),
    lastError: nativeLastError
  };
}

module.exports = { runThreadQueue, queues, getNativeDiagnostics };
