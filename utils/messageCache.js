const fs = require("fs");
const path = require("path");
const readline = require("node:readline");
const { spawn } = require("node:child_process");
const { Worker } = require("node:worker_threads");
const logger = require("./logger");
const nativeCore = require("../native");

const messageCachePath = path.join(__dirname, "..", "data", "message_cache.json");

fs.mkdirSync(path.dirname(messageCachePath), { recursive: true });
if (!fs.existsSync(messageCachePath)) {
    fs.writeFileSync(messageCachePath, "{}", "utf-8");
}

let messageCacheMem = null;
let messageCacheRaw = null;
let messageCacheStore = null;
let nodeCacheWriter = null;
let messageCacheEntryCount = 0;
let messageCacheFullScanCount = 0;
let cacheFlushTimer = null;
let cacheWriteQueue = Promise.resolve();
let asyncFlushCount = 0;
let asyncFlushFailures = 0;
let asyncFlushLastMs = 0;
const CACHE_FLUSH_DELAY = 5000;
const MAX_MESSAGE_CACHE_ENTRIES = 50000;
const MESSAGE_CACHE_EVICTION_BATCH = 2500;

function resolveNativeCacheBinary() {
    const configured = String(process.env.JT_MESSAGE_CACHE_NATIVE_PATH || "").trim();
    if (configured) return configured;
    const executable = process.platform === "win32" ? "jt-message-cache.exe" : "jt-message-cache";
    return path.join(__dirname, "..", "native", "bin", executable);
}

function createNativeCacheWriter(binaryPath, filePath) {
    if (!binaryPath || !fs.existsSync(binaryPath)) return null;

    let child;
    try {
        child = spawn(binaryPath, [filePath], { stdio: ["pipe", "pipe", "pipe"] });
    } catch (error) {
        logger.log("Không thể khởi chạy Rust message-cache: " + error.message, "warn");
        return null;
    }

    let active = true;
    let nextId = 0;
    const pending = new Map();
    const lines = readline.createInterface({ input: child.stdout });

    const failPending = reason => {
        for (const [id, entry] of pending) {
            clearTimeout(entry.timer);
            entry.resolve({ ok: false, error: reason || "Rust cache worker stopped" });
            pending.delete(id);
        }
    };

    lines.on("line", line => {
        let result;
        try { result = JSON.parse(line); } catch { return; }
        const id = Number(result?.id);
        const entry = pending.get(id);
        if (!entry) return;
        pending.delete(id);
        clearTimeout(entry.timer);
        entry.resolve(result);
    });

    child.on("error", error => {
        active = false;
        failPending(error?.message || "Rust cache worker error");
        logger.log("Rust message-cache worker lỗi: " + (error?.message || error), "warn");
    });
    child.on("exit", (code, signal) => {
        active = false;
        failPending("Rust cache worker exited: code=" + code + ", signal=" + signal);
    });
    child.stdin.on("error", error => {
        active = false;
        failPending(error?.message || "Rust cache worker stdin error");
    });
    child.stderr.on("data", chunk => {
        const message = String(chunk || "").trim();
        if (message) logger.log("[message-cache-rs] " + message.slice(0, 500), "warn");
    });

    function sendRaw(line) {
        if (!active || child.stdin.destroyed || !child.stdin.writable) return false;
        try {
            child.stdin.write(String(line) + "\n");
            return true;
        } catch {
            active = false;
            return false;
        }
    }

    function send(payload) {
        return sendRaw(JSON.stringify(payload));
    }

    return {
        upsert(key, value) {
            return send({ op: "upsert", key: String(key), value });
        },
        delete(key) {
            return send({ op: "delete", key: String(key) });
        },
        mutateBatch(mutations) {
            if (!Array.isArray(mutations) || mutations.length === 0) return true;
            // Serialize one bounded IPC frame for a batch instead of one JSON
            // frame + pipe write for every incoming message.
            return send({
                op: "batch",
                mutations: mutations.map(item => item.op === "delete"
                    ? { op: "delete", key: String(item.key) }
                    : { op: "upsert", key: String(item.key), value: item.value })
            });
        },
        mutateBatchSerialized(serializedMutations) {
            if (typeof serializedMutations !== "string" ||
                !serializedMutations.startsWith("[") ||
                !serializedMutations.endsWith("]")) return false;
            // The Rust coalescer already produced valid JSON. Embed the array
            // directly to avoid parsing/stringifying it again on the listener.
            return sendRaw('{"op":"batch","mutations":' + serializedMutations + "}");
        },
        flush(timeoutMs = 30000) {
            if (!active) return Promise.resolve({ ok: false, error: "Rust cache worker unavailable" });
            const id = ++nextId;
            return new Promise(resolve => {
                const timer = setTimeout(() => {
                    pending.delete(id);
                    resolve({ ok: false, error: "Rust cache flush timed out" });
                }, Math.max(1000, Number(timeoutMs) || 30000));
                timer.unref?.();
                pending.set(id, { resolve, timer });
                if (!send({ op: "flush", id })) {
                    pending.delete(id);
                    clearTimeout(timer);
                    resolve({ ok: false, error: "Could not write flush command to Rust worker" });
                }
            });
        },
        close() {
            if (!child.stdin.destroyed) child.stdin.end();
            if (child.exitCode !== null || child.signalCode !== null) return Promise.resolve();
            return new Promise(resolve => child.once("exit", resolve));
        },
        terminate() {
            active = false;
            failPending("Rust cache worker terminated during shutdown");
            try { child.kill("SIGKILL"); } catch {}
            try { child.stdin.destroy(); } catch {}
        },
        stats() {
            return {
                available: active,
                pid: child.pid || null,
                pendingFlushes: pending.size,
                binary: binaryPath
            };
        }
    };
}

