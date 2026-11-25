"use strict";

const nativeCore = require("../../../native");
const nativeManagers = new WeakMap();

const MAX_COOLDOWN_USERS = 5000;
const PRUNE_EVERY = 256;

/**
 * Retained as a compatibility utility for callers inspecting an old Map.
 * The live cooldown path below never calls this function: expiry, pruning,
 * FIFO eviction and decisions are owned by NativeCooldownManager in Rust.
 */
function pruneExpired(commandCooldowns, now, cooldownMs) {
  for (const [userId, lastUsed] of commandCooldowns) {
    if (!Number.isFinite(lastUsed) || now - lastUsed >= cooldownMs) {
      commandCooldowns.delete(userId);
    }
  }
}

function requireManager(cooldowns) {
  let manager = nativeManagers.get(cooldowns);
  if (manager) return manager;

  const diagnostics = nativeCore.getCooldownManagerDiagnostics?.() || {};
  if (!diagnostics.active || typeof nativeCore.NativeCooldownManager !== "function") {
    throw new Error(
      "Rust cooldown manager is required: " +
      (diagnostics.loadError || "native domain-core addon is unavailable")
    );
  }

  try {
    manager = new nativeCore.NativeCooldownManager();
    // Import any existing records once so a hot reload or legacy caller does
    // not accidentally reset active cooldowns during the migration.
    for (const [name, users] of cooldowns) {
      if (!(users instanceof Map)) continue;
      for (const [id, lastUsed] of users) {
        manager.consume(String(name), String(id), Infinity, Number(lastUsed));
      }
    }
  } catch (error) {
    throw new Error("Could not initialize Rust cooldown manager: " +
      (error?.message || error));
  }

  nativeManagers.set(cooldowns, manager);
  return manager;
}

/**
 * Consume a per-command/per-user cooldown slot.
 * Returns remaining milliseconds if blocked, otherwise zero.
 * The supplied Map is retained only as a stable compatibility identity; all
 * cooldown state lives in NativeCooldownManager.
 */
function consumeCooldown({ cooldowns, commandName, userId, cooldownMs, now = Date.now() } = {}) {
  if (!(Number(cooldownMs) > 0)) return 0;
  if (!(cooldowns instanceof Map)) throw new TypeError("cooldowns must be a Map");

  const timestamp = Number(now);
  if (!Number.isFinite(timestamp) || timestamp < 0) {
    throw new TypeError("cooldown timestamp must be a finite non-negative number");
  }
  const remaining = Number(requireManager(cooldowns).consume(
    String(commandName || ""),
    String(userId ?? ""),
    Number(cooldownMs),
    timestamp
  ));
  if (!Number.isFinite(remaining) || remaining < 0) {
    throw new TypeError("Rust cooldown manager returned an invalid remaining time");
  }
  return remaining;
}

function getCommandCooldownSize(cooldowns, commandName) {
  if (!(cooldowns instanceof Map)) throw new TypeError("cooldowns must be a Map");
  const manager = nativeManagers.get(cooldowns);
  return manager ? Number(manager.commandSize(String(commandName || ""))) || 0 : 0;
}

function getNativeDiagnostics() {
  return typeof nativeCore.getCooldownManagerDiagnostics === "function"
    ? nativeCore.getCooldownManagerDiagnostics()
    : { loaded: false, enabled: true, active: false };
}

module.exports = {
  consumeCooldown,
  pruneExpired,
  getCommandCooldownSize,
  MAX_COOLDOWN_USERS,
  PRUNE_EVERY,
  getNativeDiagnostics
};
