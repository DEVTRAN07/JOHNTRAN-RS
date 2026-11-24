"use strict";

// Bounded in-process queues. Retry backoff is delayed outside active worker
// slots, so a temporarily failing provider cannot block unrelated work.
const {
  getAvailableCpuCount,
  resolveHeavyMediaConcurrency,
  resolveGlobalJobConcurrency
} = require("./mediaResourceLimits");
const nativeCore = require("../native");
const AVAILABLE_CPUS = getAvailableCpuCount();
const DEFAULT_HEAVY_MEDIA_CONCURRENCY = resolveHeavyMediaConcurrency(AVAILABLE_CPUS);
// Legacy .env values may have been copied from older defaults (e.g. 4).
// Treat them as requested caps, never as permission to oversubscribe a small host.
const DOWNLOAD_CONCURRENCY = Math.min(
  positiveEnv("JT_DOWNLOAD_CONCURRENCY", DEFAULT_HEAVY_MEDIA_CONCURRENCY),
  DEFAULT_HEAVY_MEDIA_CONCURRENCY
);
const STICKER_CONCURRENCY = Math.min(
  positiveEnv("JT_STICKER_CONCURRENCY", DEFAULT_HEAVY_MEDIA_CONCURRENCY),
  DEFAULT_HEAVY_MEDIA_CONCURRENCY
);

const DEFAULT_LANES = {
  sticker: { concurrency: STICKER_CONCURRENCY, maxPending: 30, maxInFlight: 31 },
  image: { concurrency: 1, maxPending: 20, maxInFlight: 21 },
  gif: { concurrency: 1, maxPending: 12, maxInFlight: 13 },
  video: { concurrency: 1, maxPending: 8, maxInFlight: 9 },
  // Small/control-plane requests must not sit behind a large binary download.
  http: { concurrency: 3, maxPending: 48, maxInFlight: 51, controlPlane: true },
  asset: { concurrency: 2, maxPending: 32, maxInFlight: 34 },
  download: { concurrency: DOWNLOAD_CONCURRENCY, maxPending: 24, maxInFlight: DOWNLOAD_CONCURRENCY + 24 },
  // SoundCloud search/stream URL resolution are short metadata requests,
  // not binary media jobs. Keep them available while FFmpeg/downloads run.
  "music-search": { concurrency: 2, maxPending: 40, maxInFlight: 42, controlPlane: true },
  "music-resolve": { concurrency: 2, maxPending: 24, maxInFlight: 26, controlPlane: true },
  "music-audio": { concurrency: 1, maxPending: 12, maxInFlight: 13 },
  canvas: { concurrency: 1, maxPending: 16, maxInFlight: 17 },
  media: { concurrency: 1, maxPending: 20, maxInFlight: 21 }
};

// CPU-heavy built-in queues may be tuned downward per caller, but a caller
// must never bypass the host's safe lane ceiling (especially STK/FFmpeg).
const CPU_BOUNDED_LANES = new Set([
  "sticker", "image", "gif", "video", "download", "music-audio", "canvas", "media"
]);

const lanes = new Map();
const DEFAULT_GLOBAL_CONCURRENCY = resolveGlobalJobConcurrency(AVAILABLE_CPUS);
const GLOBAL_CONCURRENCY = Math.min(
  positiveEnv("JT_JOB_GLOBAL_CONCURRENCY", DEFAULT_GLOBAL_CONCURRENCY),
  DEFAULT_GLOBAL_CONCURRENCY
);
const GLOBAL_MAX_PENDING = positiveEnv("JT_JOB_GLOBAL_MAX_PENDING", 80);
const CONTROL_MAX_PENDING = positiveEnv("JT_JOB_CONTROL_MAX_PENDING", 48);
let globalActive = 0;
let controlActive = 0;
let globalPending = 0;
let controlPending = 0;
let sequence = 0;

const NativeJobQueueScheduler = nativeCore.NativeJobQueueScheduler;
const NativeJobRetryScheduler = nativeCore.NativeJobRetryScheduler;
const nativeQueueRequested = process.env.JT_RUST_JOB_QUEUE === "1";
let nativeQueueScheduler = null;
let nativeQueueLastError = null;
let nativeRetryTimerScheduler = null;
let nativeRetryTimerLastError = null;
let retryWakeTimer = null;
const retryTimerJobs = new Map();