const nativeCacheWriter = createNativeCacheWriter(resolveNativeCacheBinary(), messageCachePath);

/**
 * Node-worker fallback for platforms where the optional Rust sidecar is not
 * installed. It applies small mutations in its own isolate and performs the
 * 50k-entry JSON serialization there, never in the Zalo listener thread.
 */
function createNodeCacheWriter(filePath) {
    let worker;
    try {
        worker = new Worker(path.join(__dirname, "messageCacheWriterWorker.js"), {
            workerData: { file: filePath }
        });
    } catch (error) {
        logger.log("Không thể khởi chạy message-cache worker: " + (error?.message || error), "warn");
        return null;
    }

    let active = true;
    let nextId = 0;
    const pending = new Map();

    const failPending = reason => {
        for (const [id, entry] of pending) {
            clearTimeout(entry.timer);
            entry.resolve({ ok: false, error: reason || "message-cache worker stopped" });
            pending.delete(id);
        }
    };

    worker.on("message", message => {
        if (message?.type === "ready") {
            if (message.ok !== true) {
                active = false;
                logger.log("Message-cache worker không nạp được dữ liệu: " + String(message.error || "unknown"), "warn");
            }
            return;
        }
        if (message?.type === "worker-error") {
            logger.log("Message-cache worker: " + String(message.error || "unknown"), "warn");
            return;
        }
        if (message?.type !== "flush-result") return;
        const id = Number(message.id);
        const entry = pending.get(id);
        if (!entry) return;
        pending.delete(id);
        clearTimeout(entry.timer);
        entry.resolve(message);
    });

    worker.on("error", error => {
        active = false;
        failPending(error?.message || "message-cache worker error");
        logger.log("Message-cache worker lỗi: " + (error?.message || error), "warn");
    });
    worker.on("exit", code => {
        active = false;
        failPending("message-cache worker exited: code=" + code);
    });

    function send(payload) {
        if (!active) return false;
        try {
            worker.postMessage(payload);
            return true;
        } catch (error) {
            logger.log("Không gửi được mutation tới message-cache worker: " + (error?.message || error), "warn");
            return false;
        }
    }

    return {
        upsert(key, value) {
            return send({ op: "upsert", key: String(key), value });
        },
        delete(key) {
            return send({ op: "delete", key: String(key) });
        },
        mutateBatch(mutations) {
            if (!Array.isArray(mutations) || mutations.length === 0) return true;
            return send({
                op: "batch",
                mutations: mutations.map(item => item.op === "delete"
                    ? { op: "delete", key: String(item.key) }
                    : { op: "upsert", key: String(item.key), value: item.value })
            });
        },
        replaceSnapshot(snapshot) {
            if (!snapshot || typeof snapshot !== "object" || Array.isArray(snapshot)) return false;
            return send({ op: "replace", value: snapshot });
        },
        flush(timeoutMs = 30000) {
            if (!active) return Promise.resolve({ ok: false, error: "message-cache worker unavailable" });
            const id = ++nextId;
            return new Promise(resolve => {
                const timer = setTimeout(() => {
                    pending.delete(id);
                    resolve({ ok: false, error: "message-cache worker flush timed out" });
                }, Math.max(1000, Number(timeoutMs) || 30000));
                timer.unref?.();
                pending.set(id, { resolve, timer });
                if (!send({ op: "flush", id })) {
                    pending.delete(id);
                    clearTimeout(timer);
                    resolve({ ok: false, error: "could not send flush request to message-cache worker" });
                }
            });
        },
        terminate() {
            active = false;
            failPending("message-cache worker terminated during shutdown");
            return worker.terminate().catch(() => 0);
        },
        stats() {
            return {
                available: active,
                backend: "node-worker",
                threadId: worker.threadId,
                pendingFlushes: pending.size
            };
        }
    };
}

