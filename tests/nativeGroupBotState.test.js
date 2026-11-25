"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const groupPolicy = require("../src/domain/groups/botState");
const botGroupKey = require("../core/runtime/botGroupKey");

function requireGroupRust(t) {
  const diagnostics = groupPolicy.getNativeDiagnostics();
  if (!diagnostics.active) {
    t.skip("Rust group-state domain core is unavailable");
    return false;
  }
  return true;
}

test("Rust group-state addon exposes every group policy operation", t => {
  const diagnostics = groupPolicy.getNativeDiagnostics();
  if (!diagnostics.loaded) {
    t.skip("native domain-core addon is not built in this environment");
    return;
  }
  assert.equal(diagnostics.active, true);
  for (const name of [
    "groupIsEnabled",
    "groupIsAllowedControl",
    "groupIsAllowedControlMessage",
    "groupMessageAdmission",
    "groupCanRunCommand",
    "groupEnabledFlags",
    "groupStateSnapshot",
    "groupResolveModerationSkips",
    "groupGameMessageRoutes",
    "groupClassifyBotRole"
  ]) {
    assert.ok(diagnostics.exports.includes(name) ||
      diagnostics.exports.includes(name.replace(/[A-Z]/g, letter => "_" + letter.toLowerCase())));
  }
});

test("Rust owns strict bot-enabled state from the provided group snapshot", t => {
  if (!requireGroupRust(t)) return;
  assert.equal(groupPolicy.isEnabled({ data: { bot_enabled: true } }), true);
  assert.equal(groupPolicy.isEnabled({ bot_enabled: true }), true);
  assert.equal(groupPolicy.isEnabled({ data: { bot_enabled: 1 } }), false);
  assert.equal(groupPolicy.isEnabled({ bot_enabled: "true" }), false);
  assert.equal(groupPolicy.isEnabled(null), false);
  assert.equal(groupPolicy.isEnabled(false), false);
});

test("Rust owns the /bot on|status command exception and rejects other controls", t => {
  if (!requireGroupRust(t)) return;
  assert.equal(groupPolicy.isAllowedControl(" BOT ", ["On"]), true);
  assert.equal(groupPolicy.isAllowedControl("bot", ["STATUS"]), true);
  assert.equal(groupPolicy.isAllowedControl("bot", ["off"]), false);
  assert.equal(groupPolicy.isAllowedControl("menu", ["on"]), false);
  assert.equal(groupPolicy.isAllowedControl("bot", []), false);
  assert.equal(groupPolicy.isAllowedControl(null, ["on"]), false);
});

test("Rust parses control messages with the configured prefix and JS whitespace rules", t => {
  if (!requireGroupRust(t)) return;
  assert.equal(groupPolicy.isAllowedControlMessage("/bot on", "/"), true);
  assert.equal(groupPolicy.isAllowedControlMessage("/bot status extra", "/"), true);
  assert.equal(groupPolicy.isAllowedControlMessage("!BOT\uFEFFSTATUS", "!"), true);
  assert.equal(groupPolicy.isAllowedControlMessage("::bot\u00A0on", "::"), true);
  assert.equal(groupPolicy.isAllowedControlMessage("/bot off", "/"), false);
  assert.equal(groupPolicy.isAllowedControlMessage("bot on", "/"), false);
  assert.equal(groupPolicy.isAllowedControlMessage("/bot\u0085on", "/"), false);
  assert.equal(groupPolicy.isAllowedControlMessage("/bot on", ""), false);
  assert.equal(groupPolicy.isAllowedControlMessage("/bot on", null), false);
});

test("Rust combined message admission owns both OFF and control exception decisions", t => {
  if (!requireGroupRust(t)) return;
  assert.deepEqual(
    groupPolicy.resolveMessageAdmission({ data: { bot_enabled: true } }, "/bot on", "/"),
    { botEnabled: true, allowControl: false }
  );
  assert.deepEqual(
    groupPolicy.resolveMessageAdmission({ data: { bot_enabled: true } }, "/menu", "/"),
    { botEnabled: true, allowControl: false }
  );
  assert.deepEqual(
    groupPolicy.resolveMessageAdmission({ data: { bot_enabled: false } }, "/bot on", "/"),
    { botEnabled: false, allowControl: true }
  );
  assert.deepEqual(
    groupPolicy.resolveMessageAdmission({ data: { bot_enabled: false } }, "/bot status extra", "/"),
    { botEnabled: false, allowControl: true }
  );
  assert.deepEqual(
    groupPolicy.resolveMessageAdmission({ data: { bot_enabled: false } }, "/bot off", "/"),
    { botEnabled: false, allowControl: false }
  );
  assert.deepEqual(
    groupPolicy.resolveMessageAdmission({ data: { bot_enabled: false } }, "/menu on", "/"),
    { botEnabled: false, allowControl: false }
  );
  assert.deepEqual(
    groupPolicy.resolveMessageAdmission({ data: { bot_enabled: "true" } }, "!BOT\uFEFFSTATUS", "!"),
    { botEnabled: false, allowControl: true }
  );
});

test("Rust decides the registered admin-group gate for sensitive commands", t => {
  if (!requireGroupRust(t)) return;
  const registered = ["admin-group", "secondary"];
  assert.equal(groupPolicy.canRunSensitiveCommandInGroup(false, [], "ordinary"), true);
  assert.equal(groupPolicy.canRunSensitiveCommandInGroup(true, registered, "admin-group"), true);
  assert.equal(groupPolicy.canRunSensitiveCommandInGroup(true, registered, "secondary"), true);
  assert.equal(groupPolicy.canRunSensitiveCommandInGroup(true, registered, "ADMIN-GROUP"), false);
  assert.equal(groupPolicy.canRunSensitiveCommandInGroup(true, registered, "unknown"), false);
  assert.equal(groupPolicy.canRunSensitiveCommandInGroup(true, null, "admin-group"), false);
});

