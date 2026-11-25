"use strict";

const nativeCore = require("../../../native");
const indexes = new WeakMap();

function buildIndex(commands) {
  if (!(commands instanceof Map)) {
    throw new TypeError("Rust command registry requires a Map of commands");
  }

  const ownerIndexes = new Map();
  const owners = [];
  for (const [commandKey, command] of commands) {
    let owner = ownerIndexes.get(command);
    if (owner === undefined) {
      owner = owners.length;
      ownerIndexes.set(command, owner);
      owners.push({ command, names: [], aliases: [] });
    }
    owners[owner].names.push(typeof commandKey === "string" ? commandKey : null);
    const aliases = command?.config?.aliases;
    if (Array.isArray(aliases)) {
      owners[owner].aliases.push(...aliases.map(alias =>
        typeof alias === "string" ? alias : null
      ));
    }
  }

  const payload = owners.map((owner, index) => ({
    owner: index,
    names: owner.names,
    aliases: owner.aliases
  }));
  const result = nativeCore.tryCommandRegistryOperation(
    "command_registry_build_index",
    [JSON.stringify(payload)]
  );
  if (!result?.used || typeof result.value !== "string") {
    const status = nativeCore.getCommandRegistryDiagnostics?.() || {};
    throw new Error(
      "Rust command registry is required but unavailable: " +
      (status.lastError || status.loadError || "native addon is not active")
    );
  }

  let parsed;
  try { parsed = JSON.parse(result.value); }
  catch (error) {
    throw new Error("Rust command registry returned invalid JSON: " + error.message);
  }
  if (!Array.isArray(parsed?.directNames) ||
      !Array.isArray(parsed?.aliases) ||
      !Array.isArray(parsed?.conflicts)) {
    throw new TypeError("Rust command registry returned an invalid index schema");
  }

  const directNames = new Map();
  const aliases = new Map();
  const conflicts = new Map();
  for (const item of parsed.directNames) {
    const owner = Number(item?.owner);
    if (typeof item?.name === "string" &&
        Number.isInteger(owner) && owner >= 0 && owner < owners.length) {
      directNames.set(item.name, owners[owner].command);
    }
  }
  for (const item of parsed.aliases) {
    const owner = Number(item?.owner);
    if (typeof item?.alias === "string" &&
        Number.isInteger(owner) && owner >= 0 && owner < owners.length) {
      aliases.set(item.alias, owners[owner].command);
    }
  }
  for (const item of parsed.conflicts) {
    const ownerIndexes = Array.isArray(item?.owners) ? item.owners : [];
    const commandsForAlias = ownerIndexes
      .map(value => Number(value))
      .filter(owner => Number.isInteger(owner) && owner >= 0 && owner < owners.length)
      .map(owner => owners[owner].command);
    if (typeof item?.alias === "string" && commandsForAlias.length > 1) {
      conflicts.set(item.alias, new Set(commandsForAlias));
    }
  }

  const index = { directNames, aliases, conflicts, size: commands.size };
  indexes.set(commands, index);
  return index;
}

function invalidate(commands) {
  if (commands && typeof commands === "object") indexes.delete(commands);
}

function getIndex(commands) {
  let index = indexes.get(commands);
  if (!index || index.size !== commands.size) index = buildIndex(commands);
  return index;
}

function resolve(commands, name) {
  if (!(commands instanceof Map) || !name) return null;
  const key = String(name).toLowerCase();
  const index = getIndex(commands);

  // Rust resolves the exact command-map key first, then unambiguous aliases.
  const direct = index.directNames.get(key);
  if (direct) return direct;
  if (index.conflicts.has(key)) return null;
  return index.aliases.get(key) || null;
}

function getAliasConflicts(commands) {
  if (!(commands instanceof Map)) return [];
  const index = getIndex(commands);
  return [...index.conflicts.entries()].map(([alias, owners]) => ({
    alias,
    commands: [...owners]
      .map(command => command?.config?.name)
      .filter(name => typeof name === "string")
  }));
}

module.exports = {
  resolve,
  invalidate,
  buildIndex,
  getAliasConflicts,
  getNativeDiagnostics: nativeCore.getCommandRegistryDiagnostics
};