function getNodeCacheWriter(syncSnapshot = false) {
    if (!nodeCacheWriter) {
        nodeCacheWriter = createNodeCacheWriter(messageCachePath);
        // If Rust failed after accepting live mutations, seed the fallback from
        // the authoritative in-memory mirror before sending any later deltas.
        if (nodeCacheWriter && syncSnapshot) {
            const snapshot = getMessageCacheSnapshotObject();
            if (snapshot) nodeCacheWriter.replaceSnapshot(snapshot);
        }
    }
    return nodeCacheWriter;
}

function getCurrentCacheWriter() {
    if (nativeCacheWriter?.stats?.().available) return nativeCacheWriter;
    return getNodeCacheWriter(Boolean(nativeCacheWriter));
}

const cachePersistenceWriter = {
    stats() {
        const writer = getCurrentCacheWriter();
        return writer ? { ...writer.stats(), backend: writer === nativeCacheWriter ? "rust" : "node-worker" } : { available: false, backend: "unavailable" };
    },
    upsert(key, value) {
        return getCurrentCacheWriter()?.upsert(key, value) ?? false;
    },
    delete(key) {
        return getCurrentCacheWriter()?.delete(key) ?? false;
    },
    mutateBatch(batch) {
        return getCurrentCacheWriter()?.mutateBatch(batch) ?? false;
    },
    mutateBatchSerialized(serialized) {
        const writer = getCurrentCacheWriter();
        if (typeof writer?.mutateBatchSerialized === "function") {
            return writer.mutateBatchSerialized(serialized);
        }
        try {
            const batch = JSON.parse(serialized);
            return writer?.mutateBatch(batch) ?? false;
        } catch {
            return false;
        }
    },
    replaceSnapshot(snapshot) {
        return getNodeCacheWriter(true)?.replaceSnapshot(snapshot) ?? false;
    },
    flush(timeoutMs) {
        return getCurrentCacheWriter()?.flush(timeoutMs) ?? Promise.resolve({ ok: false, error: "message-cache writer unavailable" });
    },
    terminate() {
        nativeCacheWriter?.terminate?.();
        return nodeCacheWriter?.terminate?.() || Promise.resolve(0);
    }
};

