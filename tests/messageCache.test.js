const assert = require("node:assert/strict");
const { test } = require("node:test");
const { ThreadType } = require("zalo-client");
const { getMessageCache, updateMessageCache } = require("../utils");

test("Rust message-cache IPC is deferred, coalesced and drained in bounded batches", async () => {
  const { createNativeCacheMutationQueue } = require("../utils/messageCache");
  const writes = [];
  const writer = {
    stats() { return { available: true }; },
    upsert(key, value) {
      writes.push(["upsert", key, value]);
      return true;
    },
    delete(key) {
      writes.push(["delete", key]);
      return true;
    }
  };
  const queue = createNativeCacheMutationQueue(writer, { batchSize: 1 });

  queue.enqueue("upsert", "message-1", { value: "old" });
  queue.enqueue("upsert", "message-1", { value: "latest" });
  queue.enqueue("upsert", "message-2", { value: "second" });
  queue.enqueue("delete", "message-3");

  assert.equal(writes.length, 0,
    "listener-side cache mutations must not synchronously serialize/write to the Rust worker");
  assert.equal(queue.stats().pending, 3,
    "multiple updates for the same message ID should coalesce into one pending mutation");

  assert.equal(await queue.flush(), true);
  assert.deepEqual(writes, [
    ["upsert", "message-1", { value: "latest" }],
    ["upsert", "message-2", { value: "second" }],
    ["delete", "message-3"]
  ]);
  assert.equal(queue.stats().pending, 0);
  assert.equal(queue.stats().sent, 3);
});

test("Rust message-cache IPC sends a bounded batch in one pipe write", async () => {
  const { createNativeCacheMutationQueue } = require("../utils/messageCache");
  const writes = [];
  const writer = {
    stats() { return { available: true }; },
    mutateBatch(batch) {
      writes.push(batch.map(item => ({ ...item })));
      return true;
    }
  };
  const queue = createNativeCacheMutationQueue(writer, { batchSize: 64 });

  queue.enqueue("upsert", "message-a", { text: "A" });
  queue.enqueue("upsert", "message-b", { text: "B" });
  queue.enqueue("delete", "message-c");

  assert.equal(writes.length, 0, "listener-side mutations must stay deferred");
  assert.equal(queue.stats().pending, 3);
  assert.equal(await queue.flush(), true);
  assert.equal(writes.length, 1, "one batch must use one writer IPC call");
  assert.deepEqual(writes[0], [
    { key: "message-a", op: "upsert", value: { text: "A" } },
    { key: "message-b", op: "upsert", value: { text: "B" } },
    { key: "message-c", op: "delete" }
  ]);
  assert.equal(queue.stats().sent, 3);
});