if (nativeQueueRequested && typeof NativeJobQueueScheduler === "function") {
  try {
    nativeQueueScheduler = new NativeJobQueueScheduler(GLOBAL_CONCURRENCY, GLOBAL_MAX_PENDING, CONTROL_MAX_PENDING);
  } catch (error) {
    nativeQueueLastError = String(error?.stack || error?.message || error);
  }
}
if (nativeQueueScheduler && typeof NativeJobRetryScheduler === "function") {
  try {
    nativeRetryTimerScheduler = new NativeJobRetryScheduler();
  } catch (error) {
    nativeRetryTimerLastError = String(error?.stack || error?.message || error);
  }
}

function disableNativeQueueScheduler(error) {
  nativeQueueLastError = String(error?.stack || error?.message || error || "Rust job queue scheduler failed");
  nativeQueueScheduler = null;
}

function disableNativeRetryTimer(error) {
  if (!nativeRetryTimerScheduler) return;
  nativeRetryTimerLastError = String(error?.stack || error?.message || error || "Rust retry timer failed");
  if (retryWakeTimer) clearTimeout(retryWakeTimer);
  retryWakeTimer = null;
  nativeRetryTimerScheduler = null;

  // Transfer already admitted retries to ordinary timers on bridge failure.
  const pending = [...retryTimerJobs.values()];
  retryTimerJobs.clear();
  for (const entry of pending) {
    const remaining = Math.max(0, Number(entry.job.retryDeadlineAtMs || Date.now()) - Date.now());
    entry.job.retryTimer = setTimeout(() => {
      entry.job.retryTimer = null;
      entry.job.retryDeadlineAtMs = null;
      resumeRetryJob(entry.lane, entry.job);
    }, remaining);
  }
}

function getNativeDiagnostics() {
  return {
    loaded: typeof NativeJobQueueScheduler === "function",
    enabled: nativeQueueRequested,
    active: nativeQueueScheduler !== null,
    lastError: nativeQueueLastError,
    retryTimerLoaded: typeof NativeJobRetryScheduler === "function",
    retryTimerActive: nativeRetryTimerScheduler !== null,
    retryTimerPending: nativeRetryTimerScheduler ? nativeRetryTimerScheduler.len() : retryTimerJobs.size,
    retryTimerLastError: nativeRetryTimerLastError
  };
}

function callNativeScheduler(method, ...args) {
  if (!nativeQueueScheduler) return null;
  try {
    const result = JSON.parse(nativeQueueScheduler[method](...args));
    if (!result || !Array.isArray(result.started)) throw new Error("Rust scheduler returned an invalid result");
    return result;
  } catch (error) {
    disableNativeQueueScheduler(error);
    return null;
  }
}

function resumeRetryJob(lane, job) {
  if (!lane.retrying.has(job.id)) return;
  lane.retrying.delete(job.id);
  job.retryDeadlineAtMs = null;
  job.queuedAt = Date.now();
  insertByPriority(lane, job);

  if (nativeQueueScheduler) {
    const scheduled = callNativeScheduler("resumeRetry", String(job.id));
    if (scheduled) {
      startNativeJobs(scheduled.started);
      return;
    }
  }
  drainAll();
}

