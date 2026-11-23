"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const native = require("../native");
const { createGameTimerScheduler } = require("../src/application/games/runtime/gameTimerScheduler");

function fakeClock() {
  let now = 10_000;
  let nextId = 1;
  const tasks = [];
  return {
    now: () => now,
    setNow(value) { now = value; },
    tasks,
    setTimeout(callback, delay) {
      const timer = { id: nextId++, callback, delay, cleared: false, unref() {} };
      tasks.push(timer);
      return timer;
    },
    clearTimeout(timer) {
      if (timer) timer.cleared = true;
    }
  };
}

test("Caro timer adapter dispatches only Rust-confirmed due callbacks", t => {
  if (typeof native.NativeGameTimerScheduler !== "function") {
    t.skip("Rust game timer scheduler addon is not built");
    return;
  }

  const clock = fakeClock();
  const calls = [];
  const scheduler = createGameTimerScheduler(native, {
    now: clock.now,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout
  });
  try {
    assert.equal(scheduler.schedule("room:later", 12_000, () => calls.push("later")), true);
    assert.equal(scheduler.schedule("room:first", 11_000, () => calls.push("first")), true);

    const first = clock.tasks.find(timer => timer.delay === 1000);
    assert.ok(first);
    clock.setNow(11_000);
    first.callback();
    assert.deepEqual(calls, ["first"]);
    assert.equal(scheduler.stats().active, 1);

    const later = scheduler.timers.get("room:later");
    assert.ok(later);
    clock.setNow(12_000);
    later.callback();
    assert.deepEqual(calls, ["first", "later"]);
    assert.equal(scheduler.stats().active, 0);
  } finally {
    scheduler.clear();
  }
});

test("Caro timer adapter cancels stale handles and only dispatches the replacement", t => {
  if (typeof native.NativeGameTimerScheduler !== "function") {
    t.skip("Rust game timer scheduler addon is not built");
    return;
  }

  const clock = fakeClock();
  const calls = [];
  const scheduler = createGameTimerScheduler(native, {
    now: clock.now,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout
  });
  try {
    scheduler.schedule("room:turn", 11_000, () => calls.push("old"));
    const oldTimer = scheduler.timers.get("room:turn");
    scheduler.schedule("room:turn", 12_000, () => calls.push("new"));
    const newTimer = scheduler.timers.get("room:turn");
    assert.equal(oldTimer.cleared, true);
    assert.notEqual(oldTimer, newTimer);

    clock.setNow(11_000);
    oldTimer.callback();
    assert.deepEqual(calls, []);
    clock.setNow(12_000);
    newTimer.callback();
    assert.deepEqual(calls, ["new"]);
    assert.equal(scheduler.timers.has("room:turn"), false);
  } finally {
    scheduler.clear();
  }
});

test("Caro timer adapter retains the Node fallback when the Rust scheduler is unavailable", () => {
  const clock = fakeClock();
  const calls = [];
  const scheduler = createGameTimerScheduler({}, {
    now: clock.now,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout
  });
  assert.equal(scheduler.nativeEnabled, false);
  assert.equal(scheduler.schedule("fallback", 11_500, () => calls.push("fallback")), true);
  const handle = scheduler.timers.get("fallback");
  assert.equal(handle.delay, 1500);
  clock.setNow(11_500);
  handle.callback();
  assert.deepEqual(calls, ["fallback"]);
  assert.equal(scheduler.stats().active, 0);
  scheduler.clear();
});