// Message-cache persistence is auxiliary. Never stringify every incoming Zalo
// event and write it to the Rust child's stdin inside the WebSocket callback.
// Keep only the latest mutation per key and send a small bounded batch from
// setImmediate; the Rust manager owns pending mutations and the read store when available.
function createNativeCacheMutationQueue(writer, options = {}) {
    const batchSize = Math.max(1, Math.floor(Number(options.batchSize) || 64));
    const NativeQueue = nativeCore.NativeMessageCacheMutationQueue;
    let rustQueue = null;
    if (options.native !== false &&
        process.env.JT_RUST_MESSAGE_CACHE_QUEUE !== "0" &&
        typeof NativeQueue === "function") {
        try { rustQueue = new NativeQueue(); } catch { rustQueue = null; }
    }

    // The JavaScript Map remains a compatibility fallback only. When the
    // addon is active, Rust owns coalescing, ordering and pending payloads.
    const fallbackPending = rustQueue ? null : new Map();
    const waiters = [];
    let scheduled = false;
    let sent = 0;
    let failed = 0;

    function pendingSize() {
        return rustQueue ? rustQueue.len() : fallbackPending.size;
    }

    function enqueueMutation(operation, key, value, front = false) {
        const normalizedKey = String(key);
        if (rustQueue) {
            return front
                ? rustQueue.enqueueFrontIfAbsent(operation, normalizedKey, value)
                : rustQueue.enqueue(operation, normalizedKey, value);
        }

        const mutation = operation === "delete"
            ? { op: "delete" }
            : { op: "upsert", value };
        if (front) {
            if (fallbackPending.has(normalizedKey)) return false;
            const restored = new Map([[normalizedKey, mutation]]);
            for (const [pendingKey, pendingValue] of fallbackPending) restored.set(pendingKey, pendingValue);
            fallbackPending.clear();
            for (const [pendingKey, pendingValue] of restored) fallbackPending.set(pendingKey, pendingValue);
        } else {
            fallbackPending.set(normalizedKey, mutation);
        }
        return true;
    }

    function takeBatch() {
        if (rustQueue) {
            const serialized = rustQueue.takeBatch(batchSize);
            return { serialized, batch: JSON.parse(serialized) };
        }
        const batch = [];
        for (const [key, mutation] of fallbackPending) {
            if (batch.length >= batchSize) break;
            fallbackPending.delete(key);
            batch.push({ key, ...mutation });
        }
        return { serialized: null, batch };
    }

    function available() {
        try { return writer?.stats?.().available === true; }
        catch { return false; }
    }

    function settleWaiters(ok) {
        while (waiters.length) {
            const resolve = waiters.shift();
            try { resolve(ok); } catch {}
        }
    }

    function drainBatch() {
        scheduled = false;
        if (!available()) {
            rustQueue?.clear();
            fallbackPending?.clear();
            settleWaiters(false);
            return;
        }

        let taken;
        try {
            taken = takeBatch();
        } catch {
            failed++;
            rustQueue?.clear();
            fallbackPending?.clear();
            settleWaiters(false);
            return;
        }
        const { serialized, batch } = taken;
        if (!batch.length) {
            settleWaiters(true);
            return;
        }

        let acceptedCount = 0;
        if (batch.length && serialized !== null &&
            typeof writer.mutateBatchSerialized === "function") {
            let accepted = false;
            try { accepted = writer.mutateBatchSerialized(serialized) !== false; }
            catch { accepted = false; }
            if (accepted) acceptedCount = batch.length;
        } else if (batch.length && typeof writer.mutateBatch === "function") {
            let accepted = false;
            try { accepted = writer.mutateBatch(batch) !== false; }
            catch { accepted = false; }
            if (accepted) acceptedCount = batch.length;
        } else {
            for (const mutation of batch) {
                let accepted = false;
                try {
                    accepted = mutation.op === "delete"
                        ? writer.delete(mutation.key)
                        : writer.upsert(mutation.key, mutation.value);
                } catch {
                    accepted = false;
                }
                if (accepted === false) break;
                acceptedCount++;
            }
        }

        sent += acceptedCount;
        if (acceptedCount < batch.length) {
            failed++;
            // Restore old, unaccepted items to the front, but never replace a
            // newer mutation already queued for the same key.
            for (let index = batch.length - 1; index >= acceptedCount; index--) {
                const mutation = batch[index];
                enqueueMutation(mutation.op, mutation.key, mutation.value, true);
            }
        }

        if (pendingSize()) {
            if (available()) scheduleDrain();
            else {
                rustQueue?.clear();
                fallbackPending?.clear();
                settleWaiters(false);
            }
        } else {
            settleWaiters(true);
        }
    }

    function scheduleDrain() {
        if (scheduled || !pendingSize()) return;
        scheduled = true;
        setImmediate(drainBatch);
    }

    function enqueue(operation, key, value) {
        if (!available()) return false;
        try {
            enqueueMutation(operation, key, value);
            scheduleDrain();
            return true;
        } catch {
            return false;
        }
    }

    function flush() {
        if (!pendingSize()) return Promise.resolve(available());
        return new Promise(resolve => {
            waiters.push(resolve);
            scheduleDrain();
        });
    }

    function stats() {
        return {
            pending: pendingSize(),
            sent,
            failed,
            batchSize,
            scheduled,
            backend: rustQueue ? "rust" : "javascript"
        };
    }

    return { enqueue, flush, stats };
}

