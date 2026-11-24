"use strict";

const fs = require("node:fs/promises");
const path = require("node:path");
const { parentPort, workerData, threadId } = require("node:worker_threads");
const { normalizeStoreData } = require("./schema");
const nativeCore = require("../../../native");
const { flushUntilRevision } = require("./flushBarrier");

const file = path.resolve(String(workerData?.file || ""));
const tables = Array.isArray(workerData?.tables) ? workerData.tables : [];
const FLUSH_DELAY_MS = Math.max(50, Number(workerData?.flushDelayMs) || 400);
const RETRY_BASE_MS = 1000;
const RETRY_MAX_MS = 30000;

let data = {};
let nativeWriter = null;
let nativeScheduler = null;
let initialized = false;
let startupQueue = [];
let messageChain = Promise.resolve();
let nativeMessageQueue = null;
let revision = 0;

const NativeJsonWriterQueue = nativeCore.NativeJsonWriterQueue;
const nativePayloadQueueAvailable =
  typeof NativeJsonWriterQueue === "function" &&
  typeof NativeJsonWriterQueue.prototype?.pushMutation === "function" &&
  typeof NativeJsonWriterQueue.prototype?.popMutation === "function";

if (process.env.JT_RUST_STORAGE_QUEUE !== "0" && nativePayloadQueueAvailable) {
  try {
    nativeMessageQueue = new NativeJsonWriterQueue();
  } catch {
    nativeMessageQueue = null;
  }
}
let persistedRevision = 0;
let flushTimer = null;
let flushPromise = null;
let consecutiveFailures = 0;
let lastError = null;

function currentRevision() {
  if (typeof nativeWriter?.revision === "function") {
    return Math.max(0, Number(nativeWriter.revision()) || 0);
  }
  return revision;
}

function currentPersistedRevision() {
  if (typeof nativeWriter?.persistedRevision === "function") {
    return Math.max(0, Number(nativeWriter.persistedRevision()) || 0);
  }
  return persistedRevision;
}

function send(message) {
  try { parentPort.postMessage(message); } catch { /* parent is shutting down */ }
}

function disableNativeScheduler() {
  if (!nativeScheduler) return;
  try { consecutiveFailures = nativeScheduler.retryCount(); } catch { /* best effort */ }
  nativeScheduler = null;
  send({ type: "scheduler-mode", rustScheduler: false });
}

function nextRetryDelay() {
  if (nativeScheduler) {
    try {
      return nativeScheduler.scheduleRetry(Date.now());
    } catch {
      disableNativeScheduler();
    }
  }
  consecutiveFailures++;
  return Math.min(RETRY_BASE_MS * (2 ** (consecutiveFailures - 1)), RETRY_MAX_MS);
}

function flushSucceeded() {
  consecutiveFailures = 0;
  try { nativeScheduler?.flushSucceeded(); } catch { disableNativeScheduler(); }
}

async function initialize() {
  try {
    if (process.env.JT_RUST_STORAGE_SCHEDULER !== "0" &&
        typeof nativeCore.NativeJsonWriterScheduler === "function") {
      nativeScheduler = new nativeCore.NativeJsonWriterScheduler(
        FLUSH_DELAY_MS,
        RETRY_BASE_MS,
        RETRY_MAX_MS
      );
    }

    if (process.env.JT_RUST_STORAGE_SCHEMA !== "0" &&
        typeof nativeCore.NativeJsonStoreWriter === "function") {
      nativeWriter = new nativeCore.NativeJsonStoreWriter(file, tables);
      initialized = true;
      send({
        type: "ready",
        ok: true,
        entries: nativeWriter.entryCount(),
        rustWriter: true,
        rustScheduler: Boolean(nativeScheduler),
        rustQueue: Boolean(nativeMessageQueue)
      });
    } else {
      let parsed = {};
      try {
        const raw = await fs.readFile(file, "utf8");
        parsed = JSON.parse(raw);
      } catch (error) {
        if (error?.code !== "ENOENT") throw error;
      }
      data = normalizeStoreData(parsed, tables);
      initialized = true;
      send({
        type: "ready",
        ok: true,
        entries: Object.keys(data).length,
        rustWriter: false,
        rustScheduler: Boolean(nativeScheduler),
        rustQueue: Boolean(nativeMessageQueue)
      });
    }

    const queued = startupQueue;
    startupQueue = [];
    for (const message of queued) enqueue(message);
    // Messages received during async fallback loading were already ticketed
    // in Rust and are now ready for ordered processing.
    void drainNativeMessageQueue();
  } catch (error) {
    send({ type: "ready", ok: false, error: error?.message || String(error) });
    startupQueue = [];
  }
}

