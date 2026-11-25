"use strict";

const nativeCore = require("../../../native");

/**
 * Rust owns the event subscription index and dispatch planning.
 * JavaScript only resolves Rust owner indexes back to loaded plugin objects and
 * invokes the legacy plugin contract (Zalo SDK / Canvas transport).
 */
const cache = new WeakMap();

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
      ignoreCommandMessages: module?.config?.ignoreCommandMessages === true,
      allowCommandMessages: module?.config?.allowCommandMessages === true,
      types: Array.isArray(module?.config?.event_type)
        ? module.config.event_type.map(type => typeof type === "string" ? type : null)
        : null
    })),
    commands: commandEntries.map(([name, module], owner) => ({
      owner,
      key: String(name || module?.config?.name || ""),
      hasHandleEvent: typeof module?.handleEvent === "function",
      ignoreCommandMessages: module?.config?.ignoreCommandMessages === true,
      allowCommandMessages: module?.config?.allowCommandMessages === true,
      eventTypes: Array.isArray(module?.config?.event_type)
        ? module.config.event_type.map(type => typeof type === "string" ? type : null)
        : null
    }))
  };

  const diagnostics = nativeCore.getEventRegistryDiagnostics?.() || {};
  if (!diagnostics.active || !diagnostics.persistentManagerActive) {
    throw new Error(
      "Rust event registry is required but unavailable: " +
      (diagnostics.lastError || diagnostics.loadError || "persistent native manager is not active")
    );
  }

  let nativeManager;
  try {
    nativeManager = new nativeCore.NativeEventRegistryManager(JSON.stringify(payload));
  } catch (error) {
    throw new Error("Could not initialize Rust event registry: " + (error?.message || error));
  }

  const result = nativeCore.tryEventRegistryOperation(
    "event_registry_build_index",
    [JSON.stringify(payload)]
  );
  if (!result?.used || typeof result.value !== "string") {
    const status = nativeCore.getEventRegistryDiagnostics?.() || {};
    throw new Error(
      "Rust event registry index is unavailable: " +
      (status.lastError || status.loadError || "native operation failed")
    );
  }

  let parsed;
  try { parsed = JSON.parse(result.value); }
  catch (error) {
    throw new Error("Rust event registry returned invalid JSON: " + error.message);
  }
  if (!Array.isArray(parsed?.eventHandlers) || !Array.isArray(parsed?.commandHandlers)) {
    throw new TypeError("Rust event registry returned an invalid index schema");
  }

  const eventHandlers = new Map();
  for (const bucket of parsed.eventHandlers) {
    if (typeof bucket?.type !== "string" || !Array.isArray(bucket.owners)) continue;
    const handlers = [];
    for (const value of bucket.owners) {
      const owner = Number(value);
      if (!Number.isInteger(owner) || owner < 0 || owner >= eventEntries.length) continue;
      const [name, module] = eventEntries[owner];
      handlers.push({
        owner,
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
      owner,
      name,
      module,
      eventTypes,
      key: typeof item.key === "string"
        ? item.key
        : String(name || module?.config?.name || "").toLowerCase()
    });
  }

  return { eventHandlers, commandHandlers, eventEntries, commandEntries, nativeManager };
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

function classifyEvent({
  eventType,
  isGroupThreadType = false,
  eventDataIsGroup = false,
  isSelfMessage = false,
  eventDataIsSelf = false
} = {}) {
  const result = nativeCore.tryEventRegistryOperation(
    "event_registry_classify_event",
    [
      String(eventType || ""),
      isGroupThreadType === true,
      eventDataIsGroup === true,
      isSelfMessage === true,
      eventDataIsSelf === true
    ]
  );
  if (!result?.used || !Array.isArray(result.value) ||
      result.value.length < 2 ||
      typeof result.value[0] !== "boolean" ||
      typeof result.value[1] !== "boolean") {
    const status = nativeCore.getEventRegistryDiagnostics?.() || {};
    throw new Error(
      "Rust event registry classification is required: " +
      (status.lastError || status.loadError || "native event registry is unavailable")
    );
  }
  return { isGroupEvent: result.value[0], onlyAnti: result.value[1] };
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
  const registry = getEventRegistry(events, commands);
  const isCommandMessage = dispatchOptions.isCommandMessage === true;
  const plan = dispatchOptions.onlyAnti === true
    ? registry.nativeManager.planDispatchOnlyAnti(
        String(eventType || ""),
        dispatchOptions.allowOnlyAnti === true
      )
    : registry.nativeManager.planDispatch(
        String(eventType || ""),
        isCommandMessage,
        dispatchOptions.skipTopchatCounter === true,
        dispatchOptions.skipGameConsumers === true,
        dispatchOptions.skipAnti === true,
        dispatchOptions.skipGuard === true
      );
  if (!Array.isArray(plan?.events) || !Array.isArray(plan?.commands)) {
    throw new TypeError("Rust event registry returned an invalid dispatch plan");
  }

  const selectedEventEntries = plan.events
    .map(owner => Number(owner))
    .filter(owner => Number.isInteger(owner) && owner >= 0 && owner < registry.eventEntries.length)
    .map(owner => {
      const [name, module] = registry.eventEntries[owner];
      return { name, module };
    });
  const commandEntriesByOwner = new Map(registry.commandHandlers.map(entry => [entry.owner, entry]));
  const selectedCommandEntries = plan.commands
    .map(owner => Number(owner))
    .filter(owner => Number.isInteger(owner) && commandEntriesByOwner.has(owner))
    .map(owner => commandEntriesByOwner.get(owner));

  for (const entry of selectedEventEntries) {
    Promise.resolve()
      .then(() => onEventModule?.(entry.module, entry.name))
      .catch(error => onError(error, "event", entry.name));
  }
  for (const entry of selectedCommandEntries) {
    Promise.resolve()
      .then(() => onCommandModule?.(entry.module, entry.name))
      .catch(error => onError(error, "command", entry.name));
  }

  return { eventModules: selectedEventEntries.length, commandModules: selectedCommandEntries.length };
}

module.exports = {
  buildRegistry,
  getEventRegistry,
  invalidateEventRegistry,
  dispatchEvent,
  classifyEvent,
  getNativeDiagnostics: nativeCore.getEventRegistryDiagnostics
};
