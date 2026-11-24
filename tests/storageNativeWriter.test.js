"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const native = require("../native");

function tempStore() {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "johntran-native-writer-"));
  return { directory, file: path.join(directory, "store.json") };
}

test("Rust JSON writer owns load, mutation, count, serialization and atomic flush", t => {
  const diagnostics = native.getStorageSchemaDiagnostics?.();
  if (!diagnostics?.active || typeof native.NativeJsonStoreWriter !== "function") {
    t.skip("Rust JSON writer manager is not built or has been explicitly disabled");
    return;
  }
  const { directory, file } = tempStore();
  const temporary = file + ".worker.tmp";
  try {
    fs.writeFileSync(file, JSON.stringify({
      Users: { legacy: { data: { balance: 10 }, extra: true } },
      Threads: { group: { data: { bot_enabled: true } } }
    }), "utf8");
    const writer = new native.NativeJsonStoreWriter(file, [
      "Users", "Threads", "Metrics", "BotStats", "MediaCache"
    ]);
    assert.equal(writer.entryCount(), 5);
    writer.applySet("Users", "fresh", { data: { balance: 99 }, source: "rust" });
    writer.applyDelete("Threads", "group");
    assert.equal(writer.flush(temporary), true);
    assert.equal(fs.existsSync(temporary), false);
    const saved = JSON.parse(fs.readFileSync(file, "utf8"));
    assert.equal(saved.Users.legacy.extra, true);
    assert.equal(saved.Users.fresh.data.balance, 99);
    assert.equal(saved.Users.fresh.source, "rust");
    assert.equal(saved.Threads.group, undefined);
    assert.deepEqual(saved.Metrics, {});
    assert.deepEqual(saved.BotStats, {});
    assert.deepEqual(saved.MediaCache, {});
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("Rust JSON writer applies mutation envelopes and validates their protocol in Rust", t => {
  const diagnostics = native.getStorageSchemaDiagnostics?.();
  if (!diagnostics?.active || typeof native.NativeJsonStoreWriter !== "function") {
    t.skip("Rust JSON writer manager is not built or has been explicitly disabled");
    return;
  }
  const { directory, file } = tempStore();
  try {
    const writer = new native.NativeJsonStoreWriter(file, ["Users", "Threads"]);
    assert.equal(writer.applyMutation({
      op: "set",
      table: "Users",
      key: "one",
      sequence: 1,
      record: { balance: 10 }
    }), true);
    assert.equal(writer.revision(), 1);
    assert.equal(writer.applyMutation({
      op: "set",
      table: "Users",
      key: "stale",
      sequence: 1,
      record: { balance: 99 }
    }), false);
    assert.equal(writer.applyMutation({
      op: "delete",
      table: "Users",
      key: "one",
      sequence: 2
    }), true);
    assert.equal(writer.revision(), 2);
    assert.throws(() => writer.applyMutation({
      op: "rename",
      table: "Users",
      key: "one",
      sequence: 3
    }), /unsupported operation/);
    assert.throws(() => writer.applyMutation({
      op: "set",
      table: "",
      key: "one",
      sequence: 3,
      record: {}
    }), /invalid mutation table/);
    assert.throws(() => writer.applyMutation({
      op: "set",
      table: "Users",
      key: "bad-sequence",
      sequence: 2.5,
      record: {}
    }), /safe integer/);
    assert.equal(writer.exportSnapshot().includes('"one"'), false);
    assert.equal(writer.exportSnapshot().includes('"stale"'), false);
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("Rust JSON writer applies sequenced mutations and advances persisted revision only after flush", t => {
  const diagnostics = native.getStorageSchemaDiagnostics?.();
  if (!diagnostics?.active || typeof native.NativeJsonStoreWriter !== "function") {
    t.skip("Rust JSON writer manager is not built or has been explicitly disabled");
    return;
  }

  const { directory, file } = tempStore();
  const temporary = file + ".worker.tmp";
  try {
    const writer = new native.NativeJsonStoreWriter(file, ["Users"]);
    assert.equal(writer.revision(), 0);
    assert.equal(writer.persistedRevision(), 0);

    assert.equal(writer.applySetSequenced("Users", "one", { balance: 10 }, 5), true);
    assert.equal(writer.revision(), 5);
    assert.equal(writer.applySetSequenced("Users", "stale", { balance: 99 }, 5), false);
    assert.equal(writer.applyDeleteSequenced("Users", "one", 4), false);
    assert.equal(writer.applyDeleteSequenced("Users", "one", 7), true);
    assert.equal(writer.applySetSequenced("Users", "latest", { balance: 42 }, 8), true);
    assert.equal(writer.revision(), 8);
    assert.equal(writer.persistedRevision(), 0);

    assert.equal(writer.flush(temporary), true);
    assert.equal(writer.persistedRevision(), 8);
    const persisted = JSON.parse(fs.readFileSync(file, "utf8"));
    assert.equal(persisted.Users.one, undefined);
    assert.deepEqual(persisted.Users.latest, { balance: 42 });
    assert.equal(persisted.Users.stale, undefined);
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("Rust JSON writer FIFO queue preserves monotonic tickets and queue order", t => {
  const Queue = native.NativeJsonWriterQueue;
  if (typeof Queue !== "function") {
    t.skip("Rust JSON writer queue addon is not built");
    return;
  }

  const queue = new Queue();
  assert.equal(queue.isEmpty(), true);
  assert.equal(queue.len(), 0);
  assert.equal(queue.pop(), 0);
  assert.equal(queue.beginDrain(), false);
  assert.equal(queue.push(), 1);
  assert.equal(queue.push(), 2);
  assert.equal(queue.push(), 3);
  assert.equal(queue.len(), 3);
  assert.equal(queue.beginDrain(), true);
  assert.equal(queue.isDraining(), true);
  assert.equal(queue.beginDrain(), false);
  assert.equal(queue.pop(), 1);
  assert.equal(queue.pop(), 2);
  assert.equal(queue.pop(), 3);
  assert.equal(queue.pop(), 0);
  assert.equal(queue.finishDrain(), false);
  assert.equal(queue.isDraining(), false);
  assert.equal(queue.isEmpty(), true);
  assert.equal(queue.push(), 4);
  assert.equal(queue.clear(), 1);
  assert.equal(queue.isEmpty(), true);
  assert.equal(queue.beginDrain(), false);
});

test("Rust JSON writer queue stores mutation payloads in Rust and drains FIFO", t => {
  const Queue = native.NativeJsonWriterQueue;
  if (typeof Queue !== "function" ||
      typeof Queue.prototype?.pushMutation !== "function" ||
      typeof Queue.prototype?.popMutation !== "function") {
    t.skip("Rust payload-owning JSON writer queue addon is not built");
    return;
  }

  const queue = new Queue();
  const first = {
    op: "set", table: "Users", key: "u1", sequence: 1,
    record: { data: { balance: 10 } }
  };
  const second = { op: "delete", table: "Threads", key: "g1", sequence: 2 };

  assert.equal(queue.pushMutation(first), 1);
  assert.equal(queue.pushMutation(second), 2);
  assert.equal(queue.len(), 2);
  assert.equal(queue.beginDrain(), true);
  const one = JSON.parse(queue.popMutation());
  const two = JSON.parse(queue.popMutation());
  assert.equal(one.ticket, 1);
  assert.deepEqual(one.message, first);
  assert.equal(two.ticket, 2);
  assert.deepEqual(two.message, second);
  assert.equal(queue.popMutation(), "");
  assert.equal(queue.finishDrain(), false);
});

test("Rust JSON writer coordinator owns mutation sequences and durable acknowledgements", t => {
  const Coordinator = native.NativeJsonWriterCoordinator;
  if (typeof Coordinator !== "function") {
    t.skip("Rust JSON writer coordinator addon is not built");
    return;
  }

  const coordinator = new Coordinator();
  assert.equal(coordinator.revision(), 0);
  assert.equal(coordinator.persistedRevision(), 0);
  assert.equal(coordinator.isPending(), false);
  assert.equal(coordinator.nextSequence(), 1);
  assert.equal(coordinator.nextSequence(), 2);
  assert.equal(coordinator.nextSequence(), 3);
  assert.equal(coordinator.isPending(), true);
  assert.equal(coordinator.markPersisted(2), true);
  assert.equal(coordinator.persistedRevision(), 2);
  assert.equal(coordinator.isPending(), true);
  assert.equal(coordinator.markPersisted(1), true);
  assert.equal(coordinator.persistedRevision(), 2);
  assert.equal(coordinator.markPersisted(4), false);
  assert.equal(coordinator.markPersisted(-1), false);
  assert.equal(coordinator.markPersisted(2.5), false);
  assert.equal(coordinator.markPersisted(3), true);
  assert.equal(coordinator.isPending(), false);
});

test("Rust JSON writer flushThrough enforces a durable revision barrier", t => {
  const diagnostics = native.getStorageSchemaDiagnostics?.();
  if (!diagnostics?.active || typeof native.NativeJsonStoreWriter !== "function") {
    t.skip("Rust JSON writer manager is not built or has been explicitly disabled");
    return;
  }

  const { directory, file } = tempStore();
  const temporary = file + ".worker.tmp";
  try {
    const writer = new native.NativeJsonStoreWriter(file, ["Users"]);
    assert.equal(writer.applySetSequenced("Users", "one", { balance: 10 }, 5), true);
    assert.equal(writer.flushThrough(6, temporary), false);
    assert.equal(writer.persistedRevision(), 0);
    assert.equal(fs.existsSync(file), false);

    assert.equal(writer.flushThrough(5, temporary), true);
    assert.equal(writer.persistedRevision(), 5);
    assert.equal(JSON.parse(fs.readFileSync(file, "utf8")).Users.one.balance, 10);

    assert.equal(writer.applySetSequenced("Users", "two", { balance: 20 }, 6), true);
    // A barrier for revision 5 is already durable; it must not claim revision 6.
    assert.equal(writer.flushThrough(5, temporary), true);
    assert.equal(writer.persistedRevision(), 5);
    assert.equal(writer.flushThrough(6, temporary), true);
    assert.equal(writer.persistedRevision(), 6);
    assert.equal(JSON.parse(fs.readFileSync(file, "utf8")).Users.two.balance, 20);

    assert.throws(() => writer.flushThrough(-1, temporary), /non-negative integer/);
    assert.throws(() => writer.flushThrough(1.5, temporary), /non-negative integer/);
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("Rust JSON writer scheduler preserves debounce and retry backoff boundaries", t => {
  const Scheduler = native.NativeJsonWriterScheduler;
  if (typeof Scheduler !== "function") {
    t.skip("Rust JSON writer scheduler addon is not built");
    return;
  }

  const scheduler = new Scheduler(400, 1_000, 5_000);
  assert.equal(scheduler.scheduleDebounce(100), 400);
  assert.equal(scheduler.scheduleDebounce(250), 250);
  assert.equal(scheduler.takeIfDue(499), false);
  assert.equal(scheduler.remainingDelay(499), 1);
  assert.equal(scheduler.takeIfDue(500), true);

  const retry = new Scheduler(400, 1_000, 5_000);
  assert.equal(retry.scheduleDebounce(100), 400);
  assert.equal(retry.scheduleRetry(150), 1_000);
  assert.equal(retry.remainingDelay(150), 1_000);
  assert.equal(retry.takeIfDue(500), false);
  assert.equal(retry.takeIfDue(1_150), true);

  assert.equal(scheduler.scheduleRetry(1_000), 1_000);
  assert.equal(scheduler.scheduleRetry(1_100), 2_000);
  assert.equal(scheduler.retryCount(), 2);
  assert.equal(scheduler.takeIfDue(2_000), false);
  assert.equal(scheduler.takeIfDue(3_100), true);
  assert.equal(scheduler.scheduleRetry(3_100), 4_000);
  assert.equal(scheduler.takeIfDue(7_100), true);
  scheduler.flushSucceeded();
  assert.equal(scheduler.retryCount(), 0);
  assert.equal(scheduler.scheduleRetry(7_100), 1_000);
  scheduler.flushSucceeded();
  assert.equal(scheduler.remainingDelay(7_100), 0);
});

test("Rust JSON writer exports a snapshot for compatibility fallback", t => {
  const diagnostics = native.getStorageSchemaDiagnostics?.();
  if (!diagnostics?.active || typeof native.NativeJsonStoreWriter !== "function") {
    t.skip("Rust JSON writer manager is not built or has been explicitly disabled");
    return;
  }
  const { directory, file } = tempStore();
  try {
    const writer = new native.NativeJsonStoreWriter(file, ["Users"]);
    writer.applySet("Users", "one", { displayName: "One" });
    const saved = JSON.parse(writer.exportSnapshot());
    assert.equal(saved.Users.one.displayName, "One");
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("Rust JSON writer rejects malformed store schemas without rewriting input", t => {
  const diagnostics = native.getStorageSchemaDiagnostics?.();
  if (!diagnostics?.active || typeof native.NativeJsonStoreWriter !== "function") {
    t.skip("Rust JSON writer manager is not built or has been explicitly disabled");
    return;
  }
  const { directory, file } = tempStore();
  try {
    fs.writeFileSync(file, JSON.stringify({ Users: [] }), "utf8");
    assert.throws(() => new native.NativeJsonStoreWriter(file, ["Users"]));
    assert.deepEqual(JSON.parse(fs.readFileSync(file, "utf8")), { Users: [] });
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});