function scheduleFlush(delayMs = undefined, mode = "debounce") {
  if (flushTimer) {
    if (mode !== "retry") return;
    clearTimeout(flushTimer);
    flushTimer = null;
  }

  let delay = Number(delayMs);
  if (nativeScheduler) {
    try {
      if (mode === "debounce") {
        delay = nativeScheduler.scheduleDebounce(Date.now());
      } else if (mode === "remaining") {
        delay = nativeScheduler.remainingDelay(Date.now());
      } else if (mode === "retry") {
        // nextRetryDelay() already reserved the authoritative deadline in Rust.
        delay = Number(delayMs);
      }
    } catch {
      disableNativeScheduler();
    }
  }
  if (!Number.isFinite(delay) || delay <= 0) delay = FLUSH_DELAY_MS;

  flushTimer = setTimeout(() => {
    flushTimer = null;
    if (nativeScheduler) {
      try {
        const now = Date.now();
        if (!nativeScheduler.takeIfDue(now)) {
          const remaining = nativeScheduler.remainingDelay(now);
          if (remaining > 0) {
            scheduleFlush(remaining, "remaining");
            return;
          }
        }
      } catch {
        disableNativeScheduler();
      }
    }
    void flushSnapshot().catch(() => {});
  }, Math.max(1, delay));
  flushTimer.unref?.();
}

function reportFlush(ok, snapshotRevision, durationMs, error = null) {
  send({
    type: "flush-status",
    ok,
    sequence: snapshotRevision,
    durationMs: Math.max(0, Number(durationMs) || 0),
    error: error ? String(error.message || error).slice(0, 1000) : null
  });
}

function flushSnapshot(targetRevision = null) {
  if (flushPromise) return flushPromise;
  const current = currentRevision();
  if (currentPersistedRevision() >= current) return Promise.resolve(true);

  const snapshotRevision = current;
  const startedAt = Date.now();
  let serialized = null;
  if (!nativeWriter) {
    try {
      // Compatibility serialization stays on this background Worker.
      serialized = JSON.stringify(data, null, 2);
    } catch (error) {
      lastError = error?.message || String(error);
      const retryDelay = nextRetryDelay();
      reportFlush(false, snapshotRevision, Date.now() - startedAt, error);
      scheduleFlush(retryDelay, "retry");
      return Promise.reject(error);
    }
  }

  const tempFile = file + "." + process.pid + "." + threadId + ".tmp";
  flushPromise = (async () => {
    try {
      if (nativeWriter) {
        const flushed = Number.isFinite(targetRevision) &&
            typeof nativeWriter.flushThrough === "function"
          ? nativeWriter.flushThrough(targetRevision, tempFile)
          : nativeWriter.flush(tempFile);
        if (flushed !== true) {
          throw new Error(Number.isFinite(targetRevision)
            ? "Rust JSON writer did not reach the requested flush barrier"
            : "Rust JSON writer did not confirm the file replacement");
        }
        if (typeof nativeWriter.persistedRevision === "function") {
          persistedRevision = Math.max(persistedRevision, currentPersistedRevision());
        } else {
          // Older N-API builds do not expose revision tracking yet.
          persistedRevision = Math.max(persistedRevision, snapshotRevision);
        }
      } else {
        const nativeWrite = nativeCore.tryStorageSchemaOperation(
          "storage_write_atomic",
          [file, tempFile, serialized]
        );
        if (nativeWrite?.used) {
          if (nativeWrite.value !== true) {
            throw new Error("Rust JSON atomic writer did not confirm the file replacement");
          }
        } else {
          // Preserve the async Node fallback until the Rust addon is available.
          await fs.mkdir(path.dirname(file), { recursive: true });
          await fs.writeFile(tempFile, serialized, "utf8");
          await fs.rename(tempFile, file);
        }
      }
      if (!nativeWriter) {
        persistedRevision = Math.max(persistedRevision, snapshotRevision);
      }
      flushSucceeded();
      lastError = null;
      reportFlush(true, snapshotRevision, Date.now() - startedAt);
      return true;
    } catch (error) {
      lastError = error?.message || String(error);
      const retryDelay = nextRetryDelay();
      try { await fs.unlink(tempFile); } catch { /* best effort */ }
      reportFlush(false, snapshotRevision, Date.now() - startedAt, error);
      scheduleFlush(retryDelay, "retry");
      throw error;
    }
  })().finally(() => {
    flushPromise = null;
    // Mutations received while the file write was in flight need a newer snapshot.
    if (currentRevision() > currentPersistedRevision() && !flushTimer) scheduleFlush();
  });

  return flushPromise;
}

