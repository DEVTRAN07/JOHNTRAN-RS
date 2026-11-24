"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const native = require("../native");
const {
  createGameTimerScheduler,
  createSharedGameTimerScheduler,
  shutdownSharedGameTimerScheduler,
  enableRustGameTimerRuntime
} = require("../src/application/games/runtime/gameTimerScheduler");

function fakeClock() {
  let now = 10_000;
  let nextId = 1;
  const tasks = [];
  return {
    now: () => now,
    setNow(value) { now = value; },
    tasks,
    setTimeout(callback, delay) {
      const timer = { id: nextId++, delay, cleared: false, unref() {} };
      timer.callback = () => {
        timer.cleared = true;
        callback();
      };
      tasks.push(timer);
      return timer;
    },
    clearTimeout(timer) {
      if (timer) timer.cleared = true;
    }
  };
}

test("application bootstrap enables Rust game timer worker by default but honors opt-outs", () => {
  const defaultEnvironment = {};
  assert.equal(enableRustGameTimerRuntime(defaultEnvironment), true);
  assert.equal(defaultEnvironment.JT_RUST_GAME_TIMER_RUNTIME, "1");

  const explicitNode = { JT_RUST_GAME_TIMER_RUNTIME: "0" };
  assert.equal(enableRustGameTimerRuntime(explicitNode), false);
  assert.equal(explicitNode.JT_RUST_GAME_TIMER_RUNTIME, "0");

  const nativeDisabled = { JT_RUST_GAME_TIMERS: "0" };
  assert.equal(enableRustGameTimerRuntime(nativeDisabled), false);
  assert.equal(nativeDisabled.JT_RUST_GAME_TIMER_RUNTIME, undefined);

  const explicitlyEnabled = {
    JT_RUST_GAME_TIMERS: "1",
    JT_RUST_GAME_TIMER_RUNTIME: "1"
  };
  assert.equal(enableRustGameTimerRuntime(explicitlyEnabled), true);
});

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
    assert.equal(scheduler.stats().armed, 1, "all game deadlines share one physical Node wakeup");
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

test("game timer registry multiplexes many deadlines through one Node wakeup", t => {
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
    scheduler.schedule("group-a:turn", 12_000, () => calls.push("a"));
    scheduler.schedule("group-b:turn", 11_000, () => calls.push("b"));
    scheduler.schedule("group-c:lobby", 10_500, () => calls.push("c"));

    assert.equal(scheduler.stats().active, 3);
    assert.equal(scheduler.stats().armed, 1);
    assert.equal(clock.tasks.filter(timer => !timer.cleared).length, 1);

    const firstWake = clock.tasks.filter(timer => !timer.cleared).at(-1);
    assert.equal(firstWake.delay, 500);
    clock.setNow(10_500);
    firstWake.callback();
    assert.deepEqual(calls, ["c"]);
    assert.equal(scheduler.stats().active, 2);
    assert.equal(scheduler.stats().armed, 1);
    assert.equal(clock.tasks.filter(timer => !timer.cleared).length, 1);

    const secondWake = clock.tasks.filter(timer => !timer.cleared).at(-1);
    clock.setNow(11_000);
    secondWake.callback();
    assert.deepEqual(calls, ["c", "b"]);
    assert.equal(scheduler.stats().active, 1);

    const thirdWake = clock.tasks.filter(timer => !timer.cleared).at(-1);
    clock.setNow(12_000);
    thirdWake.callback();
    assert.deepEqual(calls, ["c", "b", "a"]);
    assert.equal(scheduler.stats().active, 0);
    assert.equal(scheduler.stats().armed, 0);
  } finally {
    scheduler.clear();
  }
});

test("Rust timer registry stays enabled when a due callback schedules another timer", t => {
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
    scheduler.schedule("due-a", 11_000, () => {
      calls.push("a");
      assert.equal(scheduler.schedule("future", 12_000, () => calls.push("future")), true);
    });
    scheduler.schedule("due-b", 11_000, () => calls.push("b"));

    const wake = clock.tasks.filter(timer => !timer.cleared).at(-1);
    assert.equal(scheduler.stats().armed, 1);
    clock.setNow(11_000);
    wake.callback();

    assert.deepEqual(calls, ["a", "b"]);
    assert.equal(scheduler.nativeEnabled, true,
      "all due tickets must be removed from both registries before callbacks run");
    assert.equal(scheduler.stats().active, 1);
    assert.equal(scheduler.stats().armed, 1);

    const nextWake = clock.tasks.filter(timer => !timer.cleared).at(-1);
    clock.setNow(12_000);
    nextWake.callback();
    assert.deepEqual(calls, ["a", "b", "future"]);
    assert.equal(scheduler.stats().active, 0);
  } finally {
    scheduler.clear();
  }
});

