"use strict";

const assert = require("node:assert/strict");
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
  assert.equal(scheduler.stats(), JSON.stringify({ active: 0, queued: 0 }));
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
