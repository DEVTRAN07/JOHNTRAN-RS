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

  const limited = new Map();
  for (let index = 0; index < 5025; index++) {
    cooldown.consumeCooldown({
      cooldowns: limited,
      commandName: "limited",
      userId: "user-" + index,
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

test("Rust cooldown manager is required for command cooldowns", t => {
  const diagnostics = cooldown.getNativeDiagnostics();
  if (!diagnostics.loaded) {
    t.skip("native domain-core addon is not built in this environment");
    return;
  }
  assert.equal(diagnostics.enabled, true);
  assert.equal(diagnostics.active, true);
});

test("Rust cooldown manager owns expiry, command/user isolation and FIFO capacity", t => {
  if (!cooldown.getNativeDiagnostics().active) {
    t.skip("Rust cooldown manager is unavailable");
    return;
  }
  const results = runFixtures();
  assert.deepEqual(results[0], [0, 3000, 0, 0, 0, 0]);
  assert.deepEqual(results[1], [59999, 0]);
});
