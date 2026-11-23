"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const cooldown = require("../core/runtime/middleware/cooldown");

function runFixtures() {
  const results = [];
  const cooldowns = new Map();
  const use = (commandName, userId, cooldownMs, now) =>
    cooldown.consumeCooldown({ cooldowns, commandName, userId, cooldownMs, now });

  results.push([
    use("stk", "u1", 5000, 10000),
    use("stk", "u1", 5000, 12000),
    use("stk", "u1", 5000, 15000),
    use("scl", "u1", 5000, 15000),
    use("stk", "u2", 5000, 15000),
    use("help", "u1", 0, 15000)
  ]);

  // Capacity behavior must preserve the insertion order of the JS Map:
  // the oldest 25 users are evicted after crossing the 5,000-user limit.
  const limited = new Map();
  for (let index = 0; index < 5025; index++) {
    cooldown.consumeCooldown({
      cooldowns: limited,
      commandName: "limited",
      userId: `user-${index}`,
      cooldownMs: 60000,
      now: 1000
    });
  }
  results.push([
    cooldown.consumeCooldown({
      cooldowns: limited,
      commandName: "limited",
      userId: "user-25",
      cooldownMs: 60000,
      now: 1001
    }),
    cooldown.consumeCooldown({
      cooldowns: limited,
      commandName: "limited",
      userId: "user-24",
      cooldownMs: 60000,
      now: 1001
    })
  ]);

  return results;
}

function withRustBackend(run) {
  const previous = process.env.JT_RUST_COOLDOWN_MANAGER;
  try {
    process.env.JT_RUST_COOLDOWN_MANAGER = "1";
    return run();
  } finally {
    if (previous === undefined) delete process.env.JT_RUST_COOLDOWN_MANAGER;
    else process.env.JT_RUST_COOLDOWN_MANAGER = previous;
  }
}

test("Rust cooldown manager remains opt-in until target-device benchmarks justify enabling it", t => {
  const previous = process.env.JT_RUST_COOLDOWN_MANAGER;
  try {
    delete process.env.JT_RUST_COOLDOWN_MANAGER;
    assert.equal(cooldown.getNativeDiagnostics().enabled, false);
    process.env.JT_RUST_COOLDOWN_MANAGER = "1";
    const diagnostics = cooldown.getNativeDiagnostics();
    if (!diagnostics.loaded) {
      t.skip("native domain-core addon is not built in this environment");
      return;
    }
    assert.equal(diagnostics.active, true);
  } finally {
    if (previous === undefined) delete process.env.JT_RUST_COOLDOWN_MANAGER;
    else process.env.JT_RUST_COOLDOWN_MANAGER = previous;
  }
});

test("Rust cooldown manager matches JS expiry, isolation, and FIFO capacity behavior", t => {
  if (!cooldown.getNativeDiagnostics().loaded) {
    t.skip("native domain-core addon is not built in this environment");
    return;
  }

  const previous = process.env.JT_RUST_COOLDOWN_MANAGER;
  try {
    process.env.JT_RUST_COOLDOWN_MANAGER = "0";
    const fallback = runFixtures();
    const rust = withRustBackend(runFixtures);
    assert.deepEqual(rust, fallback);
  } finally {
    if (previous === undefined) delete process.env.JT_RUST_COOLDOWN_MANAGER;
    else process.env.JT_RUST_COOLDOWN_MANAGER = previous;
  }
});

test("switching an existing cooldown Map to Rust preserves active entries", t => {
  if (!cooldown.getNativeDiagnostics().loaded) {
    t.skip("native domain-core addon is not built in this environment");
    return;
  }

  const previous = process.env.JT_RUST_COOLDOWN_MANAGER;
  try {
    const cooldowns = new Map();
    process.env.JT_RUST_COOLDOWN_MANAGER = "0";
    assert.equal(cooldown.consumeCooldown({
      cooldowns, commandName: "menu", userId: "u1", cooldownMs: 5000, now: 10000
    }), 0);

    process.env.JT_RUST_COOLDOWN_MANAGER = "1";
    assert.equal(cooldown.consumeCooldown({
      cooldowns, commandName: "menu", userId: "u1", cooldownMs: 5000, now: 12000
    }), 3000);
  } finally {
    if (previous === undefined) delete process.env.JT_RUST_COOLDOWN_MANAGER;
    else process.env.JT_RUST_COOLDOWN_MANAGER = previous;
  }
});
