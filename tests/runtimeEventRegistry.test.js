"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const nativeCore = require("../native");
const {
  buildRegistry,
  getEventRegistry,
  invalidateEventRegistry,
  dispatchEvent
} = require("../core/runtime/eventRegistry");

test("Rust classifies group events and Anti-only self-undo in one result", t => {
  const registry = require("../src/application/events/registry");
  const diagnostics = registry.getNativeDiagnostics();
  if (!diagnostics.active) {
    t.skip("Rust event registry classifier is not built");
    return;
  }
  assert.deepEqual(registry.classifyEvent({
    eventType: "group_event"
  }), { isGroupEvent: true, onlyAnti: false });
  assert.deepEqual(registry.classifyEvent({
    eventType: "message", isGroupThreadType: true
  }), { isGroupEvent: true, onlyAnti: false });
  assert.deepEqual(registry.classifyEvent({
    eventType: "message", eventDataIsGroup: true
  }), { isGroupEvent: true, onlyAnti: false });
  assert.deepEqual(registry.classifyEvent({
    eventType: "undo", isSelfMessage: true
  }), { isGroupEvent: false, onlyAnti: true });
  assert.deepEqual(registry.classifyEvent({
    eventType: "undo", eventDataIsSelf: true
  }), { isGroupEvent: false, onlyAnti: true });
  assert.deepEqual(registry.classifyEvent({
    eventType: "undo"
  }), { isGroupEvent: false, onlyAnti: false });
});

test("event registry indexes event subscriptions and command event handlers", () => {
  const events = new Map([
    ["join", { config: { event_type: ["group_event", "message"] }, run() {} }],
    ["broken", { config: {}, run() {} }],
    ["no-run", { config: { event_type: ["message"] } }]
  ]);
  const commands = new Map([
    ["anti", { handleEvent() {} }],
    ["normal", { run() {} }]
  ]);
  const registry = buildRegistry(events, commands);
  assert.deepEqual(registry.eventHandlers.get("message").map(x => x.name), ["join"]);
  assert.deepEqual(registry.eventHandlers.get("group_event").map(x => x.name), ["join"]);
  assert.deepEqual(registry.commandHandlers.map(x => x.name), ["anti"]);
});

test("dispatch keeps event plugins before command handleEvent modules", async () => {
  const order = [];
  const events = new Map([
    ["first", { config: { event_type: ["reaction"] }, run() {} }],
    ["second", { config: { event_type: ["message"] }, run() {} }]
  ]);
  const commands = new Map([
    ["command-a", { handleEvent() {} }],
    ["command-b", { handleEvent() {} }]
  ]);

  const counts = dispatchEvent({
    events, commands, eventType: "reaction",
    onEventModule: async (_module, name) => { order.push(name); },
    onCommandModule: async (_module, name) => { order.push(name); },
    onError: error => { throw error; }
  });
  assert.deepEqual(counts, { eventModules: 1, commandModules: 2 });
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(order, ["first", "command-a", "command-b"]);
});

test("registry cache can be invalidated after hot reload", () => {
  const events = new Map([["old", { config: { event_type: ["message"] }, run() {} }]]);
  const commands = new Map();
  const before = getEventRegistry(events, commands);
  events.set("new", { config: { event_type: ["reaction"] }, run() {} });
  assert.equal(getEventRegistry(events, commands), before);
  invalidateEventRegistry(events);
  const after = getEventRegistry(events, commands);
  assert.notEqual(after, before);
  assert.equal(after.eventHandlers.get("reaction")[0].name, "new");
});

test("listener registration can be claimed only once per API instance", () => {
  const { claimListenerRegistration } = require("../core/listen");
  const api = {};
  assert.equal(claimListenerRegistration(api), true);
  assert.equal(claimListenerRegistration(api), false);
  assert.equal(claimListenerRegistration({}), true);
  assert.equal(claimListenerRegistration(null), false);
});

