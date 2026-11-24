"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const { checkGroupPermissions } = require("../core/runtime/middleware/permissions");

test("combined command gate is synchronous and leaves unresolved box-only checks explicit", () => {
  const { evaluateCommandGate } = require("../core/runtime/middleware/permissions");
  const fast = evaluateCommandGate({
    role: 0,
    isGroup: true,
    threadInfo: { admin_only: false, support_only: false, box_only: false }
  });
  assert.equal(typeof fast?.then, "undefined");
  assert.equal(fast.kind, "allow");

  const deferred = evaluateCommandGate({
    role: 0,
    isGroup: true,
    threadInfo: { box_only: true }
  });
  assert.equal(deferred.kind, "needs-group-admin-lookup");
});

test("ordinary groups use synchronous permission fast path without calling Zalo API", () => {
  let apiCalls = 0;
  const result = checkGroupPermissions({
    api: { getGroupInfo() { apiCalls++; throw new Error("must not be called"); } },
    threadId: "group-1",
    isGroup: true,
    UIDUsage: "user-1",
    threadInfo: {},
    logger: { log() {} }
  });

  assert.equal(typeof result?.then, "undefined");
  assert.deepEqual(result, {
    denied: null,
    isBotAdmin: false,
    isSupport: false,
    isGroupAdmin: false
  });
  assert.equal(apiCalls, 0);
});

test("admin-only and support-only checks also remain synchronous", () => {
  const adminOnly = checkGroupPermissions({
    isGroup: true,
    threadInfo: { admin_only: true }
  });
  const supportOnly = checkGroupPermissions({
    isGroup: true,
    threadInfo: { support_only: true }
  });

  assert.equal(adminOnly.denied, "❌ Nhóm đã bật chế độ chỉ admin bot được dùng lệnh.");
  assert.equal(supportOnly.denied, "❌ Nhóm đã bật chế độ chỉ support bot hoặc admin bot được dùng lệnh.");
});

test("box-only group check waits for live group info and permits its admin", async () => {
  let apiCalls = 0;
  const result = checkGroupPermissions({
    api: {
      async getGroupInfo(threadId) {
        apiCalls++;
        return { gridInfoMap: { [threadId]: { creatorId: "user-1", adminIds: [] } } };
      }
    },
    threadId: "group-1",
    isGroup: true,
    UIDUsage: "user-1",
    threadInfo: { box_only: true },
    logger: { log() {} }
  });

  assert.equal(typeof result?.then, "function");
  assert.deepEqual(await result, {
    denied: null,
    isBotAdmin: false,
    isSupport: false,
    isGroupAdmin: true
  });
  assert.equal(apiCalls, 1);
});

test("box-only fast path accepts an explicit positive Zalo group-admin marker without REST lookup", () => {
  let apiCalls = 0;
  const result = checkGroupPermissions({
    api: {
      async getGroupInfo() {
        apiCalls++;
        throw new Error("confirmed event admin must not need a REST lookup");
      }
    },
    threadId: "group-event-admin-fast",
    isGroup: true,
    UIDUsage: "admin-1",
    isGroupAdmin: true,
    threadInfo: { box_only: true },
    logger: { log() {} }
  });

  assert.equal(typeof result?.then, "undefined");
  assert.equal(result.denied, null);
  assert.equal(result.isGroupAdmin, true);
  assert.equal(apiCalls, 0);
});

test("box-only lookup failure preserves the existing deny behavior", async () => {
  const result = await checkGroupPermissions({
    api: { getGroupInfo: async () => { throw new Error("offline"); } },
    threadId: "group-1",
    isGroup: true,
    UIDUsage: "user-1",
    threadInfo: { box_only: true },
    logger: { log() {} }
  });

  assert.equal(result.denied, "❌ Nhóm đã bật chế độ chỉ trưởng nhóm hoặc phó nhóm được dùng lệnh.");
});



test("user role and command gate resolve synchronously in one permission result", () => {
  const { evaluateCommandGateForUser } = require("../core/runtime/middleware/permissions");
  const previousConfig = global.config;
  const previousUsers = global.users;
  global.config = { admin_bot: ["fast-owner"], support_bot: [] };
  global.users = { admin: [], support: [] };
  try {
    const owner = evaluateCommandGateForUser({
      uid: "fast-owner", role: 2, isGroup: true,
      threadInfo: { admin_only: true }
    });
    assert.equal(typeof owner?.then, "undefined");
    assert.equal(owner.kind, "allow");
    assert.equal(owner.isBotAdmin, true);
    assert.equal(owner.isSupport, false);

    const ordinary = evaluateCommandGateForUser({
      uid: "fast-member", role: 2, isGroup: true, threadInfo: {}
    });
    assert.equal(ordinary.kind, "role-denied");
  } finally {
    if (previousConfig === undefined) delete global.config;
    else global.config = previousConfig;
    if (previousUsers === undefined) delete global.users;
    else global.users = previousUsers;
  }
});