async function flushUntil(targetRevision) {
  const persisted = await flushUntilRevision({
    targetRevision,
    currentRevision,
    persistedRevision: currentPersistedRevision,
    flushSnapshot
  });

  // Messages after this barrier have not yet been applied by messageChain.
  if (flushTimer) {
    clearTimeout(flushTimer);
    flushTimer = null;
  }
  return persisted;
}

function applyMutation(message) {
  if (nativeWriter && typeof nativeWriter.applyMutation === "function") {
    try {
      const applied = nativeWriter.applyMutation(message);
      revision = currentRevision();
      if (applied === true) scheduleFlush();
      return;
    } catch {
      // Keep JS compatibility for values/protocol variants that serde_json
      // cannot represent; export the exact Rust snapshot before taking over.
      const nativeRevision = currentRevision();
      const nativePersistedRevision = currentPersistedRevision();
      data = JSON.parse(nativeWriter.exportSnapshot());
      revision = nativeRevision;
      persistedRevision = nativePersistedRevision;
      nativeWriter = null;
      send({ type: "writer-mode", rustWriter: false });
    }
  }

  const sequence = Math.max(0, Number(message.sequence) || 0);
  if (sequence <= currentRevision()) return;
  const table = String(message.table || "");
  const key = String(message.key ?? "");
  if (!table || !key) throw new Error("JSON writer received an invalid mutation");
  if (message.op !== "delete" && message.op !== "set") {
    throw new Error("JSON writer received an unsupported operation: " + message.op);
  }

  if (nativeWriter) {
    try {
      if (typeof nativeWriter.applySetSequenced === "function" &&
          typeof nativeWriter.applyDeleteSequenced === "function" &&
          typeof nativeWriter.revision === "function") {
        const applied = message.op === "delete"
          ? nativeWriter.applyDeleteSequenced(table, key, sequence)
          : nativeWriter.applySetSequenced(table, key, message.record, sequence);
        if (applied !== true) return;
      } else {
        // Compatibility with an older N-API build; current builds track this in Rust.
        if (message.op === "delete") nativeWriter.applyDelete(table, key);
        else nativeWriter.applySet(table, key, message.record);
        revision = sequence;
      }
    } catch {
      // Preserve JSON.stringify/toJSON behavior for values outside serde_json's data model.
      const nativeRevision = currentRevision();
      const nativePersistedRevision = currentPersistedRevision();
      data = JSON.parse(nativeWriter.exportSnapshot());
      revision = nativeRevision;
      persistedRevision = nativePersistedRevision;
      nativeWriter = null;
      send({ type: "writer-mode", rustWriter: false });
    }
  }

  if (!nativeWriter) {
    if (!data[table] || typeof data[table] !== "object" || Array.isArray(data[table])) {
      data[table] = {};
    }
    if (message.op === "delete") delete data[table][key];
    else data[table][key] = message.record;
  }

  revision = sequence;
  scheduleFlush();
}