const nativeCacheMutations = createNativeCacheMutationQueue(cachePersistenceWriter);

function mirrorCacheMutations(cache) {
    return new Proxy(cache, {
        set(target, key, value) {
            const result = Reflect.set(target, key, value);
            if (result && typeof key === "string") nativeCacheMutations.enqueue("upsert", key, value);
            return result;
        },
        deleteProperty(target, key) {
            const existed = Object.prototype.hasOwnProperty.call(target, key);
            const result = Reflect.deleteProperty(target, key);
            if (result && existed && typeof key === "string") nativeCacheMutations.enqueue("delete", key);
            return result;
        }
    });
}


function enforceMessageCacheLimit(cache, maxEntries = MAX_MESSAGE_CACHE_ENTRIES) {
    if (!cache || typeof cache !== 'object') return 0;
    if (cache === messageCacheMem && messageCacheStore) {
        try {
            const removed = messageCacheStore.enforceLimit(Number(maxEntries));
            for (const key of removed) nativeCacheMutations.enqueue("delete", key);
            messageCacheEntryCount = messageCacheStore.size();
            return removed.length;
        } catch (error) {
            disableNativeMessageCacheStore(error);
            cache = messageCacheMem;
        }
    }
    const keys = Object.keys(cache);
    messageCacheFullScanCount++;
    if (keys.length <= maxEntries) {
        if (cache === messageCacheMem) messageCacheEntryCount = keys.length;
        return 0;
    }
    const removeCount = Math.max(keys.length - maxEntries, Math.min(MESSAGE_CACHE_EVICTION_BATCH, Math.ceil(maxEntries * 0.05)));
    for (const key of keys.slice(0, removeCount)) delete cache[key];
    if (cache === messageCacheMem) messageCacheEntryCount = keys.length - removeCount;
    return removeCount;
}

function getMessageCacheSnapshotObject() {
    if (messageCacheStore) {
        try { return JSON.parse(messageCacheStore.exportSnapshot()); }
        catch (error) {
            logger.log("Không thể xuất snapshot message-cache từ Rust: " + (error?.message || error), "warn");
            return null;
        }
    }
    return messageCacheRaw || {};
}

function disableNativeMessageCacheStore(error) {
    if (!messageCacheStore) return;
    let snapshot = {};
    try {
        snapshot = JSON.parse(messageCacheStore.exportSnapshot());
    } catch {
        snapshot = loadMessageCacheFromDisk();
    }
    messageCacheStore = null;
    messageCacheRaw = snapshot;
    messageCacheEntryCount = Object.keys(snapshot).length;
    messageCacheMem = mirrorCacheMutations(messageCacheRaw);
    logger.log("Rust message-cache read store không khả dụng; chuyển sang JS mirror: " +
        String(error?.message || error), "warn");
}