function rescheduleNativeRetryWakeup() {
  if (!nativeRetryTimerScheduler) return;
  if (retryWakeTimer) clearTimeout(retryWakeTimer);
  retryWakeTimer = null;

  try {
    const delay = nativeRetryTimerScheduler.nextDelay(Date.now());
    if (!Number.isFinite(delay) || delay < 0) return;
    // Transitional bridge only: Node keeps one event-loop handle alive;
    // Rust decides the deadline, generation, order and whether work is due.
    retryWakeTimer = setTimeout(() => {
      retryWakeTimer = null;
      if (!nativeRetryTimerScheduler) return;

      let due;
      try {
        due = JSON.parse(nativeRetryTimerScheduler.takeDue(Date.now()));
        if (!Array.isArray(due)) throw new Error("Rust retry timer returned an invalid due list");
      } catch (error) {
        disableNativeRetryTimer(error);
        return;
      }

      for (const item of due) {
        const id = String(item?.key ?? "");
        const entry = retryTimerJobs.get(id);
        if (!entry) continue;
        retryTimerJobs.delete(id);
        resumeRetryJob(entry.lane, entry.job);
      }
      rescheduleNativeRetryWakeup();
    }, Math.max(1, Math.ceil(delay)));
  } catch (error) {
    disableNativeRetryTimer(error);
  }
}


function startNativeJobs(entries) {
  for (const entry of Array.isArray(entries) ? entries : []) {
    const lane = lanes.get(String(entry?.lane || ""));
    const id = String(entry?.id ?? "");
    if (!lane || !id) {
      disableNativeQueueScheduler(new Error("Rust scheduler returned an unknown lane/job"));
      return;
    }
    const index = lane.pending.findIndex(job => String(job.id) === id);
    if (index < 0) {
      disableNativeQueueScheduler(new Error("Rust scheduler selected a job missing from the JS mirror"));
      return;
    }
    const job = lane.pending.splice(index, 1)[0];
    if (lane.controlPlane) controlPending = Math.max(0, controlPending - 1);
    else globalPending = Math.max(0, globalPending - 1);
    lane.active++;
    if (lane.controlPlane) controlActive++;
    else globalActive++;
    job.startedAt = Date.now();
    const waitMs = Math.max(0, job.startedAt - job.queuedAt);
    lane.waitCount++;
    lane.waitTotalMs += waitMs;
    lane.waitMaxMs = Math.max(lane.waitMaxMs, waitMs);
    lane.running.set(job.id, job);
    runJob(lane, job);
  }
}

function positiveEnv(name, fallback) {
  const number = Number(process.env[name]);
  return Number.isSafeInteger(number) && number > 0 ? number : fallback;
}
function positiveInt(value, fallback) {
  const number = Number(value);
  return Number.isFinite(number) && number > 0 ? Math.floor(number) : fallback;
}
function nonNegativeInt(value, fallback = 0) {
  const number = Number(value);
  return Number.isFinite(number) && number >= 0 ? Math.floor(number) : fallback;
}

function getLane(name, options = {}) {
  let lane = lanes.get(name);
  if (!lane) {
    const defaults = DEFAULT_LANES[name] || { concurrency: 1, maxPending: 20, maxInFlight: 21 };
    const requestedConcurrency = positiveInt(options.concurrency, defaults.concurrency);
    const concurrency = CPU_BOUNDED_LANES.has(name)
      ? Math.min(requestedConcurrency, defaults.concurrency)
      : requestedConcurrency;
    lane = {
      concurrency,
      maxPending: positiveInt(options.maxPending, defaults.maxPending),
      maxInFlight: positiveInt(options.maxInFlight, defaults.maxInFlight),
      // Small JSON/metadata requests must not sit behind media/FFmpeg jobs.
      controlPlane: defaults.controlPlane === true,
      active: 0,
      pending: [],
      retrying: new Map(),
      inFlight: new Map(),
      running: new Map(),
      completed: 0,
      failed: 0,
      rejected: 0,
      cancelled: 0,
      retried: 0,
      waitCount: 0,
      waitTotalMs: 0,
      waitMaxMs: 0,
      runCount: 0,
      runTotalMs: 0,
      runMaxMs: 0
    };
    lanes.set(name, lane);
    if (nativeQueueScheduler) {
      try {
        const registered = nativeQueueScheduler.registerLane(
          name, lane.concurrency, lane.maxPending, lane.maxInFlight, lane.controlPlane
        );
        if (registered !== true) disableNativeQueueScheduler(new Error("Rust scheduler could not register lane: " + name));
      } catch (error) {
        disableNativeQueueScheduler(error);
      }
    }
  }
  return lane;
}

