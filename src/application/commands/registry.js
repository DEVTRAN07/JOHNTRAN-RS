"use strict";

const nativeCore = require("../../../native");
const indexes = new WeakMap();

function buildIndexFallback(commands) {
  const aliases = new Map();
  const conflicts = new Map();

  for (const [, command] of commands) {
    const list = command?.config?.aliases;
    if (!Array.isArray(list)) continue;

    for (const alias of list) {
      if (typeof alias !== "string") continue;
      const key = alias.trim().toLowerCase();
      if (!key) continue;
      if (conflicts.has(key)) {
        conflicts.get(key).add(command);
      } else if (!aliases.has(key)) {
        aliases.set(key, command);
      } else {
        const existing = aliases.get(key);
        if (existing !== command) {
          aliases.delete(key);
          conflicts.set(key, new Set([existing, command]));
        }
      }
    }
  }
  return { aliases, conflicts, size: commands.size };
}

function buildIndex(commands) {
  const ownerIndexes = new Map();
  const owners = [];
  for (const [, command] of commands) {
    let owner = ownerIndexes.get(command);
    if (owner === undefined) {
      owner = owners.length;
      ownerIndexes.set(command, owner);
      owners.push({ command, aliases: [] });
    }
    const list = command?.config?.aliases;
    if (Array.isArray(list)) {
      owners[owner].aliases.push(...list.map(alias =>
        typeof alias === "string" ? alias : null
      ));
    }
  }

  const payload = owners.map((owner, index) => ({ owner: index, aliases: owner.aliases }));
  const native = nativeCore.tryCommandRegistryOperation(
    "command_registry_build_index",
    [JSON.stringify(payload)]
  );
  if (native.used && typeof native.value === "string") {
    try {
      const parsed = JSON.parse(native.value);
      if (Array.isArray(parsed?.aliases) && Array.isArray(parsed?.conflicts)) {
        const aliases = new Map();
        const conflicts = new Map();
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
        const index = { aliases, conflicts, size: commands.size };
        indexes.set(commands, index);
        return index;
      }
    } catch {}
  }

  const index = buildIndexFallback(commands);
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
  const direct = commands.get(key);
  if (direct) return direct;

  const index = getIndex(commands);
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
  getNativeDiagnostics: nativeCore.getCommandRegistryDiagnostics,
  __test: { buildIndexFallback }
};
