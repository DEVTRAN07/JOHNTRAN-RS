"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const { parseQuote, __test } = require("../core/mediaReply");
const native = require("../native");
const stk = require("../plugins/commands/stk");

test("quote parser accepts a direct sticker WebP URL", () => {
  const url = "https://files.zdn.vn/stickers/direct.webp?token=abc";
  const event = { data: { quote: { attach: JSON.stringify({ webp: url }) } } };
  const parsed = parseQuote(event);
  assert.equal(parsed.webpUrl, url);
  assert.equal(stk._test.getQuotedMediaUrl(event), url);
});

test("quote parser accepts a JSON WebP object string and an object form", () => {
  const url = "https://files.zdn.vn/stickers/object.webp";
  const fromJson = parseQuote({
    data: { quote: { attach: JSON.stringify({ webp: JSON.stringify({ url }) }) } }
  });
  const fromObject = parseQuote({
    data: { quote: { attach: { webp: { url } } } }
  });
  assert.equal(fromJson.webpUrl, url);
  assert.equal(fromObject.webpUrl, url);
});

test("quote parser ignores invalid WebP without losing image/video fallback", () => {
  const image = "https://files.zdn.vn/images/photo.png";
  const parsed = parseQuote({
    data: { quote: { attach: JSON.stringify({ webp: "not-json-or-url", photoUrl: image }) } }
  });
  assert.equal(parsed.webpUrl, null);
  assert.equal(parsed.image, image);
});

test("Rust media parser matches the existing JavaScript fallback shape", t => {
  const diagnostics = native.getCommandCoreDiagnostics?.() || {};
  if (!diagnostics.active) {
    t.skip("Rust command-core addon is built and activated in CI");
    return;
  }

  const cases = [
    { data: { quote: { attach: JSON.stringify({ webp: "https://cdn.example/sticker.webp" }) } } },
    { data: { quote: { attach: JSON.stringify({ webp: JSON.stringify({ url: "https://cdn.example/sticker.webp" }) }) } } },
    { data: { quote: { attach: JSON.stringify({ webp: "bad", videoUrl: "https://cdn.example/a.gif?x=1" }), content: { title: "Video" } } } },
    { data: { quote: { attach: { fileUrl: "https://cdn.example/archive.zip" }, content: { title: "File" } } } }
  ];

  for (const event of cases) {
    assert.deepEqual(parseQuote(event), __test.parseQuoteFallback(event));
  }
});
