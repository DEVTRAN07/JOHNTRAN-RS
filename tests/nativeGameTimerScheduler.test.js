"use strict";

const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const test = require("node:test");
const native = require("../native");

test("Rust game timer scheduler orders deadlines and only releases due callbacks", t => {
  const Scheduler = native.NativeGameTimerScheduler;
  if (typeof Scheduler !== "function") {
    t.skip("Rust game timer scheduler addon is not built");
    return;
  }

  const scheduler = new Scheduler();
  scheduler.schedule("later", 1500);
  scheduler.schedule("first", 1100);
  scheduler.schedule("same-time-second", 1100);

  assert.equal(scheduler.nextDelay(1000), 100);
  assert.deepEqual(JSON.parse(scheduler.takeDue(1099)), []);
  const due = JSON.parse(scheduler.takeDue(1100));
  assert.deepEqual(due.map(item => item.key), ["first", "same-time-second"]);
  assert.equal(scheduler.nextDelay(1100), 400);
  assert.equal(scheduler.len(), 1);

  assert.deepEqual(JSON.parse(scheduler.takeDue(1500)).map(item => item.key), ["later"]);
  assert.equal(scheduler.nextDelay(1500), -1);
  assert.equal(scheduler.len(), 0);
});

test("Rust game timer scheduler replaces stale generations and cancels deadlines", t => {
  const Scheduler = native.NativeGameTimerScheduler;
  if (typeof Scheduler !== "function") {
    t.skip("Rust game timer scheduler addon is not built");
    return;
  }

  const scheduler = new Scheduler();
  const first = scheduler.schedule("room:turn", 1000);
  const latest = scheduler.schedule("room:turn", 2000);
  assert.ok(latest > first);
  assert.equal(scheduler.isPending("room:turn"), true);
  assert.equal(scheduler.nextDelay(1000), 1000);
  assert.deepEqual(JSON.parse(scheduler.takeDue(1500)), []);
  assert.equal(scheduler.cancel("room:turn"), true);
  assert.equal(scheduler.cancel("room:turn"), false);
  assert.equal(scheduler.nextDelay(1500), -1);
  assert.deepEqual(JSON.parse(scheduler.takeDue(5000)), []);
  assert.equal(scheduler.len(), 0);
});

test("Rust game timer scheduler atomically batches deadlines and deduplicates cancellation", t => {
  const Scheduler = native.NativeGameTimerScheduler;
  if (typeof Scheduler !== "function") {
    t.skip("Rust game timer scheduler addon is not built");
    return;
  }

  const scheduler = new Scheduler();
  const rows = JSON.parse(scheduler.scheduleBatch(JSON.stringify([
    { key: "batch:a", deadlineAt: 1300 },
    { key: "batch:b", deadlineAt: 1100 },
    { key: "batch:c", deadlineAt: 1200 }
  ])));
  assert.deepEqual(rows.map(row => row.key), ["batch:a", "batch:b", "batch:c"]);
  assert.ok(rows.every(row => Number.isSafeInteger(row.generation) && row.generation > 0));
  assert.equal(scheduler.len(), 3);
  assert.equal(scheduler.nextDelay(1000), 100);

  assert.throws(() => scheduler.scheduleBatch(JSON.stringify([
    { key: "batch:safe", deadlineAt: 1400 },
    { key: "batch:safe", deadlineAt: 1500 }
  ])), /duplicate keys/);
  assert.throws(() => scheduler.scheduleBatch(JSON.stringify([
    { key: "batch:safe", deadlineAt: 1400 },
    { key: "", deadlineAt: 1500 }
  ])), /key cannot be empty/);
  assert.equal(scheduler.len(), 3, "invalid batch must not partially write Rust state");
  assert.equal(scheduler.isPending("batch:safe"), false);

  assert.equal(scheduler.cancelBatch(JSON.stringify([
    "batch:a", "missing", "batch:b", "batch:a"
  ])), 2);
  assert.equal(scheduler.len(), 1);
  assert.equal(scheduler.isPending("batch:c"), true);
  assert.equal(scheduler.clear(), 1);
});