test("Rust owns exact per-group disabled-command membership and the /bot exception", t => {
  if (!requireGroupRust(t)) return;
  const record = {
    data: { disabled_commands: ["stk", "menu", "bot", 12, null] }
  };
  assert.equal(groupPolicy.isCommandDisabled(record, "stk"), true);
  assert.equal(groupPolicy.isCommandDisabled(record, "menu"), true);
  assert.equal(groupPolicy.isCommandDisabled(record, "STK"), false);
  assert.equal(groupPolicy.isCommandDisabled(record, "scl"), false);
  assert.equal(groupPolicy.isCommandDisabled(record, "bot"), false,
    "/bot must remain available for group control even if its name appears in disabled_commands");
  assert.equal(groupPolicy.isCommandDisabled({ data: { disabled_commands: [] } }, "stk"), false);
  assert.equal(groupPolicy.isCommandDisabled({ data: { disabled_commands: "stk" } }, "stk"), false);
});

test("Rust command gate admits only enabled groups and /bot on|status while OFF", t => {
  if (!requireGroupRust(t)) return;
  assert.equal(groupPolicy.canRunCommandInGroup({ data: { bot_enabled: false } }, "bot", ["on"]), true);
  assert.equal(groupPolicy.canRunCommandInGroup({ bot_enabled: false }, "BOT", ["status"]), true);
  assert.equal(groupPolicy.canRunCommandInGroup({ bot_enabled: false }, "menu", []), false);
  assert.equal(groupPolicy.canRunCommandInGroup({ bot_enabled: true }, "menu", []), true);
});

test("Rust builds enabled group badges and snapshot arrays", t => {
  if (!requireGroupRust(t)) return;
  const records = [
    { threadId: "g1", data: { bot_enabled: true } },
    { id: "g2", bot_enabled: "true" },
    { threadId: "g3", data: { bot_enabled: false } },
    { threadId: "", data: { bot_enabled: true } },
    null
  ];
  const groups = [
    { gid: "g1", name: "One", members: 4 },
    { gid: "g2", name: "Two", members: 5 },
    { gid: "g3", name: "Three", members: 6 },
    { gid: "", name: "Empty id" },
    null
  ];
  const attached = groupPolicy.attachGroupBotState(groups, records);
  assert.deepEqual(attached.map(group => group.botEnabled), [true, false, false, false, false]);
  assert.equal(attached[0].name, "One");
  assert.deepEqual(groupPolicy.getGroupBotStateSnapshot(records), [
    { gid: "g1", botEnabled: true },
    { gid: "g2", botEnabled: false },
    { gid: "g3", botEnabled: false }
  ]);
});

test("Rust group-state helpers handle empty and malformed collections safely", t => {
  if (!requireGroupRust(t)) return;
  const records = [{ threadId: "g1", data: { bot_enabled: true } }];
  const groups = [{ gid: "g1", name: "One" }];
  assert.deepEqual(groupPolicy.attachGroupBotState(null, records), []);
  assert.deepEqual(groupPolicy.attachGroupBotState(groups, null), [{ gid: "g1", name: "One", botEnabled: false }]);
  assert.deepEqual(groupPolicy.getGroupBotStateSnapshot(null), []);
});

test("Rust selects eligible game routes while preserving Nối Từ priority and TLMN group-only behavior", t => {
  if (!requireGroupRust(t)) return;
  assert.deepEqual(groupPolicy.resolveGameMessageRoutes({
    hasThreadId: false, isGroupThread: true, isSelfMessage: false,
    allowSelfMessage: true, hasActiveNoituSession: true
  }), { noitu: false, tlmn: false });
  assert.deepEqual(groupPolicy.resolveGameMessageRoutes({
    hasThreadId: true, isGroupThread: true, isSelfMessage: true,
    allowSelfMessage: false, hasActiveNoituSession: true
  }), { noitu: false, tlmn: false });
  assert.deepEqual(groupPolicy.resolveGameMessageRoutes({
    hasThreadId: true, isGroupThread: false, isSelfMessage: false,
    allowSelfMessage: false, hasActiveNoituSession: true
  }), { noitu: true, tlmn: false });
  assert.deepEqual(groupPolicy.resolveGameMessageRoutes({
    hasThreadId: true, isGroupThread: true, isSelfMessage: false,
    allowSelfMessage: false, hasActiveNoituSession: true
  }), { noitu: true, tlmn: true });
  assert.deepEqual(groupPolicy.resolveGameMessageRoutes({
    hasThreadId: true, isGroupThread: true, isSelfMessage: false,
    allowSelfMessage: false, hasActiveNoituSession: false
  }), { noitu: false, tlmn: true });
});

test("bot group-key classifier continues to distinguish owner, deputy, member and unknown", () => {
  assert.equal(botGroupKey.classifyBotGroupRole({ creatorId: "bot", adminIds: [] }, "bot"), "owner");
  assert.equal(botGroupKey.classifyBotGroupRole({ creatorId: "owner", adminIds: ["bot"] }, "bot"), "deputy");
  assert.equal(botGroupKey.classifyBotGroupRole({ creatorId: "owner", adminIds: ["admin"] }, "bot"), "member");
  assert.equal(botGroupKey.classifyBotGroupRole({ creatorId: "owner" }, "bot"), "unknown");
  assert.equal(botGroupKey.classifyBotGroupRole(null, "bot"), "unknown");
});