function createRustMessageCacheProxy(store) {
    const target = {};
    return new Proxy(target, {
        get(currentTarget, key, receiver) {
            if (typeof key !== "string") return Reflect.get(currentTarget, key, receiver);
            if (messageCacheStore !== store) return Reflect.get(messageCacheMem, key);
            try {
                if (!store.has(key)) return Reflect.get(currentTarget, key, receiver);
                return store.get(key);
            } catch (error) {
                disableNativeMessageCacheStore(error);
                return Reflect.get(messageCacheMem, key);
            }
        },
        set(currentTarget, key, value) {
            if (typeof key !== "string") return Reflect.set(currentTarget, key, value);
            if (messageCacheStore !== store) {
                messageCacheMem[key] = value;
                return true;
            }
            try {
                const evicted = store.set(key, value);
                messageCacheEntryCount = store.size();
                nativeCacheMutations.enqueue("upsert", key, value);
                for (const removedKey of evicted) {
                    nativeCacheMutations.enqueue("delete", removedKey);
                }
                return true;
            } catch (error) {
                disableNativeMessageCacheStore(error);
                messageCacheMem[key] = value;
                messageCacheEntryCount = Object.keys(messageCacheRaw || {}).length;
                return true;
            }
        },
        deleteProperty(currentTarget, key) {
            if (typeof key !== "string") return Reflect.deleteProperty(currentTarget, key);
            if (messageCacheStore !== store) {
                delete messageCacheMem[key];
                return true;
            }
            try {
                if (store.delete(key)) {
                    messageCacheEntryCount = store.size();
                    nativeCacheMutations.enqueue("delete", key);
                }
                return true;
            } catch (error) {
                disableNativeMessageCacheStore(error);
                delete messageCacheMem[key];
                messageCacheEntryCount = Object.keys(messageCacheRaw || {}).length;
                return true;
            }
        },
        has(currentTarget, key) {
            if (typeof key !== "string") return Reflect.has(currentTarget, key);
            if (messageCacheStore !== store) return key in messageCacheMem;
            try { return store.has(key) || Reflect.has(currentTarget, key); }
            catch (error) {
                disableNativeMessageCacheStore(error);
                return key in messageCacheMem;
            }
        },
        ownKeys(currentTarget) {
            if (messageCacheStore !== store) return Reflect.ownKeys(messageCacheMem);
            try { return [...store.keys(), ...Reflect.ownKeys(currentTarget)]; }
            catch (error) {
                disableNativeMessageCacheStore(error);
                return Reflect.ownKeys(messageCacheMem);
            }
        },
        getOwnPropertyDescriptor(currentTarget, key) {
            if (typeof key !== "string") return Reflect.getOwnPropertyDescriptor(currentTarget, key);
            if (messageCacheStore !== store) {
                return Object.getOwnPropertyDescriptor(messageCacheMem, key);
            }
            try {
                if (!store.has(key)) return Reflect.getOwnPropertyDescriptor(currentTarget, key);
                return {
                    configurable: true,
                    enumerable: true,
                    writable: true,
                    value: store.get(key)
                };
            } catch (error) {
                disableNativeMessageCacheStore(error);
                return Object.getOwnPropertyDescriptor(messageCacheMem, key);
            }
        }
    });
}

function loadMessageCacheFromDisk() {
    try {
        const data = fs.readFileSync(messageCachePath, "utf-8");
        return JSON.parse(data) || {};
    } catch (error) {
        if (error.code === "ENOENT") return {};
        logger.log("Lỗi đọc file message.json: " + error.message, "error");
        return {};
    }
}

function readMessageJson() {
    if (messageCacheMem === null) {
        const NativeStore = nativeCore.NativeMessageCacheStore;
        if (process.env.JT_RUST_MESSAGE_CACHE_STORE !== "0" &&
            typeof NativeStore === "function") {
            try {
                messageCacheStore = new NativeStore(messageCachePath, MAX_MESSAGE_CACHE_ENTRIES);
                messageCacheEntryCount = messageCacheStore.size();
                messageCacheMem = createRustMessageCacheProxy(messageCacheStore);
                const stats = JSON.parse(messageCacheStore.stats());
                const startupEvictedKeys = messageCacheStore.startupEvictedKeys();
                for (const key of startupEvictedKeys) {
                    nativeCacheMutations.enqueue("delete", key);
                }
                if (Number(stats.startupEvicted) > 0) scheduleCacheFlush();
            } catch (error) {
                messageCacheStore = null;
                messageCacheMem = null;
                logger.log("Rust message-cache store không nạp được; dùng JS fallback: " +
                    String(error?.message || error), "warn");
            }
        }

        if (!messageCacheMem) {
            messageCacheRaw = loadMessageCacheFromDisk();
            messageCacheEntryCount = Object.keys(messageCacheRaw).length;
            messageCacheMem = mirrorCacheMutations(messageCacheRaw);
            // Keep the compatibility path's startup capacity guard.
            if (enforceMessageCacheLimit(messageCacheMem) > 0) scheduleCacheFlush();
        }

        // Start the fallback worker before the WebSocket listener becomes live.
        if (!nativeCacheWriter?.stats?.().available) getNodeCacheWriter();
    }
    return messageCacheMem;
}