test("Rust game timer scheduler compacts repeated replacements and supports clear", t => {
  const Scheduler = native.NativeGameTimerScheduler;
  if (typeof Scheduler !== "function") {
    t.skip("Rust game timer scheduler addon is not built");
    return;
  }

  const scheduler = new Scheduler();
  for (let index = 0; index < 20_000; index++) {
    scheduler.schedule("same-key", 10_000 + index);
  }
  assert.equal(scheduler.len(), 1);
  assert.ok(scheduler.queuedCount() <= 66);
  const due = JSON.parse(scheduler.takeDue(30_000));
  assert.equal(due.length, 1);
  assert.equal(due[0].deadlineAt, 29_999);

  scheduler.schedule("a", 100);
  scheduler.schedule("b", 200);
  assert.equal(scheduler.clear(), 2);
  assert.equal(scheduler.len(), 0);
  assert.equal(scheduler.queuedCount(), 0);
  assert.deepEqual(JSON.parse(scheduler.stats()), {
    active: 0,
    queued: 0,
    wakeLoop: false
  });
});

test("Rust game timer scheduler rejects invalid timer keys and timestamps", t => {
  const Scheduler = native.NativeGameTimerScheduler;
  if (typeof Scheduler !== "function") {
    t.skip("Rust game timer scheduler addon is not built");
    return;
  }

  const scheduler = new Scheduler();
  assert.throws(() => scheduler.schedule("", 1), /key cannot be empty/);
  assert.throws(() => scheduler.schedule("bad", -1), /non-negative safe integer/);
  assert.throws(() => scheduler.schedule("bad", 1.5), /non-negative safe integer/);
  assert.throws(() => scheduler.nextDelay(Number.NaN), /non-negative safe integer/);
});

test("Rust game timer worker wakes JavaScript through a weak ThreadsafeFunction", async t => {
  const Scheduler = require("../native").NativeGameTimerScheduler;
  if (typeof Scheduler !== "function") {
    t.skip("Rust game timer scheduler addon is not built");
    return;
  }

  const scheduler = new Scheduler();
  let guard;
  try {
    const duePromise = new Promise((resolve, reject) => {
      guard = setTimeout(() => reject(new Error("Rust timer worker did not wake JavaScript")), 3000);
      assert.equal(scheduler.startWakeLoop(payload => resolve(JSON.parse(payload))), true);
    });

    const deadlineAt = Date.now() + 40;
    const generation = scheduler.schedule("rust-background-wake", deadlineAt);
    assert.ok(generation > 0);
    const due = await duePromise;
    assert.equal(due.length, 1);
    assert.equal(due[0].key, "rust-background-wake");
    assert.equal(due[0].deadlineAt, deadlineAt);
    assert.equal(due[0].generation, generation);
    assert.equal(scheduler.len(), 0);
    assert.equal(JSON.parse(scheduler.stats()).wakeLoop, true);
  } finally {
    if (guard) clearTimeout(guard);
    scheduler.stopWakeLoop();
    scheduler.clear();
  }
});

test("Rust game timer worker stops cleanly and can be started again", async t => {
  const Scheduler = require("../native").NativeGameTimerScheduler;
  if (typeof Scheduler !== "function") {
    t.skip("Rust game timer scheduler addon is not built");
    return;
  }

  const scheduler = new Scheduler();
  try {
    assert.equal(scheduler.startWakeLoop(() => {}), true);
    assert.equal(scheduler.startWakeLoop(() => {}), false);
    assert.equal(scheduler.stopWakeLoop(), true);
    assert.equal(scheduler.stopWakeLoop(), false);
    assert.equal(scheduler.startWakeLoop(() => {}), true);
    assert.equal(JSON.parse(scheduler.stats()).wakeLoop, true);
  } finally {
    scheduler.stopWakeLoop();
    scheduler.clear();
  }
});

test("idle Rust game timer worker does not keep the Node event loop alive", t => {
  if (typeof native.NativeGameTimerScheduler !== "function") {
    t.skip("Rust game timer scheduler addon is not built");
    return;
  }

  const nativeEntry = require.resolve("../native");
  const script = [
    "const addon = require(" + JSON.stringify(nativeEntry) + ");",
    "if (typeof addon.NativeGameTimerScheduler !== 'function') process.exit(2);",
    "const scheduler = new addon.NativeGameTimerScheduler();",
    "scheduler.startWakeLoop(() => {});"
  ].join("\n");
  const child = spawnSync(process.execPath, ["-e", script], {
    encoding: "utf8",
    timeout: 2000
  });

  assert.equal(child.error, undefined, child.error?.message || "child process failed to exit");
  assert.equal(child.status, 0, child.stderr || "idle Rust timer child exited unexpectedly");
});