async function handleMessage(message) {
  if (!message || typeof message !== "object") return;

  if (message.op === "set" || message.op === "delete") {
    applyMutation(message);
    return;
  }

  if (message.op === "flush") {
    try {
      const sequence = await flushUntil(message.sequence);
      send({ type: "flush-result", id: message.id, ok: true, sequence });
    } catch (error) {
      send({
        type: "flush-result",
        id: message.id,
        ok: false,
        sequence: currentPersistedRevision(),
        error: lastError || error?.message || String(error)
      });
    }
    return;
  }
}

function enqueueFallback(message) {
  messageChain = messageChain
    .then(() => handleMessage(message))
    .catch(error => {
      send({ type: "worker-error", error: error?.message || String(error) });
    });
}

function disableNativeMessageQueue() {
  if (!nativeMessageQueue) return;
  const queue = nativeMessageQueue;
  nativeMessageQueue = null;

  // Recover complete FIFO payloads from Rust before switching to the
  // compatibility Promise chain. No JS ticket->payload mirror is needed.
  try {
    while (true) {
      const raw = queue.popMutation();
      if (!raw) break;
      const entry = JSON.parse(raw);
      if (entry?.message && typeof entry.message === "object") {
        enqueueFallback(entry.message);
      } else {
        send({ type: "worker-error", error: "Rust JSON writer queue returned an invalid payload" });
      }
    }
  } catch (error) {
    send({ type: "worker-error", error: "Could not recover Rust JSON writer queue: " + (error?.message || error) });
  }

  send({ type: "queue-mode", rustQueue: false });
}

function drainNativeMessageQueue() {
  if (!initialized || !nativeMessageQueue) return;

  // Rust grants exactly one asynchronous consumer a drain lease. Messages
  // posted while handleMessage() awaits are appended to the same FIFO queue.
  let acquired = false;
  try {
    acquired = nativeMessageQueue.beginDrain();
  } catch {
    disableNativeMessageQueue();
    return;
  }
  if (!acquired) return;

  void (async () => {
    while (nativeMessageQueue) {
      let raw;
      try {
        raw = nativeMessageQueue.popMutation();
      } catch {
        disableNativeMessageQueue();
        return;
      }
      if (!raw) break;

      let entry;
      try {
        entry = JSON.parse(raw);
      } catch (error) {
        send({ type: "worker-error", error: "Could not decode Rust JSON writer queue payload: " + (error?.message || error) });
        disableNativeMessageQueue();
        return;
      }
      const message = entry?.message;
      if (!message || typeof message !== "object") {
        send({
          type: "worker-error",
          error: "Rust JSON writer queue returned an empty payload for ticket " + String(entry?.ticket ?? "unknown")
        });
        continue;
      }

      try {
        await handleMessage(message);
      } catch (error) {
        send({ type: "worker-error", error: error?.message || String(error) });
      }
    }
  })().finally(() => {
    if (!nativeMessageQueue) return;

    try {
      // finishDrain() atomically releases the lease and reports whether new
      // messages arrived while the previous handler was awaiting async I/O.
      if (nativeMessageQueue.finishDrain()) void drainNativeMessageQueue();
    } catch {
      disableNativeMessageQueue();
    }
  });
}

function enqueue(message) {
  if (!nativeMessageQueue) {
    if (!initialized) {
      startupQueue.push(message);
      return;
    }
    enqueueFallback(message);
    return;
  }

  try {
    const ticket = nativeMessageQueue.pushMutation(message);
    if (!Number.isSafeInteger(ticket) || ticket <= 0) {
      throw new Error("Rust JSON writer queue returned an invalid ticket");
    }
    void drainNativeMessageQueue();
  } catch {
    disableNativeMessageQueue();
    enqueueFallback(message);
  }
}

parentPort.on("message", message => {
  enqueue(message);
});

initialize();