function writeMessageJson(data) {
    try {
        const dir = path.dirname(messageCachePath);
        if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });
        const serialized = typeof data === "string" ? data : JSON.stringify(data, null, 2);
        fs.writeFileSync(messageCachePath, serialized, "utf-8");
    } catch (error) {
        logger.log("Lỗi ghi file message.json: " + error.message, "error");
    }
}

function writeMessageJsonAsync(data) {
    if (!data) return Promise.resolve(false);
    const writer = getNodeCacheWriter(true);
    if (!writer?.stats?.().available) {
        asyncFlushFailures++;
        logger.log("Không có worker để lưu message cache; bỏ qua snapshot để không chặn event loop.", "warn");
        return Promise.resolve(false);
    }

    // Structured-clone the plain mirror once; JSON serialization and atomic
    // disk I/O both run in messageCacheWriterWorker.js.
    const snapshot = data === messageCacheMem ? getMessageCacheSnapshotObject() : data;
    if (!writer.replaceSnapshot(snapshot)) {
        asyncFlushFailures++;
        return Promise.resolve(false);
    }
    const startedAt = Date.now();
    return writer.flush().then(result => {
        if (result?.ok !== true) {
            asyncFlushFailures++;
            return false;
        }
        asyncFlushCount++;
        asyncFlushLastMs = Math.max(0, Number(result.durationMs) || (Date.now() - startedAt));
        return true;
    });
}

function flushMessageCache() {
    cacheFlushTimer = null;
    if (!messageCacheMem) return Promise.resolve(false);

    const startedAt = Date.now();
    return nativeCacheMutations.flush().then(drained => {
        if (!drained) {
            // The router may have switched from a failed Rust process to the
            // Node worker. It syncs the latest in-memory snapshot on failover.
            const writer = getCurrentCacheWriter();
            if (!writer?.stats?.().available) throw new Error("message-cache persistence worker unavailable");
            if (writer === nodeCacheWriter && nativeCacheWriter) {
                const snapshot = getMessageCacheSnapshotObject();
                if (!snapshot || !writer.replaceSnapshot(snapshot)) {
                    throw new Error("could not seed Node cache worker after Rust failure");
                }
            }
        }
        const writer = getCurrentCacheWriter();
        if (!writer?.stats?.().available) throw new Error("message-cache persistence worker unavailable before flush");
        return writer.flush();
    }).then(result => {
        if (result?.ok === true) {
            asyncFlushCount++;
            asyncFlushLastMs = Math.max(0, Number(result.durationMs) || (Date.now() - startedAt));
            return true;
        }
        asyncFlushFailures++;
        logger.log("Message-cache flush thất bại: " + String(result?.error || "unknown"), "warn");
        return false;
    }).catch(error => {
        asyncFlushFailures++;
        logger.log("Message-cache flush lỗi: " + (error?.message || error), "warn");
        // Last-resort snapshot still serializes in a Worker, not on the listener.
        return writeMessageJsonAsync(messageCacheMem);
    });
}
function scheduleCacheFlush() {
    if (cacheFlushTimer) return;
    cacheFlushTimer = setTimeout(flushMessageCache, CACHE_FLUSH_DELAY);
    cacheFlushTimer.unref?.();
}

process.on("exit", () => {
    if (cacheFlushTimer) {
        clearTimeout(cacheFlushTimer);
        cacheFlushTimer = null;
    }
    // Stop the sidecar before writing the authoritative in-memory snapshot.
    // Rust owns this state when the native read store is active.
    void cachePersistenceWriter.terminate();
    if (messageCacheStore) {
        try { writeMessageJson(messageCacheStore.exportSnapshot()); }
        catch (error) {
            logger.log("Không thể snapshot message-cache Rust khi tắt bot: " + (error?.message || error), "error");
        }
    } else if (messageCacheRaw) {
        writeMessageJson(messageCacheRaw);
    }
});

