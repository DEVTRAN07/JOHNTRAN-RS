"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const engine = require("../core/games/noituEngine");
const ai = require("../core/games/noituBotAI");

test("every offline solo opening has at least one valid AI reply", () => {
  for (const value of ai.OPENING_PHRASES) {
    const phrase = engine.parsePhrase(value);
    const session = { currentPhrase: phrase, used: new Set([phrase.normalized]) };
    const reply = ai.chooseReply(session, () => 0);
    assert.ok(reply, "AI needs a reply after: " + value);
    assert.equal(reply.first, phrase.last);
  }
});

test("AI lookup uses accent-insensitive syllable keys", () => {
  const phrase = engine.parsePhrase("bầu trời");
  const reply = ai.chooseReply({ currentPhrase: phrase, used: new Set([phrase.normalized]) }, () => 0);
  assert.ok(reply);
  assert.equal(reply.first, "troi");
  assert.match(reply.display, /^trời /);
});

test("AI avoids phrases already used in the current match", () => {
  const phrase = engine.parsePhrase("học sinh");
  const used = new Set([phrase.normalized, "sinh vien", "sinh nhat", "sinh hoc"]);
  const reply = ai.chooseReply({ currentPhrase: phrase, used }, () => 0);
  assert.equal(reply, null);
});
 

test("AI falls back to cached Vietnamese dictionary suggestions when local reply is missing", async () => {
  const dictionary = require("../core/runtime/services/games/ghepchuService");
  dictionary.clearDictionaryCache();
  const requests = [];
  const session = {
    currentPhrase: engine.parsePhrase("sinh ngọc"),
    used: new Set(["sinh ngoc"])
  };
  const reply = await ai.findDynamicReply(session, {
    timeoutMs: 650,
    random: () => 0,
    getJson: async (url, options) => {
      requests.push({ url, timeout: options.timeout });
      if (url.includes("/suggest?")) {
        return { data: { suggestions: ["ngọc trai", "ngọc quý", "mặt trời"] } };
      }
      throw new Error("AI suggestions should not need a second lookup request");
    }
  });
  assert.ok(reply);
  assert.equal(reply.first, session.currentPhrase.last);
  assert.match(reply.display, /^ngọc /);
  assert.equal(requests.length, 1);
  assert.equal(requests[0].timeout, 650);
  dictionary.clearDictionaryCache();
});

test("AI dynamic dictionary fallback returns null for unrelated or used suggestions", async () => {
  const session = {
    currentPhrase: engine.parsePhrase("sinh ngọc"),
    used: new Set(["sinh ngoc", "ngoc trai"])
  };
  const reply = await ai.findDynamicReply(session, {
    getJson: async () => ({ data: { suggestions: ["mặt trời", "ngọc trai"] } })
  });
  assert.equal(reply, null);
});


test("Rust Nối Từ AI owns opening, curated dictionary and offline reply selection", t => {
  const diagnostics = ai.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Nối Từ AI addon is not built or has been explicitly disabled");
    return;
  }

  assert.equal(ai.chooseOpeningPhrase(() => 0), "học sinh");
  assert.equal(ai.chooseOpeningPhrase(() => 1), "bàn học");
  assert.match(ai.getCuratedMeaning("HỌC SINH!").definition, /Người học tập tại trường phổ thông/);

  const phrase = engine.parsePhrase("bầu trời");
  const reply = ai.chooseReply({ currentPhrase: phrase, used: new Set([phrase.normalized]) }, () => 0);
  assert.ok(reply);
  assert.equal(reply.display, "trời xanh");

  const exhausted = ai.chooseReply({
    currentPhrase: engine.parsePhrase("học sinh"),
    used: new Set(["hoc sinh", "sinh vien", "sinh nhat", "sinh hoc"])
  }, () => 0);
  assert.equal(exhausted, null);
});


test("Rust Nối Từ AI returns an offline reply and its curated meaning together", t => {
  const diagnostics = ai.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Nối Từ AI addon is not built or has been explicitly disabled");
    return;
  }
  const phrase = engine.parsePhrase("bầu trời");
  const selected = ai.chooseReplyWithMeaning({
    currentPhrase: phrase,
    used: new Set([phrase.normalized])
  }, () => 0);

  assert.equal(selected.reply.display, "trời xanh");
  assert.equal(selected.reply.normalized, "troi xanh");
  assert.match(selected.meaning.definition, /Bầu trời có màu xanh/);
  assert.equal(selected.meaning.source, "curated");

  const exhausted = ai.chooseReplyWithMeaning({
    currentPhrase: engine.parsePhrase("học sinh"),
    used: new Set(["hoc sinh", "sinh vien", "sinh nhat", "sinh hoc"])
  }, () => 0);
  assert.deepEqual(exhausted, { reply: null, meaning: null });
});


test("Rust Nối Từ AI filters dictionary suggestions before choosing a dynamic reply", async t => {
  const diagnostics = ai.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Nối Từ AI addon is not built or has been explicitly disabled");
    return;
  }
  const session = {
    currentPhrase: engine.parsePhrase("sinh ngọc"),
    used: new Set(["sinh ngoc", "ngoc trai"])
  };
  const reply = await ai.findDynamicReply(session, {
    random: () => 0,
    fetchSuggestions: async () => ["mặt trời", "ngọc trai", "ngọc quý", "NGỌC QUÝ!"]
  });
  assert.ok(reply);
  assert.equal(reply.display, "ngọc quý");

  const none = await ai.findDynamicReply(session, {
    fetchSuggestions: async () => ["mặt trời", "ngọc trai"]
  });
  assert.equal(none, null);
});