function insertByPriority(lane, job) {
  const index = lane.pending.findIndex(item => item.priority < job.priority);
  if (index === -1) lane.pending.push(job);
  else lane.pending.splice(index, 0, job);
}

function releaseActive(lane, job) {
  lane.active = Math.max(0, lane.active - 1);
  if (lane.controlPlane) controlActive = Math.max(0, controlActive - 1);
  else globalActive = Math.max(0, globalActive - 1);
  lane.running.delete(job.id);
}

function clearInFlight(lane, job) {
  if (job.key && lane.inFlight.get(job.key) === job.promise) lane.inFlight.delete(job.key);
}

function recordRunDuration(lane, job) {
  if (!job.startedAt) return;
  const elapsed = Math.max(0, Date.now() - job.startedAt);
  lane.runCount++;
  lane.runTotalMs += elapsed;
  lane.runMaxMs = Math.max(lane.runMaxMs, elapsed);
  job.startedAt = null;
}

function finishJob(lane, job, error, value) {
  recordRunDuration(lane, job);
  releaseActive(lane, job);
  if (error) {
    lane.failed++;
    job.reject(error);
  } else {
    lane.completed++;
    job.resolve(value);
  }
  clearInFlight(lane, job);
  if (nativeQueueScheduler) {
    const scheduled = callNativeScheduler("finishJob", String(job.id));
    if (scheduled) {
      startNativeJobs(scheduled.started);
      return;
    }
  }
  drainAll();
}

function makeAbortError(reason) {
  const message = reason instanceof Error
    ? reason.message
    : String(reason || "Tác vụ đã được hủy.");
  const error = new Error(message);
  error.name = "AbortError";
  return error;
}

function cancelQueuedJob(lane, job, reason) {
  const pendingIndex = lane.pending.findIndex(item => item.id === job.id);
  const isRetrying = lane.retrying.has(job.id);
  if (pendingIndex < 0 && !isRetrying) return false;

  let nativeResult = null;
  if (nativeQueueScheduler) {
    nativeResult = callNativeScheduler("cancelPending", String(job.id));
    if (nativeResult && nativeResult.accepted !== true) return false;
  }

  if (pendingIndex >= 0) {
    lane.pending.splice(pendingIndex, 1);
  } else {
    lane.retrying.delete(job.id);
  }
  if (lane.controlPlane) controlPending = Math.max(0, controlPending - 1);
  else globalPending = Math.max(0, globalPending - 1);

  if (job.retryTimer) {
    clearTimeout(job.retryTimer);
    job.retryTimer = null;
  }
  job.retryDeadlineAtMs = null;
  const retryKey = String(job.id);
  if (retryTimerJobs.delete(retryKey) && nativeRetryTimerScheduler) {
    try {
      nativeRetryTimerScheduler.cancel(retryKey);
      rescheduleNativeRetryWakeup();
    } catch (error) {
      disableNativeRetryTimer(error);
    }
  }

  lane.cancelled++;
  clearInFlight(lane, job);
  job.reject(makeAbortError(reason));

  if (nativeResult) startNativeJobs(nativeResult.started);
  else drainAll();
  return true;
}

function canRetry(job, error) {
  const attempt = job.retryAttempt || 0;
  if (attempt >= job.retries) return false;
  if (!job.retryOn) return true;
  try { return Boolean(job.retryOn(error, attempt + 1)); } catch { return false; }
}

function deferRetry(lane, job, error) {
  recordRunDuration(lane, job);
  releaseActive(lane, job);
  const attempt = job.retryAttempt || 0;
  const waitMs = Math.min(job.retryDelayMs * (2 ** attempt), 10000);
  job.retryAttempt = attempt + 1;
  job.lastError = error;
  lane.retried++;
  lane.retrying.set(job.id, job);
  if (lane.controlPlane) controlPending++;
  else globalPending++;

  let nativeDeferred = false;
  if (nativeQueueScheduler) {
    const scheduled = callNativeScheduler("deferRetry", String(job.id));
    if (scheduled) {
      startNativeJobs(scheduled.started);
      nativeDeferred = true;
    }
  }

  // Rust owns retry deadlines and stale-ticket validation. Node retains only
  // one wake handle so pending Promises keep the event loop alive during the
  // compatibility period.
  if (nativeDeferred && nativeRetryTimerScheduler) {
    const deadlineAt = Date.now() + waitMs;
    try {
      nativeRetryTimerScheduler.schedule(String(job.id), deadlineAt);
      job.retryDeadlineAtMs = deadlineAt;
      retryTimerJobs.set(String(job.id), { lane, job });
      rescheduleNativeRetryWakeup();
      return nativeDeferred;
    } catch (error) {
      disableNativeRetryTimer(error);
    }
  }

  job.retryTimer = setTimeout(() => {
    job.retryTimer = null;
    resumeRetryJob(lane, job);
  }, waitMs);
  return nativeDeferred;
}