function cleanOldMessages() {
    const messageCache = readMessageJson();
    const oneDayAgo = Date.now() - 24 * 60 * 60 * 1000;

    if (messageCacheStore) {
        try {
            const removed = messageCacheStore.pruneOlderThan(oneDayAgo);
            for (const key of removed) nativeCacheMutations.enqueue("delete", key);
            messageCacheEntryCount = messageCacheStore.size();
        } catch (error) {
            disableNativeMessageCacheStore(error);
        }
    }

    if (!messageCacheStore) {
        Object.keys(messageCache).forEach((key) => {
            const timestamp = Number(messageCache[key]?.timestamp);
            const timestampMs = timestamp > 0
                ? timestamp < 1e12
                    ? timestamp * 1000
                    : timestamp > 1e14
                        ? timestamp / 1000
                        : timestamp
                : timestamp;
            if (Number.isFinite(timestampMs) && timestampMs < oneDayAgo) {
                delete messageCache[key];
            }
        });
    }

    enforceMessageCacheLimit(messageCacheMem);
    flushMessageCache();
}

function getMessageCache() {
    return readMessageJson();
}

function getMessageCacheStats() {
    return {
        entries: messageCacheEntryCount,
        fullScans: messageCacheFullScanCount,
        maxEntries: MAX_MESSAGE_CACHE_ENTRIES,
        asyncFlushCount,
        asyncFlushFailures,
        asyncFlushLastMs,
        nativePendingMutations: nativeCacheMutations.stats(),
        nativeReadStore: messageCacheStore ? {
            active: true,
            ...JSON.parse(messageCacheStore.stats())
        } : {
            active: false,
            reason: process.env.JT_RUST_MESSAGE_CACHE_STORE === "0"
                ? "disabled by JT_RUST_MESSAGE_CACHE_STORE"
                : "Rust message-cache store addon unavailable"
        },
        nativePersistence: nativeCacheWriter?.stats() || {
            available: false,
            reason: "Rust message-cache binary not built for this environment"
        },
        activePersistence: cachePersistenceWriter.stats()
    };
}

function updateMessageCache(data) {
    let messageCache = readMessageJson();
    try {
        const messageData = data?.data || {};
        const clientId = messageData.cliMsgId;
        const messageId = messageData.msgId;
        if (clientId == null || messageId == null || messageData.uidFrom == null) {
            logger.log(
                `Bỏ qua cache tin thiếu ID bắt buộc (cliMsgId=${clientId ?? "missing"}, msgId=${messageId ?? "missing"}, uidFrom=${messageData.uidFrom ?? "missing"})`,
                "warn"
            );
            return;
        }
        const filtered = {
            timestamp: messageData.ts || Date.now(),
            msgId: messageId,
            cliMsgId: clientId,
            msgType: messageData.msgType,
            uidFrom: messageData.uidFrom,
            idTo: messageData.idTo,
            dName: messageData.dName,
            content: messageData.content,
            threadId: data.threadId || messageData.idTo,
            type: data.type ?? messageData.type
        };
        // Refresh insertion order while maintaining O(1) size accounting.
        // Do not enumerate up to 50k keys for every incoming Zalo message.
        const cacheKey = String(clientId);
        if (messageCacheStore) {
            // Rust set() refreshes the key to the newest insertion position
            // and performs bounded oldest-entry eviction atomically.
            messageCache[cacheKey] = filtered;
            if (messageCacheStore) messageCacheEntryCount = messageCacheStore.size();
        } else {
            const existed = Object.prototype.hasOwnProperty.call(messageCache, cacheKey);
            delete messageCache[cacheKey];
            messageCache[cacheKey] = filtered;
            if (!existed) messageCacheEntryCount++;

            // The compatibility path scans only when its estimated cap is crossed.
            if (messageCacheEntryCount > MAX_MESSAGE_CACHE_ENTRIES) {
                enforceMessageCacheLimit(messageCache);
            }
        }
        scheduleCacheFlush();
    } catch (e) {
        logger.log("Lỗi khi update messageCache: " + e.message, "error");
    }
}

module.exports = {
    loadMessageCacheFromDisk,
    readMessageJson,
    writeMessageJson,
    flushMessageCache,
    scheduleCacheFlush,
    cleanOldMessages,
    getMessageCache,
    updateMessageCache,
    enforceMessageCacheLimit,
    getMessageCacheStats,
    createNativeCacheWriter,
    createNodeCacheWriter,
    createNativeCacheMutationQueue,
    resolveNativeCacheBinary,
    MAX_MESSAGE_CACHE_ENTRIES
};
