"use strict";

const { parseQuote, hint } = require("../../core/mediaReply");
const nativeCore = require("../../native");

module.exports.config = {
  name: "getlink",
  aliases: ["link", "gl"],
  version: "4.0.0",
  role: 0,
  author: "ᴶᴼᴴᴺ ᵀᴿᴬᴺ",
  description: "Lấy link từ tin nhắn được reply",
  category: "Tiện ích",
  usage: "getlink (reply tin)",
  cooldowns: 3,
  dependencies: {}
};

function buildPlan(media, linkAlive = false) {
  const result = nativeCore.tryCommandCoreOperation?.("getlink_command_plan", {
    media: media || null,
    linkAlive: linkAlive === true
  });
  if (result?.used && result.value && typeof result.value === "object") {
    return result.value;
  }

  if (!media) {
    return {
      action: "error",
      message: "❌ Hãy reply tin nhắn cần lấy link rồi gõ /getlink"
    };
  }

  const url = media.video || media.image || media.file;
  if (!url) return { action: "error", message: hint("file") };
  const kind = media.video ? "🎬 Video" : media.image ? "🖼️ Ảnh" : "📎 File";
  const note = linkAlive ? "✅ Link sống" : "";
  return {
    action: "send",
    url,
    kind,
    message: "🔗 " + kind + "\n━━━━━━━━━━\n" + url + "\n━━━━━━━━━━\n" + note
  };
}

module.exports.run = async function ({ api, event }) {
  const { threadId, type } = event;
  const media = parseQuote(event);
  let plan = buildPlan(media, false);

  if (plan.action !== "send" || !plan.url) {
    return api.sendMessage({ plain: true, msg: plan.message }, threadId, type);
  }

  // The network probe remains in the I/O adapter; the selection and reply
  // composition are owned by the Rust command core.
  let linkAlive = false;
  try {
    const http = require("../../core/http");
    const head = await http.request(plan.url, { method: "HEAD", timeout: 12000 });
    linkAlive = head?.status === 200;
  } catch {
    // A HEAD failure is informational and must not suppress the link itself.
  }

  plan = buildPlan(media, linkAlive);
  return api.sendMessage({ plain: true, msg: plan.message }, threadId, type);
};

module.exports._test = { buildPlan };
