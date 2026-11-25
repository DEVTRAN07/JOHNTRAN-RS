"use strict";

const { ThreadType } = require("zalo-client");
const stats = require("../../core/stats");
const { extractMentions } = require("../../core/mentions");
const nativeCore = require("../../native");

module.exports.config = {
  name: "id",
  aliases: ["uid"],
  version: "2.1.0",
  role: 0,
  author: "JOHNTRAN",
  description: "Lấy userId của người dùng, hoặc ID của nhóm chat.",
  category: "Tiện ích",
  usage: "id | id [số điện thoại] | id box | id @user",
  cooldowns: 2,
  dependencies: {}
};

function getMentions(event) {
  return Array.isArray(event?.mentions) && event.mentions.length
    ? event.mentions
    : extractMentions(event?.data);
}

function commandPlan(input) {
  const native = nativeCore.tryCommandCoreOperation?.("id_command_plan", input);
  if (native?.used && native.value && typeof native.value === "object") {
    return native.value;
  }

  // Compatibility fallback for environments without the Rust addon.
  if (input.mode === "box") {
    if (!input.isGroup) return { action: "error", message: "Lệnh này chỉ sử dụng trong nhóm." };
    return {
      action: "text",
      message: "🆔 THÔNG TIN NHÓM\nTên: " + (input.groupName || "Nhóm hiện tại") +
        "\nID nhóm: " + String(input.threadId || "")
    };
  }
  if (input.mode === "mentions") {
    const rows = (input.mentions || []).map(mention => {
      const uid = String(mention?.uid || mention?.userId || "");
      const name = mention?.displayName || mention?.name || mention?.dName || "";
      return uid ? "👤 " + (name ? name + " — " : "") + uid : null;
    }).filter(Boolean);
    return rows.length ? { action: "text", message: ["🆔 DANH SÁCH ID", ...rows].join("\n") } : { action: "continue" };
  }
  if (input.mode === "phone_result") {
    if (!input.userId) return {
      action: "error",
      message: "Không tìm thấy người dùng với số điện thoại \"" + input.phoneNumber + "\"."
    };
    return {
      action: "send_card",
      userId: String(input.userId),
      phoneNumber: input.phoneNumber,
      message: "Đã tìm thấy người dùng\nSĐT: " + input.phoneNumber + "\nID: " + input.userId
    };
  }
  if (!input.args?.length) {
    return {
      action: "text",
      message: "🆔 THÔNG TIN TÀI KHOẢN\nTên: " + (input.senderName || "Người dùng") +
        "\nID: " + (input.senderId || "Không xác định")
    };
  }
  return { action: "lookup_phone", phoneNumber: String(input.args[0]) };
}

function mentionRows(event) {
  const result = commandPlan({ mode: "mentions", mentions: getMentions(event) });
  return result.action === "text" ? result.message.split("\n").slice(1) : [];
}

module.exports.run = async ({ args = [], event, api, reply }) => {
  const { threadId, type, data = {} } = event;

  if (args[0]?.toLowerCase() === "box") {
    if (type !== ThreadType.Group) {
      const result = commandPlan({ mode: "box", isGroup: false, threadId });
      return reply.error(result.message);
    }

    const cached = stats.getCachedGroupInfo(threadId);
    const group = cached?.gridInfoMap?.[String(threadId)];
    if (!group) {
      void stats.warmGroupInfo(api, threadId).catch(() => {});
    }

    const result = commandPlan({
      mode: "box",
      isGroup: true,
      threadId,
      groupName: group?.name || ""
    });
    return result.action === "text" ? reply.text(result.message) : reply.error(result.message);
  }

  const mentionResult = commandPlan({
    mode: "mentions",
    mentions: getMentions(event)
  });
  if (mentionResult.action === "text") return reply.text(mentionResult.message);

  const result = commandPlan({
    mode: "default",
    args,
    senderId: String(data.uidFrom || ""),
    senderName: String(data.dName || data.senderName || "Người dùng")
  });
  if (result.action === "text") return reply.text(result.message);
  if (result.action !== "lookup_phone") return reply.error(result.message || "Không thể xử lý lệnh ID.");

  const phoneNumber = result.phoneNumber;
  try {
    const userInfo = await api.findUser(phoneNumber);
    const phoneResult = commandPlan({
      mode: "phone_result",
      phoneNumber,
      userId: userInfo?.uid == null ? "" : String(userInfo.uid)
    });

    if (phoneResult.action === "error") return reply.error(phoneResult.message);
    await reply.success(phoneResult.message);
    return api.sendCard({
      userId: phoneResult.userId,
      phoneNumber: phoneResult.phoneNumber
    }, threadId, type);
  } catch (error) {
    console.error("Lỗi khi tìm SĐT " + phoneNumber + ":", error);
    return reply.error("Có lỗi xảy ra khi tìm kiếm số điện thoại.");
  }
};

module.exports._test = { mentionRows, commandPlan };
