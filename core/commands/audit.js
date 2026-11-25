"use strict";

const nativeCore = require("../../native");

// Legacy implementation remains a guarded compatibility fallback for systems
// where the optional N-API addon has not been built yet.
function getPathValueFallback(config, keyPath) {
  return keyPath.split(".").reduce((obj, key) => (obj == null ? undefined : obj[key]), config);
}

function isMissingFallback(value) {
  if (value === undefined || value === null) return true;
  if (typeof value === "string") return value.trim() === "";
  if (Array.isArray(value)) return value.length === 0;
  if (typeof value === "boolean") return value === false;
  return false;
}

function commandStatusFallback(name, pluginConfig = {}, config = global.config || {}) {
  const requires = Array.isArray(pluginConfig.requires) ? pluginConfig.requires : [];
  const missing = [];
  const optional = [];

  for (const req of requires) {
    if (!req?.key) continue;
    const value = getPathValueFallback(config, req.key);
    if (isMissingFallback(value)) {
      (req.optional ? optional : missing).push(req.label || req.key);
    }
  }

  return {
    name,
    category: pluginConfig.category || "Khác",
    description: pluginConfig.description || "",
    role: pluginConfig.role || 0,
    usage: pluginConfig.usage || name,
    ready: missing.length === 0,
    missing,
    optionalMissing: optional
  };
}

function commandStatus(name, pluginConfig = {}) {
  const config = global.config || {};
  const result = nativeCore.tryCommandAuditOperation?.("command_status", {
    name,
    pluginConfig: pluginConfig || {},
    config
  });
  if (result?.used && result.value && typeof result.value === "object" &&
      typeof result.value.ready === "boolean") {
    return result.value;
  }
  return commandStatusFallback(name, pluginConfig || {}, config);
}

function getAllCommandStatus() {
  const config = global.config || {};
  const commands = global.client?.commands || new Map();
  const entries = Array.from(commands, ([name, plugin]) => ({
    name,
    config: plugin?.config || {}
  }));

  const nativeResult = nativeCore.tryCommandAuditOperation?.("build_statuses", {
    config,
    commands: entries
  });
  const list = nativeResult?.used && Array.isArray(nativeResult.value)
    ? nativeResult.value
    : entries.map(command => commandStatusFallback(command.name, command.config, config));

  // Keep the old compatibility shape: config is intentionally undefined and
  // therefore omitted by JSON serialization, but remains readable as a key.
  for (const item of list) item.config = undefined;
  return list.sort((a, b) => a.name.localeCompare(b.name));
}

function summarizeFallback(list) {
  return {
    total: list.length,
    ready: list.filter((command) => command.ready).length,
    blocked: list.filter((command) => !command.ready).length,
    blockedList: list.filter((command) => !command.ready)
      .map((command) => ({ name: command.name, missing: command.missing }))
  };
}

function summarize(list) {
  const rows = Array.isArray(list) ? list : [];
  const result = nativeCore.tryCommandAuditOperation?.("summarize", rows);
  if (result?.used && result.value && typeof result.value === "object" &&
      Number.isInteger(result.value.total) &&
      Array.isArray(result.value.blockedList)) {
    return result.value;
  }
  return summarizeFallback(rows);
}

module.exports = {
  getAllCommandStatus,
  summarize,
  commandStatus,
  getNativeDiagnostics: nativeCore.getCommandAuditDiagnostics,
  __test: {
    getPathValueFallback,
    isMissingFallback,
    commandStatusFallback,
    summarizeFallback
  }
};