test("shared game timer adapter batches multiple deadlines and cancellations", t => {
  if (typeof native.NativeGameTimerScheduler !== "function") {
    t.skip("Rust game timer scheduler addon is not built");
    return;
  }

  const clock = fakeClock();
  const calls = [];
  const isolatedNative = Object.create(native);
  const scheduler = createSharedGameTimerScheduler("batch-test", isolatedNative, {
    now: clock.now,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout
  });
  try {
    assert.equal(scheduler.scheduleMany([
      { key: "sleepy", deadlineAt: 11_000, callback: () => calls.push("sleepy") },
      { key: "afraid", deadlineAt: 12_000, callback: () => calls.push("afraid") },
      { key: "expiry", deadlineAt: 13_000, callback: () => calls.push("expiry") }
    ]), true);
    assert.equal(scheduler.stats().active, 3);
    assert.equal(scheduler.stats().armed, 1);
    assert.equal(clock.tasks.filter(timer => !timer.cleared).length, 1);
    assert.deepEqual([...scheduler.timers.keys()].sort(), ["afraid", "expiry", "sleepy"]);

    assert.equal(scheduler.cancelMany(["sleepy", "expiry", "sleepy", "missing"]), 2);
    assert.equal(scheduler.stats().active, 1);
    assert.deepEqual([...scheduler.timers.keys()], ["afraid"]);
    assert.equal(scheduler.stats().armed, 1);

    clock.setNow(12_000);
    clock.tasks.filter(timer => !timer.cleared).at(-1).callback();
    assert.deepEqual(calls, ["afraid"]);
    assert.equal(scheduler.stats().active, 0);
    assert.equal(scheduler.timers.size, 0);
  } finally {
    scheduler.clear();
    shutdownSharedGameTimerScheduler(isolatedNative);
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
  assert.equal(scheduler.stats().armed, 1);
  clock.setNow(11_500);
  handle.callback();
  assert.deepEqual(calls, ["fallback"]);
  assert.equal(scheduler.stats().active, 0);
  scheduler.clear();
});

const samGame = require("../src/application/games/services/samService");
const samEngine = require("../core/games/samEngine");
const tlmnGame = require("../src/application/games/services/tlmnService");

test("Sâm service uses Rust timer registry for turn and lobby deadlines", async t => {
  if (!samGame.getNativeDiagnostics?.().active) {
    t.skip("Rust Sâm service addon is not active");
    return;
  }

  const originalNow = Date.now;
  const originalSetTimeout = global.setTimeout;
  const originalClearTimeout = global.clearTimeout;
  let now = 50_000;
  const scheduled = [];
  Date.now = () => now;
  global.setTimeout = (callback, delay) => {
    const handle = { callback, delay, cleared: false, unref() {} };
    scheduled.push(handle);
    return handle;
  };
  global.clearTimeout = handle => { if (handle) handle.cleared = true; };

  const turnThread = "sam-rust-timer-turn-" + originalNow();
  const lobbyThread = "sam-rust-timer-lobby-" + originalNow();
  const originalDetector = samEngine.detectWhiteHand;
  let turnCallbacks = 0;
  let lobbyCallbacks = 0;

  try {
    samEngine.detectWhiteHand = () => null;
    assert.equal(samGame.create(turnThread, { uid: "a", name: "A" }, { id: "92101" }).ok, true);
    assert.equal(samGame.join(turnThread, "92101", { uid: "b", name: "B" }).ok, true);
    const started = samGame.start(turnThread, "a", () => 0.32);
    assert.equal(started.ok, true);
    assert.equal(samGame.watchTurn(turnThread, () => { turnCallbacks++; }, 1000), true);

    const turnHandle = scheduled.at(-1);
    assert.equal(turnHandle.delay, 1000);
    const deadline = now + 1000;
    now = deadline;
    turnHandle.callback();
    await Promise.resolve();
    assert.equal(turnCallbacks, 1);

    assert.equal(samGame.create(lobbyThread, { uid: "host", name: "Host" }, { id: "92102" }).ok, true);
    assert.equal(samGame.watchLobby(lobbyThread, () => { lobbyCallbacks++; }, 1200), true);
    const lobbyHandle = scheduled.at(-1);
    assert.equal(lobbyHandle.delay, 1200);
    now += 1200;
    lobbyHandle.callback();
    await Promise.resolve();
    assert.equal(lobbyCallbacks, 1);
  } finally {
    samEngine.detectWhiteHand = originalDetector;
    samGame.removeRoom(turnThread);
    samGame.removeRoom(lobbyThread);
    Date.now = originalNow;
    global.setTimeout = originalSetTimeout;
    global.clearTimeout = originalClearTimeout;
  }
});

test("Tiến Lên service uses Rust timer registry for turn and lobby deadlines", async t => {
  if (!require("../native").getTlmnServiceDiagnostics?.().active) {
    t.skip("Rust Tiến Lên service addon is not active");
    return;
  }

  const originalNow = Date.now;
  const originalSetTimeout = global.setTimeout;
  const originalClearTimeout = global.clearTimeout;
  let now = 80_000;
  const scheduled = [];
  Date.now = () => now;
  global.setTimeout = (callback, delay) => {
    const handle = { callback, delay, cleared: false, unref() {} };
    scheduled.push(handle);
    return handle;
  };
  global.clearTimeout = handle => { if (handle) handle.cleared = true; };

  const turnThread = "tlmn-rust-timer-turn-" + originalNow();
  const lobbyThread = "tlmn-rust-timer-lobby-" + originalNow();
  let turnCallbacks = 0;
  let lobbyCallbacks = 0;

  try {
    const created = tlmnGame.create(turnThread, { uid: "a", name: "A" }, { code: "92103", now });
    assert.equal(created.ok, true);
    assert.equal(tlmnGame.join(turnThread, "92103", { uid: "b", name: "B" }).ok, true);
    assert.equal(tlmnGame.start(turnThread, "a", () => 0.37).ok, true);
    assert.equal(tlmnGame.watchTurn(turnThread, () => { turnCallbacks++; }, 1100), true);

    const turnHandle = scheduled.at(-1);
    assert.equal(turnHandle.delay, 1100);
    now += 1100;
    turnHandle.callback();
    await Promise.resolve();
    assert.equal(turnCallbacks, 1);

    const lobbyCreated = tlmnGame.create(lobbyThread, { uid: "host", name: "Host" }, { code: "92104", now });
    assert.equal(lobbyCreated.ok, true);
    assert.equal(tlmnGame.watchLobby(lobbyThread, () => { lobbyCallbacks++; }, 1300), true);
    const lobbyHandle = scheduled.at(-1);
    assert.equal(lobbyHandle.delay, 1300);
    now += 1300;
    lobbyHandle.callback();
    await Promise.resolve();
    assert.equal(lobbyCallbacks, 1);
  } finally {
    tlmnGame.removeRoom(turnThread);
    tlmnGame.removeRoom(lobbyThread);
    Date.now = originalNow;
    global.setTimeout = originalSetTimeout;
    global.clearTimeout = originalClearTimeout;
  }
});

test("game timer adapter can delegate wakeups to the Rust background runtime", async t => {
  if (typeof native.NativeGameTimerScheduler !== "function") {
    t.skip("Rust game timer scheduler addon is not built");
    return;
  }

  const scheduler = createGameTimerScheduler(native, { rustWake: true });
  let guard;
  try {
    assert.equal(scheduler.rustWakeEnabled, true);
    const finished = new Promise((resolve, reject) => {
      guard = setTimeout(() => reject(new Error("Rust-backed adapter timer did not fire")), 3000);
      assert.equal(scheduler.schedule("rust-adapter-wakeup", Date.now() + 40, () => resolve(true)), true);
    });
    assert.equal(await finished, true);
    assert.equal(scheduler.stats().wakeBackend, "rust");
    assert.equal(scheduler.stats().active, 0);
  } finally {
    if (guard) clearTimeout(guard);
    scheduler.shutdown();
  }
});

test("Caro, Sâm, Tiến Lên and Nối Từ share one Rust timer registry without key collisions", t => {
  if (typeof native.NativeGameTimerScheduler !== "function") {
    t.skip("Rust game timer scheduler addon is not built");
    return;
  }

  const originalRuntimeFlag = process.env.JT_RUST_GAME_TIMER_RUNTIME;
  const originalTimersFlag = process.env.JT_RUST_GAME_TIMERS;
  process.env.JT_RUST_GAME_TIMER_RUNTIME = "0";
  process.env.JT_RUST_GAME_TIMERS = "1";
  const clock = fakeClock();
  const isolatedNative = Object.create(native);
  const caro = createSharedGameTimerScheduler("caro", isolatedNative, {
    now: clock.now,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout
  });
  const sam = createSharedGameTimerScheduler("sam", isolatedNative);
  const tlmn = createSharedGameTimerScheduler("tlmn", isolatedNative);
  const noitu = createSharedGameTimerScheduler("command-noitu", isolatedNative);
  const calls = [];

  try {
    assert.equal(caro.schedule("same-group", 11_000, () => calls.push("caro")), true);
    assert.equal(sam.schedule("same-group", 11_000, () => calls.push("sam")), true);
    assert.equal(tlmn.schedule("same-group", 11_000, () => calls.push("tlmn")), true);
    assert.equal(noitu.schedule("same-group", 11_000, () => calls.push("noitu")), true);

    const activeWakeups = clock.tasks.filter(timer => !timer.cleared);
    assert.equal(activeWakeups.length, 1, "all games must share one real Node wakeup");
    assert.equal(caro.timers.has("same-group"), true);
    assert.equal(sam.timers.has("same-group"), true);
    assert.equal(tlmn.timers.has("same-group"), true);
    assert.equal(noitu.timers.has("same-group"), true);

    assert.equal(caro.cancel("same-group"), true);
    assert.equal(caro.timers.has("same-group"), false);
    assert.equal(sam.timers.has("same-group"), true);
    assert.equal(tlmn.timers.has("same-group"), true);
    assert.equal(noitu.timers.has("same-group"), true);

    clock.setNow(11_000);
    clock.tasks.filter(timer => !timer.cleared).at(-1).callback();
    assert.deepEqual(calls.sort(), ["noitu", "sam", "tlmn"]);
    assert.equal(sam.timers.has("same-group"), false);
    assert.equal(tlmn.timers.has("same-group"), false);
    assert.equal(noitu.timers.has("same-group"), false);
  } finally {
    caro.clear();
    sam.clear();
    tlmn.clear();
    noitu.clear();
    if (originalRuntimeFlag === undefined) delete process.env.JT_RUST_GAME_TIMER_RUNTIME;
    else process.env.JT_RUST_GAME_TIMER_RUNTIME = originalRuntimeFlag;
    if (originalTimersFlag === undefined) delete process.env.JT_RUST_GAME_TIMERS;
    else process.env.JT_RUST_GAME_TIMERS = originalTimersFlag;
  }
});

test("shared game timer services dispatch multiple namespaces through one Rust wake worker", async t => {
  if (typeof native.NativeGameTimerScheduler !== "function") {
    t.skip("Rust game timer scheduler addon is not built");
    return;
  }

  const runtimeFlag = process.env.JT_RUST_GAME_TIMER_RUNTIME;
  const schedulerFlag = process.env.JT_RUST_GAME_TIMERS;
  process.env.JT_RUST_GAME_TIMER_RUNTIME = "1";
  process.env.JT_RUST_GAME_TIMERS = "1";

  const isolatedNative = Object.create(native);
  const caro = createSharedGameTimerScheduler("caro", isolatedNative);
  const sam = createSharedGameTimerScheduler("sam", isolatedNative);
  const events = [];
  let guard;

  try {
    assert.equal(caro.stats().wakeBackend, "rust");
    assert.equal(sam.stats().wakeBackend, "rust");

    const completed = new Promise((resolve, reject) => {
      guard = setTimeout(() => reject(new Error("shared Rust game timer worker did not dispatch every namespace")), 3000);
      const check = () => {
        if (events.length === 2) {
          clearTimeout(guard);
          resolve();
        }
      };

      const caroDeadline = Date.now() + 60;
      const samDeadline = Date.now() + 110;
      assert.equal(caro.schedule("same-group", caroDeadline, () => {
        events.push({ namespace: "caro", deadlineAt: caroDeadline });
        check();
      }), true);
      assert.equal(sam.schedule("same-group", samDeadline, () => {
        events.push({ namespace: "sam", deadlineAt: samDeadline });
        check();
      }), true);
    });

    await completed;
    assert.deepEqual(events, [
      { namespace: "caro", deadlineAt: events[0].deadlineAt },
      { namespace: "sam", deadlineAt: events[1].deadlineAt }
    ]);
    assert.equal(events[0].deadlineAt < events[1].deadlineAt, true);
    assert.equal(caro.timers.size, 0);
    assert.equal(sam.timers.size, 0);
  } finally {
    if (guard) clearTimeout(guard);
    caro.clear();
    sam.clear();
    shutdownSharedGameTimerScheduler(isolatedNative);
    if (runtimeFlag === undefined) delete process.env.JT_RUST_GAME_TIMER_RUNTIME;
    else process.env.JT_RUST_GAME_TIMER_RUNTIME = runtimeFlag;
    if (schedulerFlag === undefined) delete process.env.JT_RUST_GAME_TIMERS;
    else process.env.JT_RUST_GAME_TIMERS = schedulerFlag;
  }
});
