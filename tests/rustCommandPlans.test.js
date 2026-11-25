"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const native = require("../native");
const idCommand = require("../plugins/commands/id");
const getlinkCommand = require("../plugins/commands/getlink");

test("Rust ID command planner handles self ID, group ID and phone result", t => {
  if (!native.getCommandCoreDiagnostics?.().active) {
    t.skip("Rust command-core addon is built and activated in CI");
    return;
  }

  const self = native.tryCommandCoreOperation("id_command_plan", {
    mode: "default", args: [], senderId: "uid-1", senderName: "Quang"
  });
  assert.equal(self.used, true);
  assert.equal(self.value.action, "text");
  assert.equal(self.value.message, "🆔 THÔNG TIN TÀI KHOẢN\nTên: Quang\nID: uid-1");

  const group = native.tryCommandCoreOperation("id_command_plan", {
    mode: "box", isGroup: true, threadId: "group-9", groupName: "Nhóm test"
  });
  assert.equal(group.value.message, "🆔 THÔNG TIN NHÓM\nTên: Nhóm test\nID nhóm: group-9");

  const missing = native.tryCommandCoreOperation("id_command_plan", {
    mode: "phone_result", phoneNumber: "0900000000", userId: ""
  });
  assert.equal(missing.value.action, "error");
  assert.match(missing.value.message, /0900000000/);
});

test("Rust getlink command planner preserves media priority and exact reply", t => {
  if (!native.getCommandCoreDiagnostics?.().active) {
    t.skip("Rust command-core addon is built and activated in CI");
    return;
  }

  const media = {
    video: "https://cdn.example/video.mp4",
    image: "https://cdn.example/photo.png",
    file: "https://cdn.example/file.zip"
  };
  const plan = native.tryCommandCoreOperation("getlink_command_plan", {
    media, linkAlive: true
  });
  assert.equal(plan.value.action, "send");
  assert.equal(plan.value.url, media.video);
  assert.equal(plan.value.kind, "🎬 Video");
  assert.match(plan.value.message, /✅ Link sống/);

  assert.deepEqual(getlinkCommand._test.buildPlan(media, true), plan.value);
  const idPlan = idCommand._test.commandPlan({
    mode: "default", args: [], senderId: "uid-1", senderName: "Quang"
  });
  assert.equal(idPlan.message, "🆔 THÔNG TIN TÀI KHOẢN\\nTên: Quang\\nID: uid-1");

  const missing = native.tryCommandCoreOperation("getlink_command_plan", {
    media: { video: null, image: null, file: null }
  });
  assert.equal(missing.value.action, "error");
  assert.match(missing.value.message, /không chứa file/);
});

test("ID and getlink plugins expose Rust-backed command plans", () => {
  assert.equal(typeof idCommand.run, "function");
  assert.equal(typeof idCommand._test.commandPlan, "function");
  assert.equal(typeof idCommand._test.mentionRows, "function");
  assert.equal(typeof getlinkCommand.run, "function");
  assert.equal(typeof getlinkCommand._test.buildPlan, "function");
});
