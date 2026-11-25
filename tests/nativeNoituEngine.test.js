"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const engine = require("../core/games/noituEngine");

const syllables = [
  "ĐIỆN",
  "CHỨC",
  "a\u0301",
  "\uFEFFViÊN",
  "猫",
  0,
  false
];

const phrases = [
  "  VIÊN   CHỨC! ",
  "ĐIỆN-thoại",
  "\uFEFFVIÊN\u00A0CHỨC",
  "a\u0085b c",
  "猫 猫",
  "một hai ba bốn năm",
  "học sinh",
  "BẦU TRỜI",
  "",
  0,
  false
];

test("Nối Từ Rust addon exports all migrated text operations", t => {
  const diagnostics = engine.getNativeDiagnostics();
  if (!diagnostics.loaded) {
    t.skip("native game-core addon is not built in this environment");
    return;
  }
  assert.equal(diagnostics.active, true, diagnostics.lastError || diagnostics.loadError || "Nối Từ Rust functions are inactive");
});

test("Nối Từ text operations are provided by Rust", t => {
  const diagnostics = engine.getNativeDiagnostics();
  if (!diagnostics.active) {
    t.skip("Rust Nối Từ addon is not built");
    return;
  }
  assert.deepEqual(syllables.map(value => engine.normalizeSyllable(value)), [
    "dien", "chuc", "a", "vien", "猫", "", ""
  ]);
  assert.equal(engine.normalizePhrase(phrases[0]), "vien chuc");
  assert.equal(engine.parsePhrase("ĐIỆN-thoại").normalized, "dien thoai");
  assert.equal(engine.parsePhrase("sinh").normalized, undefined);
  assert.equal(engine.parsePhrase("猫 猫"), null);
});