function runJob(lane, job) {
  Promise.resolve()
    .then(() => job.run())
    .then(
      value => finishJob(lane, job, null, value),
      error => {
        if (canRetry(job, error)) {
          const nativeHandled = deferRetry(lane, job, error);
          if (!nativeHandled) drainAll();
        } else {
          finishJob(lane, job, error);
        }
      }
    );
}

function drain(lane) {
  while (
    (lane.controlPlane || globalActive < GLOBAL_CONCURRENCY) &&
    lane.active < lane.concurrency && lane.pending.length
  ) {
    const job = lane.pending.shift();
    if (lane.controlPlane) controlPending = Math.max(0, controlPending - 1);
    else globalPending = Math.max(0, globalPending - 1);
    lane.active++;
    if (lane.controlPlane) controlActive++;
    else globalActive++;
    job.startedAt = Date.now();
    const waitMs = Math.max(0, job.startedAt - job.queuedAt);
    lane.waitCount++;
    lane.waitTotalMs += waitMs;
    lane.waitMaxMs = Math.max(lane.waitMaxMs, waitMs);
    lane.running.set(job.id, job);
    runJob(lane, job);
  }
}

function drainAll() {
  if (nativeQueueScheduler) {
    const scheduled = callNativeScheduler("drain");
    if (scheduled) {
      startNativeJobs(scheduled.started);
      return;
    }
  }
  const entries = [...lanes.entries()];
  if (!entries.length) return;
  const offset = sequence++ % entries.length;
  // Visit every lane even when media slots are full. Each lane enforces its
  // own bounded concurrency budget inside drain().
  for (let index = 0; index < entries.length; index++) {
    const [, lane] = entries[(offset + index) % entries.length];
    drain(lane);
  }
}

function enqueue(laneName, run, options = {}) {
  if (typeof run !== "function") return Promise.reject(new TypeError("job must be a function"));
  const name = String(laneName);
  const lane = getLane(name, options);
  const key = options.key == null ? null : String(options.key);
  if (key && lane.inFlight.has(key)) return lane.inFlight.get(key);

  const lanePending = lane.pending.length + lane.retrying.size;
  const pendingCount = lane.controlPlane ? controlPending : globalPending;
  const pendingLimit = lane.controlPlane ? CONTROL_MAX_PENDING : GLOBAL_MAX_PENDING;
  if (pendingCount >= pendingLimit) {
    lane.rejected++;
    return Promise.reject(new Error(
      lane.controlPlane
        ? "Hàng đợi request điều khiển đang quá tải. Vui lòng thử lại sau."
        : "Hệ thống đang có quá nhiều tác vụ chờ. Vui lòng thử lại sau."
    ));
  }
  if (lanePending >= lane.maxPending) {
    lane.rejected++;
    return Promise.reject(new Error("Hàng đợi đang quá tải, vui lòng thử lại sau."));
  }
  if (lane.active + lanePending >= lane.maxInFlight) {
    lane.rejected++;
    return Promise.reject(new Error("Hệ thống đang xử lý quá nhiều tác vụ, vui lòng thử lại sau."));
  }

  let resolve;
  let reject;
  const promise = new Promise((res, rej) => { resolve = res; reject = rej; });
  const job = {
    id: ++sequence,
    run,
    resolve,
    reject,
    promise,
    key,
    label: String(options.label || name).slice(0, 64),
    priority: Number.isFinite(Number(options.priority)) ? Number(options.priority) : 0,
    retries: nonNegativeInt(options.retries, 0),
    retryAttempt: 0,
    retryDelayMs: Math.min(positiveInt(options.retryDelayMs, 350), 10000),
    retryOn: typeof options.retryOn === "function" ? options.retryOn : null,
    queuedAt: Date.now(),
    startedAt: null,
    retryTimer: null,
    retryDeadlineAtMs: null
  };

  Object.defineProperty(promise, "cancel", {
    configurable: false,
    enumerable: false,
    value: reason => cancelQueuedJob(lane, job, reason)
  });

  if (key) lane.inFlight.set(key, promise);
  if (lane.controlPlane) controlPending++;
  else globalPending++;
  insertByPriority(lane, job);
  if (nativeQueueScheduler) {
    const scheduled = callNativeScheduler("enqueue", name, String(job.id), job.priority);
    if (scheduled && scheduled.accepted !== true) {
      disableNativeQueueScheduler(new Error("Rust queue admission mismatch: " + scheduled.reason));
    } else if (scheduled) {
      startNativeJobs(scheduled.started);
      return promise;
    }
  }
  drainAll();
  return promise;
}

