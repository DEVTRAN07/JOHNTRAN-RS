"use strict";

const nativeCore = require("../../../native");

/**
 * Cached event subscriptions for the legacy plugin contract.
 *
 * The registry preserves Map insertion order and the historical dispatch order:
 * event plugins first, then command modules exposing handleEvent().
 */
const cache = new WeakMap();

function buildRegistryFallback(eventEntries, commandEntries) {
  const eventHandlers = new Map();
  const commandHandlers = [];

  for (const [name, module] of eventEntries) {
    const types = module?.config?.event_type;
    if (!Array.isArray(types) || typeof module.run !== "function") continue;
    for (const type of types) {
      if (typeof type !== "string" || !type) continue;
      if (!eventHandlers.has(type)) eventHandlers.set(type, []);
      eventHandlers.get(type).push({ name, module, key: String(name || module?.config?.name || "").toLowerCase() });
    }
  }

  for (const [name, module] of commandEntries) {
    if (typeof module?.handleEvent === "function") {
      const configuredTypes = module?.config?.event_type;
      const eventTypes = Array.isArray(configuredTypes)
        ? new Set(configuredTypes.filter(type => typeof type === "string" && type))
        : null;
      commandHandlers.push({ name, module, eventTypes, key: String(name || module?.config?.name || "").toLowerCase() });
    }
  }
  return { eventHandlers, commandHandlers };
}

function buildRegistry(events, commands) {
  const eventEntries = events && typeof events[Symbol.iterator] === "function"
    ? [...events]
    : [];
  const commandEntries = commands && typeof commands[Symbol.iterator] === "function"
    ? [...commands]
    : [];

  const payload = {
    events: eventEntries.map(([name, module], owner) => ({
      owner,
      key: String(name || module?.config?.name || ""),
      hasRun: typeof module?.run === "function",
      types: Array.isArray(module?.config?.event_type)
        ? module.config.event_type.map(type => typeof type === "string" ? type : null)
        : null
    })),
    commands: commandEntries.map(([name, module], owner) => ({
      owner,
      key: String(name || module?.config?.name || ""),
      hasHandleEvent: typeof module?.handleEvent === "function",
      eventTypes: Array.isArray(module?.config?.event_type)
        ? module.config.event_type.map(type => typeof type === "string" ? type : null)
        : null
    }))
  };

  const native = nativeCore.tryEventRegistryOperation(
    "event_registry_build_index",
    [JSON.stringify(payload)]
  );
  if (native.used && typeof native.value === "string") {
    try {
      const parsed = JSON.parse(native.value);
      if (Array.isArray(parsed?.eventHandlers) && Array.isArray(parsed?.commandHandlers)) {
        const eventHandlers = new Map();
        for (const bucket of parsed.eventHandlers) {
          if (typeof bucket?.type !== "string" || !Array.isArray(bucket.owners)) continue;
          const handlers = [];
          for (const value of bucket.owners) {
            const owner = Number(value);
            if (!Number.isInteger(owner) || owner < 0 || owner >= eventEntries.length) continue;
            const [name, module] = eventEntries[owner];
            handlers.push({
              name,
              module,
              key: String(name || module?.config?.name || "").toLowerCase()
            });
          }
          eventHandlers.set(bucket.type, handlers);
        }

        const commandHandlers = [];
        for (const item of parsed.commandHandlers) {
          const owner = Number(item?.owner);
          if (!Number.isInteger(owner) || owner < 0 || owner >= commandEntries.length) continue;
          const [name, module] = commandEntries[owner];
          const eventTypes = Array.isArray(item.eventTypes)
            ? new Set(item.eventTypes.filter(type => typeof type === "string" && type))
            : null;
          commandHandlers.push({
            name,
            module,
            eventTypes,
            key: typeof item.key === "string"
              ? item.key
              : String(name || module?.config?.name || "").toLowerCase()
          });
        }
        return { eventHandlers, commandHandlers };
      }
    } catch {}
  }

  return buildRegistryFallback(eventEntries, commandEntries);
}

function getEventRegistry(events, commands) {
  if (!events || (typeof events !== "object" && typeof events !== "function")) {
    return buildRegistry(events, commands);
  }
  const cached = cache.get(events);
  if (cached && cached.commands === commands) return cached.registry;
  const registry = buildRegistry(events, commands);
  cache.set(events, { commands, registry });
  return registry;
}

function invalidateEventRegistry(events) {
  if (events && (typeof events === "object" || typeof events === "function")) {
    cache.delete(events);
  }
}

function dispatchEvent({
  events,
  commands,
  eventType,
  onEventModule,
  onCommandModule,
  onError = () => {},
  dispatchOptions = {}
} = {}) {
  // Always use the original event/command maps. Filtering temporary Maps here
  // would defeat the WeakMap cache and rebuild the full registry per command.
  const registry = getEventRegistry(events, commands);
  const eventEntries = registry.eventHandlers.get(eventType) || [];
  const isCommandMessage = dispatchOptions.isCommandMessage === true;
  const skipTopchatCounter = dispatchOptions.skipTopchatCounter === true;
  const skipGameConsumers = dispatchOptions.skipGameConsumers === true;
  const skipAntiHandler = dispatchOptions.skipAnti === true;
  const skipGuardHandler = dispatchOptions.skipGuard === true;

  let eventModules = 0;
  for (const entry of eventEntries) {
    const key = entry.key;
    if (skipTopchatCounter && key === "topchatcounter") continue;
    if (skipGameConsumers && (key === "noitu" || key === "tlmn")) continue;
    if (skipGuardHandler && key === "guard") continue;
    if (isCommandMessage && (
      entry.module?.config?.ignoreCommandMessages === true ||
      (key !== "guard" && entry.module?.config?.allowCommandMessages !== true)
    )) continue;

    eventModules++;
    Promise.resolve()
      .then(() => onEventModule?.(entry.module, entry.name))
      .catch((error) => onError(error, "event", entry.name));
  }

  let commandModules = 0;
  for (const entry of registry.commandHandlers) {
    if (entry.eventTypes && !entry.eventTypes.has(eventType)) continue;
    const key = entry.key;
    if (skipAntiHandler && key === "anti") continue;
    if (skipGameConsumers && (key === "noitu" || key === "tlmn")) continue;
    if (isCommandMessage && (
      entry.module?.config?.ignoreCommandMessages === true ||
      (key !== "anti" && entry.module?.config?.allowCommandMessages !== true)
    )) continue;

    commandModules++;
    Promise.resolve()
      .then(() => onCommandModule?.(entry.module, entry.name))
      .catch((error) => onError(error, "command", entry.name));
  }

  return { eventModules, commandModules };
}
module.exports = {
  buildRegistry,
  getEventRegistry,
  invalidateEventRegistry,
  dispatchEvent,
  getNativeDiagnostics: nativeCore.getEventRegistryDiagnostics,
  __test: { buildRegistryFallback }
};
