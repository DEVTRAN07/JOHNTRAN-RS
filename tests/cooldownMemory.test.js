"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const {
  consumeCooldown,
  pruneExpired,
  getCommandCooldownSize,
  MAX_COOLDOWN_USERS
} = require("../core/runtime/middleware/cooldown");

test("Rust cooldown blocks repeat use and allows use after expiration", t => {
  const cooldowns = new Map();
  assert.equal(consumeCooldown({
    cooldowns, commandName: "ping", userId: "u1", cooldownMs: 1000, now: 100
  }), 0);
  assert.equal(consumeCooldown({
    cooldowns, commandName: "ping", userId: "u1", cooldownMs: 1000, now: 400
  }), 700);
  assert.equal(consumeCooldown({
    cooldowns, commandName: "ping", userId: "u1", cooldownMs: 1000, now: 1100
  }), 0);
  assert.equal(cooldowns.size, 0, "JS Map is only an adapter identity; Rust owns live state");
});

test("legacy prune helper remains available for external Map maintenance", () => {
  const commandCooldowns = new Map([
    ["expired", 100],
    ["active", 950]
  ]);
  assert.equal(pruneExpired(commandCooldowns, 1000, 200), undefined);
  assert.equal(commandCooldowns.has("expired"), false);
  assert.equal(commandCooldowns.has("active"), true);
});

test("Rust cooldown manager never exceeds its configured user limit", t => {
  const diagnostics = require("../core/runtime/middleware/cooldown").getNativeDiagnostics();
  if (!diagnostics.active) {
    t.skip("Rust cooldown manager is unavailable");
    return;
  }
  const cooldowns = new Map();
  for (let index = 0; index < MAX_COOLDOWN_USERS + 25; index++) {
    consumeCooldown({
      cooldowns,
      commandName: "limited",
      userId: "user-" + index,
      cooldownMs: 60000,
      now: 1000
    });
  }
  assert.equal(getCommandCooldownSize(cooldowns, "limited"), MAX_COOLDOWN_USERS);
  assert.equal(consumeCooldown({
    cooldowns,
    commandName: "limited",
    userId: "user-25",
    cooldownMs: 60000,
    now: 1001
  }), 59999);
  assert.equal(consumeCooldown({
    cooldowns,
    commandName: "limited",
    userId: "user-24",
    cooldownMs: 60000,
    now: 1001
  }), 0);
});