function stats() {
  const snapshot = Object.fromEntries([...lanes.entries()].map(([name, lane]) => {
    const delayed = [...lane.retrying.values()];
    const allPending = [...lane.pending, ...delayed];
    return [name, {
      active: lane.active,
      pending: allPending.length,
      retrying: delayed.length,
      concurrency: lane.concurrency,
      maxPending: lane.maxPending,
      maxInFlight: lane.maxInFlight,
      controlPlane: lane.controlPlane,
      completed: lane.completed,
      failed: lane.failed,
      rejected: lane.rejected,
      cancelled: lane.cancelled,
      retried: lane.retried,
      waitCount: lane.waitCount,
      runCount: lane.runCount,
      avgWaitMs: lane.waitCount ? Number((lane.waitTotalMs / lane.waitCount).toFixed(2)) : 0,
      maxWaitMs: lane.waitMaxMs,
      avgRunMs: lane.runCount ? Number((lane.runTotalMs / lane.runCount).toFixed(2)) : 0,
      maxRunMs: lane.runMaxMs,
      oldestPendingMs: allPending.length
        ? Math.max(0, Date.now() - Math.min(...allPending.map(job => job.queuedAt))) : 0,
      runningJobs: [...lane.running.values()].map(job => ({
        label: job.label,
        runningForMs: job.startedAt ? Math.max(0, Date.now() - job.startedAt) : 0,
        retries: job.retryAttempt
      })),
      pendingJobs: [
        ...lane.pending.slice(0, 8).map(job => ({
          label: job.label,
          waitingForMs: Math.max(0, Date.now() - job.queuedAt),
          priority: job.priority,
          delayed: false
        })),
        ...delayed.slice(0, Math.max(0, 8 - lane.pending.length)).map(job => ({
          label: job.label,
          waitingForMs: Math.max(0, Date.now() - job.queuedAt),
          priority: job.priority,
          delayed: true
        }))
      ]
    }];
  }));
  snapshot.global = {
    active: globalActive,
    controlActive,
    totalActive: globalActive + controlActive,
    pending: globalPending + controlPending,
    mediaPending: globalPending,
    controlPending,
    concurrency: GLOBAL_CONCURRENCY,
    maxPending: GLOBAL_MAX_PENDING,
    controlMaxPending: CONTROL_MAX_PENDING
  };
  return snapshot;
}

module.exports = {
  enqueue,
  stats,
  getNativeDiagnostics,
  DEFAULT_LANES,
  GLOBAL_CONCURRENCY,
  DEFAULT_GLOBAL_CONCURRENCY,
  DEFAULT_HEAVY_MEDIA_CONCURRENCY,
  AVAILABLE_CPUS,
  GLOBAL_MAX_PENDING,
  CONTROL_MAX_PENDING,
  DOWNLOAD_CONCURRENCY,
  STICKER_CONCURRENCY
};
