"use strict";

const nativeCore = require("../native");

function pickUrl(obj, keys) {
  for (const key of keys) {
    const value = obj?.[key];
    if (typeof value === "string" && /^https?:\\/\\//i.test(value)) return value;
    if (value && typeof value === "object") {
      const inner = pickUrl(value, keys);
      if (inner) return inner;
    }
  }
  return null;
}

function pickNum(obj, keys) {
  for (const key of keys) {
    const value = obj?.[key];
    if (value !== undefined && value !== null && value !== "") return Number(value);
  }
  return null;
}

function parseQuoteFallback(event) {
  const data = event?.data || event || {};
  const quote = data.quote || data.dQuote || event?.quote;
  if (!quote) return null;

  let attach = {};
  if (typeof quote.attach === "string") {
    try { attach = JSON.parse(quote.attach) || {}; } catch {}
  } else if (quote.attach && typeof quote.attach === "object") {
    attach = quote.attach;
  }

  const content = quote.content && typeof quote.content === "object" ? quote.content : {};
  const merged = { ...attach, ...content };
  const video = pickUrl(merged, ["playUrl", "videoUrl", "videoUrlV2", "mp4Url", "src", "url", "href"]);
  const image = pickUrl(merged, ["photoUrl", "imageUrl", "normalUrl", "oriUrl", "hdUrl", "thumbUrl", "thumb", "url", "href"]);
  const file = pickUrl(merged, ["fileUrl", "normalUrl", "file", "href", "url"]);
  const thumb = pickUrl(merged, ["thumbUrl", "thumbnailUrl", "thumb", "previewUrl"]);

  let webpUrl = null;
  const webp = merged.webp;
  if (typeof webp === "string" && webp.trim()) {
    const rawWebp = webp.trim();
    try {
      const parsed = JSON.parse(rawWebp);
      const candidate = typeof parsed === "string" ? parsed : parsed?.url;
      if (typeof candidate === "string" && /^https?:\\/\\//i.test(candidate)) webpUrl = candidate;
    } catch {
      if (/^https?:\\/\\//i.test(rawWebp)) webpUrl = rawWebp;
    }
  } else if (webp && typeof webp === "object" && typeof webp.url === "string" &&
      /^https?:\\/\\//i.test(webp.url)) {
    webpUrl = webp.url;
  }

  const stickerId = pickNum(merged, ["stickerId", "id", "sId"]);
  const cateId = pickNum(merged, ["cateId", "cate", "catId"]);
  const stickerType = pickNum(merged, ["stickerType", "stype", "type"]);
  const hasSticker = stickerId !== null && cateId !== null && cateId > 0;
  const text = String(quote.msg || content.title || quote.fromD || "").trim();

  return {
    video, image, file, thumb, webpUrl,
    sticker: hasSticker ? { id: stickerId, cateId, type: stickerType || 0 } : null,
    isSticker: hasSticker,
    isGif: /gif/i.test(String(pickUrl(merged, ["ext", "fileExt", "extension"]) || "")) ||
      /\\.gif(\\?|$)/i.test(String(video || image || file || "")),
    text,
    ext: pickUrl(merged, ["ext", "fileExt", "extension"]) || null
  };
}

function parseQuote(event) {
  const data = event?.data || event || {};
  const quote = data.quote || data.dQuote || event?.quote;
  if (!quote) return null;

  try {
    const result = nativeCore.tryCommandCoreOperation?.("media_reply_parse_quote", {
      quote: {
        attach: quote.attach,
        content: quote.content,
        msg: quote.msg,
        fromD: quote.fromD
      }
    });
    if (result?.used) return result.value;
  } catch {
    // Keep the legacy parser available during platform-specific native builds.
  }
  return parseQuoteFallback(event);
}

function hint(kind) {
  const names = { video: "video", image: "ảnh", gif: "GIF", sticker: "sticker", file: "file" };
  return "❌ Tin được reply không chứa " + (names[kind] || "media") + ".\\n" +
         "Hãy reply đúng tin ảnh/video/GIF/sticker rồi gõ lại lệnh.";
}

module.exports = {
  parseQuote,
  hint,
  pickUrl,
  pickNum,
  getNativeDiagnostics: nativeCore.getCommandCoreDiagnostics,
  __test: { parseQuoteFallback }
};
