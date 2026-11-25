"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const { ThreadType } = require("zalo-client");
const handleEvent = require("../core/handle/handleEvent");

test("group undo payload without type is still guarded as a group event", () => {
  assert.equal(handleEvent._test.isGroupEventPayload("undo", {
    threadId:"group", isGroup:true, data:{}
  }), true);
  assert.equal(handleEvent._test.isGroupEventPayload("undo", {
    threadId:"private", isGroup:false, data:{}
  }), false);
  assert.equal(handleEvent._test.isGroupEventPayload("message", {
    threadId:"group", type:ThreadType.Group, data:{}
  }), true);
});


test("self-undo handler selection is represented as a Rust dispatch plan request", () => {
  const events = new Map([["undo-event", { config: { event_type: ["undo"] }, run() {} }]]);
  const anti = { config: { event_type: ["undo"] }, handleEvent() {} };
  const custom = { config: { event_type: ["undo"] }, handleEvent() {} };
  const commands = new Map([["anti", anti], ["custom", custom]]);
  const sources = handleEvent._test.getDispatchSources(
    "undo", { isSelf: true }, false, events, commands
  );
  assert.equal(sources.onlyAnti, true);
  assert.equal(sources.events, events, "JS must not allocate a filtered event Map");
  assert.equal(sources.commands, commands, "JS must not allocate a filtered command Map");

  const normal = handleEvent._test.getDispatchSources(
    "message", { isSelf: false }, false, events, commands
  );
  assert.equal(normal.onlyAnti, false);
  assert.equal(normal.events, events);
  assert.equal(normal.commands, commands);
});

test("handleEvent reuses the listener group snapshot for group state and event plugin context", async () => {
  const previousClient = global.client;
  const Threads = require("../core/runtime/services/threadService");
  const originalGetCachedData = Threads.getCachedData;
  let cacheReads = 0;
  let receivedSnapshot = null;
  const snapshot = {
    threadId: "handle-event-listener-snapshot",
    data: { bot_enabled: true, event_rank: true }
  };
  let topchatCalls = 0;
  const eventModule = {
    config: { event_type: ["message"] },
    async run({ threadData }) {
      receivedSnapshot = threadData;
    }
  };
  const topchatModule = {
    config: { name: "topchatCounter", event_type: ["message"] },
    async run() { topchatCalls++; }
  };

  Threads.getCachedData = () => {
    cacheReads++;
    throw new Error("group snapshot should be reused");
  };
  global.client = {
    events: new Map([["snapshot-test", eventModule], ["topchatCounter", topchatModule]]),
    commands: new Map()
  };

  try {
    await handleEvent("message", {
      threadId: snapshot.threadId,
      type: ThreadType.Group,
      data: { uidFrom: "member-1", content: "hello" }
    }, {}, false, { threadData: snapshot, skipTopchatCounter: true });
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(receivedSnapshot, snapshot);
    assert.equal(topchatCalls, 0, "Top Chat is already counted by the listener's direct fast path");
    assert.equal(cacheReads, 0);
  } finally {
    global.client = previousClient;
    Threads.getCachedData = originalGetCachedData;
  }
});


test("Nối Từ group setting check reuses a supplied thread snapshot", () => {
  const noitu = require("../plugins/commands/noitu");
  let cacheReads = 0;
  const Threads = {
    getCachedData() {
      cacheReads++;
      throw new Error("should not need the cache when a snapshot is supplied");
    }
  };
  assert.equal(noitu._test.isNoituEnabled(Threads, "noitu-snapshot", {
    data: { noitu_enabled: false }
  }), false);
  assert.equal(cacheReads, 0);
});


test("handleEvent skips duplicate noitu/tlmn event wrappers after listener game dispatch", async () => {
  const previousClient = global.client;
  const Threads = require("../core/runtime/services/threadService");
  const originalGetCachedData = Threads.getCachedData;
  const snapshot = {
    threadId: "handle-event-skip-games",
    data: { bot_enabled: true }
  };
  const called = [];
  const moduleFor = name => ({
    config: { event_type: ["message"] },
    async run() { called.push(name); }
  });

  Threads.getCachedData = () => {
    throw new Error("listener snapshot should be reused");
  };
  global.client = {
    events: new Map([
      ["noitu", moduleFor("noitu")],
      ["tlmn", moduleFor("tlmn")],
      ["caro", moduleFor("caro")],
      ["sam", moduleFor("sam")]
    ]),
    commands: new Map()
  };

  try {
    await handleEvent("message", {
      threadId: snapshot.threadId,
      type: ThreadType.Group,
      data: { uidFrom: "member-1", content: "hello" }
    }, {}, false, { threadData: snapshot, skipGameConsumers: true });
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(called, ["caro", "sam"]);
  } finally {
    global.client = previousClient;
    Threads.getCachedData = originalGetCachedData;
  }
});


test("handleEvent records latency for each passive event and command event handler", async () => {
  const previousClient = global.client;
  const metrics = require("../core/metrics");
  const threadId = "handle-event-latency-" + Date.now();
  const snapshot = {
    threadId,
    data: { bot_enabled: true }
  };
  const eventModule = {
    config: { event_type: ["message"] },
    async run() { await Promise.resolve(); }
  };
  const commandModule = {
    config: { event_type: ["message"] },
    async handleEvent() { await Promise.resolve(); }
  };
  global.client = {
    events: new Map([["latency-probe", eventModule]]),
    commands: new Map([["latency-command", commandModule]])
  };

  try {
    await handleEvent("message", {
      threadId,
      type: ThreadType.Group,
      data: { uidFrom: "member-1", content: "ordinary chat" }
    }, {}, false, { threadData: snapshot });
    await new Promise(resolve => setTimeout(resolve, 5));

    const samples = metrics.getListenerStageLatencyStats(100);
    assert.ok(samples.some(item => item.command === "event:latency-probe" && item.count >= 1));
    assert.ok(samples.some(item => item.command === "command-event:latency-command" && item.count >= 1));
  } finally {
    global.client = previousClient;
  }
});