test("command event handlers run only for their declared event types", async () => {
  const called = [];
  const events = new Map();
  const commands = new Map([
    ["anti", { config: { event_type: ["message", "reaction", "undo", "group_event"] }, handleEvent() {} }],
    ["autodown", { config: { event_type: ["message"] }, handleEvent() {} }],
    ["autokick", { config: { event_type: ["message"] }, handleEvent() {} }],
    ["legacy", { handleEvent() {} }]
  ]);

  const reaction = dispatchEvent({
    events, commands, eventType: "reaction",
    onCommandModule: async (_module, name) => { called.push(name); }
  });
  assert.equal(reaction.commandModules, 2, "Anti and untyped legacy handlers match reaction");
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(called, ["anti", "legacy"]);

  called.length = 0;
  const message = dispatchEvent({
    events, commands, eventType: "message",
    onCommandModule: async (_module, name) => { called.push(name); }
  });
  assert.equal(message.commandModules, 4);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(called, ["anti", "autodown", "autokick", "legacy"]);
});

test("dispatch can skip Guard only when the listener confirmed its switch is OFF", async () => {
  const calls = [];
  const events = new Map([
    ["guard", {
      config: { name: "guard", event_type: ["message"], allowCommandMessages: true },
      run() {}
    }],
    ["custom", {
      config: { name: "custom", event_type: ["message"], allowCommandMessages: true },
      run() {}
    }]
  ]);
  const commands = new Map([
    ["anti", {
      config: { name: "anti", event_type: ["message"], allowCommandMessages: true },
      handleEvent() {}
    }]
  ]);

  const skipped = dispatchEvent({
    events, commands, eventType: "message",
    dispatchOptions: { isCommandMessage: true, skipGuard: true, skipAnti: true },
    onEventModule: async (_module, name) => calls.push(name),
    onCommandModule: async (_module, name) => calls.push(name)
  });
  assert.deepEqual(skipped, { eventModules: 1, commandModules: 0 });
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls, ["custom"]);

  calls.length = 0;
  const active = dispatchEvent({
    events, commands, eventType: "message",
    dispatchOptions: { isCommandMessage: true },
    onEventModule: async (_module, name) => calls.push(name),
    onCommandModule: async (_module, name) => calls.push(name)
  });
  assert.deepEqual(active, { eventModules: 2, commandModules: 1 });
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls, ["guard", "custom", "anti"]);
});

test("Rust event dispatch planner handles plugin and command owners in order", t => {
  const diagnostics = nativeCore.getEventRegistryDiagnostics();
  if (!diagnostics.active || !diagnostics.persistentManagerActive) {
    t.skip("Rust event-registry addon is not built");
    return;
  }

  const events = new Map([
    ["topchatcounter", { config: { event_type: ["message"], allowCommandMessages: true }, run() {} }],
    ["noitu", { config: { event_type: ["message"], allowCommandMessages: true }, run() {} }],
    ["guard", { config: { event_type: ["message"] }, run() {} }],
    ["custom", { config: { event_type: ["message", "reaction"], allowCommandMessages: true }, run() {} }],
    ["blocked", { config: { event_type: ["message"], ignoreCommandMessages: true, allowCommandMessages: true }, run() {} }]
  ]);
  const commands = new Map([
    ["anti", { config: { event_type: ["message"], allowCommandMessages: true }, handleEvent() {} }],
    ["noitu", { config: { event_type: ["message"], allowCommandMessages: true }, handleEvent() {} }],
    ["tlmn", { handleEvent() {} }],
    ["custom-command", { config: { event_type: ["message"], allowCommandMessages: true }, handleEvent() {} }],
    ["blocked-command", { config: { event_type: ["message"], ignoreCommandMessages: true, allowCommandMessages: true }, handleEvent() {} }],
    ["legacy", { handleEvent() {} }]
  ]);
  const called = [];
  const counts = dispatchEvent({
    events, commands, eventType: "message",
    dispatchOptions: {
      isCommandMessage: true,
      skipTopchatCounter: true,
      skipGameConsumers: true,
      skipAnti: true,
      skipGuard: true
    },
    onEventModule: async (_module, name) => called.push("event:" + name),
    onCommandModule: async (_module, name) => called.push("command:" + name)
  });
  assert.deepEqual(counts, { eventModules: 1, commandModules: 1 });
  return new Promise(resolve => setImmediate(resolve)).then(() => {
    assert.deepEqual(called, ["event:custom", "command:custom-command"]);
  });
});