test("Rust message-cache store reads keys from Rust and refreshes insertion order", t => {
  const native = require("../native");
  const Store = native.NativeMessageCacheStore;
  if (typeof Store !== "function") {
    if (process.env.CI === "true") {
      assert.fail("CI must build and export NativeMessageCacheStore");
    }
    t.skip("Rust message-cache store addon is not built");
    return;
  }

  const fs = require("node:fs");
  const os = require("node:os");
  const path = require("node:path");
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "jt-message-cache-store-"));
  const file = path.join(directory, "cache.json");
  fs.writeFileSync(file, JSON.stringify({
    first: { timestamp: 1, body: "A" },
    second: { timestamp: 2, body: "B" }
  }));
  try {
    const store = new Store(file, 2);
    assert.equal(store.size(), 2);
    assert.equal(store.has("first"), true);
    assert.deepEqual(store.get("second"), { timestamp: 2, body: "B" });
    assert.deepEqual(store.keys(), ["first", "second"]);

    const evicted = store.set("first", { timestamp: 3, body: "A2" });
    assert.deepEqual(evicted, []);
    assert.deepEqual(store.keys(), ["second", "first"]);
    assert.deepEqual(store.get("first"), { timestamp: 3, body: "A2" });

    assert.deepEqual(store.set("third", { timestamp: 4, body: "C" }), ["second"]);
    assert.deepEqual(store.keys(), ["first", "third"]);
    assert.equal(store.delete("first"), true);
    assert.equal(store.delete("first"), false);
    assert.equal(store.size(), 1);
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("Rust message-cache store prunes second, millisecond and microsecond timestamps", t => {
  const native = require("../native");
  const Store = native.NativeMessageCacheStore;
  if (typeof Store !== "function") {
    t.skip("Rust message-cache store addon is not built");
    return;
  }

  const fs = require("node:fs");
  const os = require("node:os");
  const path = require("node:path");
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "jt-message-cache-prune-"));
  const file = path.join(directory, "cache.json");
  fs.writeFileSync(file, JSON.stringify({
    seconds: { timestamp: 10 },
    milliseconds: { timestamp: 20_000_000_000_000 },
    microseconds: { timestamp: 30_000_000_000_000_000 },
    recent: { timestamp: 90_000_000_000_000 }
  }));
  try {
    const store = new Store(file, 10);
    assert.deepEqual(store.pruneOlderThan(50_000_000_000_000), [
      "seconds", "milliseconds", "microseconds"
    ]);
    assert.deepEqual(store.keys(), ["recent"]);
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("Rust message-cache store enforces startup capacity without corrupting the source file", t => {
  const native = require("../native");
  const Store = native.NativeMessageCacheStore;
  if (typeof Store !== "function") {
    t.skip("Rust message-cache store addon is not built");
    return;
  }

  const fs = require("node:fs");
  const os = require("node:os");
  const path = require("node:path");
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "jt-message-cache-cap-"));
  const file = path.join(directory, "cache.json");
  const initial = { one: {}, two: {}, three: {} };
  fs.writeFileSync(file, JSON.stringify(initial));
  try {
    const store = new Store(file, 2);
    assert.deepEqual(store.keys(), ["two", "three"]);
    assert.deepEqual(store.startupEvictedKeys(), ["one"]);
    const stats = JSON.parse(store.stats());
    assert.equal(stats.startupEvicted, 1);
    assert.equal(JSON.parse(fs.readFileSync(file, "utf8")).one !== undefined, true,
      "constructor must not write a partially trimmed snapshot over the original file");
    assert.deepEqual(JSON.parse(store.exportSnapshot()), { two: {}, three: {} });
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("Rust message-cache mutation manager coalesces latest values and restores failed batches in FIFO", t => {
  const native = require("../native");
  const Queue = native.NativeMessageCacheMutationQueue;
  if (typeof Queue !== "function") {
    t.skip("Rust message-cache mutation manager addon is not built");
    return;
  }

  const queue = new Queue();
  assert.equal(queue.enqueue("upsert", "a", { value: 1 }), true);
  assert.equal(queue.enqueue("upsert", "b", { value: 2 }), true);
  assert.equal(queue.enqueue("upsert", "a", { value: 3 }), true);
  assert.equal(queue.len(), 2);
  assert.equal(queue.contains("a"), true);

  const first = JSON.parse(queue.takeBatch(1));
  assert.deepEqual(first, [{ key: "a", op: "upsert", value: { value: 3 } }]);
  assert.equal(queue.len(), 1);

  // Put a failed item back before the remaining FIFO queue. A fresh value
  // already waiting under the same key must not be overwritten by the retry.
  queue.enqueue("upsert", "b", { value: 4 });
  assert.equal(queue.enqueueFrontIfAbsent("upsert", "retry", { value: 5 }), true);
  assert.equal(queue.enqueueFrontIfAbsent("upsert", "b", { value: 99 }), false);
  const remaining = JSON.parse(queue.takeBatch(10));
  assert.deepEqual(remaining, [
    { key: "retry", op: "upsert", value: { value: 5 } },
    { key: "b", op: "upsert", value: { value: 4 } }
  ]);
  assert.equal(queue.len(), 0);
  assert.equal(queue.clear(), 0);
});

test("message-cache mutation queue keeps JavaScript fallback available when Rust is disabled", async () => {
  const { createNativeCacheMutationQueue } = require("../utils/messageCache");
  const writes = [];
  const writer = {
    stats() { return { available: true }; },
    mutateBatch(batch) { writes.push(batch); return true; }
  };
  const queue = createNativeCacheMutationQueue(writer, { batchSize: 8, native: false });
  queue.enqueue("upsert", "one", { value: 1 });
  queue.enqueue("upsert", "one", { value: 2 });
  assert.equal(queue.stats().backend, "javascript");
  assert.equal(await queue.flush(), true);
  assert.deepEqual(writes, [[{ key: "one", op: "upsert", value: { value: 2 } }]]);
});

test("message cache stores deletable group message identifiers and falls back to receive time", () => {
  const cliMsgId = `message-cache-test-${Date.now()}`;
  const event = {
    threadId: "cache-test-group",
    type: ThreadType.Group,
    data: {
      msgId: "cache-test-message",
      cliMsgId,
      uidFrom: "cache-test-user",
      idTo: "cache-test-group",
      ts: 0
    }
  };

  updateMessageCache(event);
  const cached = getMessageCache()[cliMsgId];

  try {
    assert.equal(cached.msgId, event.data.msgId);
    assert.equal(cached.cliMsgId, cliMsgId);
    assert.equal(cached.uidFrom, event.data.uidFrom);
    assert.equal(cached.threadId, event.threadId);
    assert.equal(cached.type, ThreadType.Group);
    assert.ok(cached.timestamp >= Date.now() - 1000, "missing source timestamp should use receive time");
  } finally {
    delete getMessageCache()[cliMsgId];
  }
});


test("message cache evicts oldest entries when its configured bound is exceeded", () => {
  const { enforceMessageCacheLimit } = require("../utils/messageCache");
  const cache = { oldest: { timestamp: 1 }, middle: { timestamp: 2 }, newest: { timestamp: 3 } };
  const removed = enforceMessageCacheLimit(cache, 2);
  assert.equal(removed, 1);
  assert.equal(Object.hasOwn(cache, "oldest"), false);
  assert.equal(Object.hasOwn(cache, "middle"), true);
  assert.equal(Object.hasOwn(cache, "newest"), true);
});

test("message cache remains unchanged while under its configured bound", () => {
  const { enforceMessageCacheLimit } = require("../utils/messageCache");
  const cache = { a: {}, b: {} };
  assert.equal(enforceMessageCacheLimit(cache, 2), 0);
  assert.deepEqual(Object.keys(cache), ["a", "b"]);
});


test("message cache hot updates do not scan all retained keys on every message", () => {
  const cacheModule = require("../utils/messageCache");
  const before = cacheModule.getMessageCacheStats().fullScans;
  const ids = [];

  try {
    for (let index = 0; index < 100; index++) {
      const cliMsgId = "message-cache-hotpath-" + process.pid + "-" + index;
      ids.push(cliMsgId);
      updateMessageCache({
        threadId: "cache-hotpath-group",
        type: ThreadType.Group,
        data: {
          msgId: "cache-hotpath-msg-" + index,
          cliMsgId,
          uidFrom: "cache-hotpath-user",
          idTo: "cache-hotpath-group",
          ts: Date.now()
        }
      });
    }

    const after = cacheModule.getMessageCacheStats();
    assert.equal(after.fullScans, before, "ordinary inserts under the cap must be O(1) and skip Object.keys()");
    assert.ok(after.entries >= 100);
    if (require("../native").NativeMessageCacheStore &&
        process.env.JT_RUST_MESSAGE_CACHE_STORE !== "0") {
      assert.equal(after.nativeReadStore.active, true,
        "native-enabled runs should read and mutate the Rust-owned message-cache store");
      const liveCache = cacheModule.getMessageCache();
      const liveKeys = new Set(Object.keys(liveCache));
      assert.ok(ids.every(id => liveKeys.has(id)),
        "the Rust-backed Proxy must retain Object.keys compatibility");
      assert.ok(ids.every(id => Object.hasOwn(liveCache, id)),
        "the Rust-backed Proxy must retain Object.hasOwn compatibility");
      assert.equal(liveCache["message-cache-definitely-missing"], undefined,
        "a missing key must keep ordinary JavaScript undefined semantics");
      const firstId = ids[0];
      assert.deepEqual(
        Object.getOwnPropertyDescriptor(liveCache, firstId)?.value,
        liveCache[firstId],
        "property descriptors should expose the current Rust-owned value"
      );
    }
  } finally {
    const cache = getMessageCache();
    for (const id of ids) delete cache[id];
  }
});


test("message cache periodic flush writes asynchronously and reports flush statistics", async () => {
  const cacheModule = require("../utils/messageCache");
  const cache = getMessageCache();
  const cliMsgId = "message-cache-async-flush-" + process.pid;
  updateMessageCache({
    threadId: "cache-async-flush-group",
    type: ThreadType.Group,
    data: {
      msgId: "cache-async-flush-message",
      cliMsgId,
      uidFrom: "cache-async-flush-user",
      idTo: "cache-async-flush-group",
      ts: Date.now()
    }
  });

  try {
    const before = cacheModule.getMessageCacheStats().asyncFlushCount;
    const pending = cacheModule.flushMessageCache();
    assert.equal(typeof pending?.then, "function", "flush should return an awaitable async write");
    assert.equal(await pending, true);
    const after = cacheModule.getMessageCacheStats();
    assert.equal(after.asyncFlushCount, before + 1);
    assert.equal(after.asyncFlushFailures >= 0, true);
    assert.ok(after.asyncFlushLastMs >= 0);
  } finally {
    delete cache[cliMsgId];
    await cacheModule.flushMessageCache();
  }
});

test("Rust message-cache sidecar persists updates outside the Node process", async t => {
  const fs = require("node:fs");
  const os = require("node:os");
  const path = require("node:path");
  const cacheModule = require("../utils/messageCache");
  const binary = cacheModule.resolveNativeCacheBinary();
  if (!fs.existsSync(binary)) {
    t.skip("Rust sidecar is built in CI/production images only");
    return;
  }

  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "jt-rust-cache-test-"));
  const file = path.join(dir, "message_cache.json");
  fs.writeFileSync(file, JSON.stringify({
    existing: { msgId: "old-message", cliMsgId: "existing" },
    removed: { msgId: "delete-me", cliMsgId: "removed" }
  }));

  const writer = cacheModule.createNativeCacheWriter(binary, file);
  assert.ok(writer, "native writer should start");
  try {
    writer.upsert("existing", { msgId: "new-message", cliMsgId: "existing" });
    writer.upsert("inserted", { msgId: "inserted-message", cliMsgId: "inserted" });
    writer.delete("removed");

    const result = await writer.flush();
    assert.equal(result.ok, true, result.error);
    assert.equal(result.fileSynced, true, "flush ACK must follow a synced temp file");
    assert.equal(result.directorySynced, process.platform !== "win32",
      "Unix flush ACK must include a parent-directory sync");
    assert.equal(result.durable, true, "flush ACK must confirm the exact snapshot is durable");
    assert.equal(result.dirty, false);
    assert.equal(result.persistedRevision, result.revision);
    assert.ok(result.revision >= 3, "each accepted mutation must advance the Rust revision");

    const saved = JSON.parse(fs.readFileSync(file, "utf8"));
    assert.equal(saved.existing.msgId, "new-message");
    assert.equal(saved.inserted.msgId, "inserted-message");
    assert.equal(Object.hasOwn(saved, "removed"), false);
    assert.equal(result.entries, 2);

    const clean = await writer.flush();
    assert.equal(clean.ok, true);
    assert.equal(clean.wrote, false, "a clean flush must not rewrite the JSON snapshot");
    assert.equal(clean.bytes, 0);
    assert.equal(clean.revision, result.revision);
    assert.equal(clean.persistedRevision, result.persistedRevision);
  } finally {
    await writer.close();
    fs.rmSync(dir, { recursive: true, force: true });
  }
});


test("Node Worker message-cache fallback applies batched mutations and writes JSON off-thread", async () => {
  const fs = require("node:fs");
  const os = require("node:os");
  const path = require("node:path");
  const cacheModule = require("../utils/messageCache");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "jt-node-cache-worker-"));
  const file = path.join(dir, "message_cache.json");
  fs.writeFileSync(file, JSON.stringify({
    existing: { msgId: "old", cliMsgId: "existing" },
    removed: { msgId: "remove", cliMsgId: "removed" }
  }));

  const writer = cacheModule.createNodeCacheWriter(file);
  assert.ok(writer, "Node worker fallback should start without the Rust sidecar");
  try {
    assert.equal(writer.mutateBatch([
      { key: "existing", op: "upsert", value: { msgId: "new", cliMsgId: "existing" } },
      { key: "inserted", op: "upsert", value: { msgId: "new-2", cliMsgId: "inserted" } },
      { key: "removed", op: "delete" }
    ]), true);

    const result = await writer.flush();
    assert.equal(result.ok, true, result.error);
    const saved = JSON.parse(fs.readFileSync(file, "utf8"));
    assert.equal(saved.existing.msgId, "new");
    assert.equal(saved.inserted.msgId, "new-2");
    assert.equal(Object.hasOwn(saved, "removed"), false);
    assert.equal(result.entries, 2);
  } finally {
    await writer.terminate();
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