test("persistent Rust event registry compiles once and survives cache reuse until invalidation", t => {
  if (typeof nativeCore.NativeEventRegistryManager !== "function") {
    t.skip("persistent Rust event registry addon is not built");
    return;
  }

  const events = new Map([
    ["guard", {
      config: { event_type: ["message"], allowCommandMessages: false },
      run() {}
    }],
    ["custom", {
      config: { event_type: ["message", "reaction"], allowCommandMessages: true },
      run() {}
    }]
  ]);
  const commands = new Map([
    ["anti", { config: { event_type: ["message"], allowCommandMessages: true }, handleEvent() {} }],
    ["legacy", { handleEvent() {} }]
  ]);

  const diagnostics = nativeCore.getEventRegistryDiagnostics();
  assert.equal(diagnostics.persistentManagerActive, true);
  const first = getEventRegistry(events, commands);
  assert.equal(typeof first.nativeManager?.planDispatch, "function");
  assert.equal(getEventRegistry(events, commands), first);

  const commandPlan = first.nativeManager.planDispatch("message", true, false, false, false, false);
  assert.deepEqual(commandPlan.events, [0, 1]);
  assert.deepEqual(commandPlan.commands, [0]);
  const legacyPlan = first.nativeManager.planDispatch("message", false, false, false, false, false);
  assert.deepEqual(legacyPlan.commands, [0, 1], "untyped legacy handlers still receive non-command events");

  events.set("extra", {
    config: { event_type: ["message"], allowCommandMessages: true },
    run() {}
  });
  assert.equal(getEventRegistry(events, commands), first, "cached snapshot remains stable before explicit invalidation");

  invalidateEventRegistry(events);
  const refreshed = getEventRegistry(events, commands);
  assert.notEqual(refreshed, first);
  assert.notEqual(refreshed.nativeManager, first.nativeManager);
  assert.deepEqual(
    refreshed.nativeManager.planDispatch("message", false, false, false, false, false).events,
    [0, 1, 2]
  );
});

test("Rust self-undo dispatch plan sends bot-authored undo only to Anti when allowed", t => {
  const diagnostics = nativeCore.getEventRegistryDiagnostics();
  if (!diagnostics.active || !diagnostics.persistentManagerActive) {
    t.skip("Rust persistent event registry is not active");
    return;
  }

  const events = new Map([
    ["undo-event", { config: { event_type: ["undo"] }, run() {} }]
  ]);
  const commands = new Map([
    ["anti", { config: { event_type: ["undo"] }, handleEvent() {} }],
    ["custom", { config: { event_type: ["undo"] }, handleEvent() {} }],
    ["anti-message-only", { config: { event_type: ["message"] }, handleEvent() {} }]
  ]);
  const called = [];
  const denied = dispatchEvent({
    events, commands, eventType: "undo",
    dispatchOptions: { onlyAnti: true, allowOnlyAnti: false },
    onEventModule: async (_module, name) => called.push("event:" + name),
    onCommandModule: async (_module, name) => called.push("command:" + name)
  });
  assert.deepEqual(denied, { eventModules: 0, commandModules: 0 });

  const allowed = dispatchEvent({
    events, commands, eventType: "undo",
    dispatchOptions: { onlyAnti: true, allowOnlyAnti: true },
    onEventModule: async (_module, name) => called.push("event:" + name),
    onCommandModule: async (_module, name) => called.push("command:" + name)
  });
  assert.deepEqual(allowed, { eventModules: 0, commandModules: 1 });
  return new Promise(resolve => setImmediate(resolve)).then(() => {
    assert.deepEqual(called, ["command:anti"]);
  });
});

