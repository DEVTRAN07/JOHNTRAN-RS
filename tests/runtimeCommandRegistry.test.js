"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const registry = require("../core/runtime/commandRegistry");

test("direct names take precedence over aliases", () => {
  const aliasTarget = { config: { aliases: ["help"] } };
  const directTarget = { config: { aliases: [] } };
  const commands = new Map([["menu", aliasTarget], ["help", directTarget]]);
  assert.equal(registry.resolve(commands, "help"), directTarget);
});

test("invalidation refreshes aliases after hot reload", () => {
  const first = { config: { aliases: ["old"] } };
  const commands = new Map([["first", first]]);
  assert.equal(registry.resolve(commands, "old"), first);
  const second = { config: { aliases: ["new"] } };
  commands.set("first", second);
  registry.invalidate(commands);
  assert.equal(registry.resolve(commands, "new"), second);
  assert.equal(registry.resolve(commands, "old"), null);
});

test("ambiguous aliases are not silently routed to the first command", () => {
  const first = { config: { name: "first", aliases: ["shared"] } };
  const second = { config: { name: "second", aliases: ["shared"] } };
  const commands = new Map([["first", first], ["second", second]]);

  assert.equal(registry.resolve(commands, "shared"), null);
  assert.deepEqual(registry.getAliasConflicts(commands), [
    { alias: "shared", commands: ["first", "second"] }
  ]);
});

test("unknown command returns null", () => {
  assert.equal(registry.resolve(new Map(), "missing"), null);
});

test("Rust command alias index matches JS insertion and conflict semantics", t => {
  const diagnostics = registry.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust command-registry addon is not built or has been explicitly disabled");
    return;
  }

  function fixtures() {
    const first = { config: { name: "first", aliases: [" First Conflict ", "safe", "duplicate", ""] } };
    const second = { config: { name: "second", aliases: [" Second Conflict "] } };
    const third = { config: { name: "third", aliases: ["second conflict", "first conflict", "third", "shared"] } };
    const fourth = { config: { name: "fourth", aliases: ["third", "shared"] } };
    const commands = new Map([
      ["first", first],
      ["first-copy", first],
      ["second", second],
      ["third", third],
      ["fourth", fourth]
    ]);
    const index = registry.buildIndex(commands);
    return {
      aliases: [...index.aliases.entries()].map(([alias, command]) => [alias, command.config.name]),
      conflicts: registry.getAliasConflicts(commands),
      resolvedConflict: registry.resolve(commands, "FIRST CONFLICT"),
      resolvedDirect: registry.resolve(commands, "second") === second
    };
  }

  const previous = process.env.JT_RUST_COMMAND_REGISTRY;
  try {
    process.env.JT_RUST_COMMAND_REGISTRY = "0";
    const fallback = fixtures();
    delete process.env.JT_RUST_COMMAND_REGISTRY;
    const native = fixtures();
    assert.deepEqual(native, fallback);
    assert.deepEqual(native.aliases, [["safe", "first"], ["duplicate", "first"]]);
    assert.deepEqual(native.conflicts.map(item => item.alias), [
      "second conflict", "first conflict", "third", "shared"
    ]);
    assert.equal(native.resolvedConflict, null);
    assert.equal(native.resolvedDirect, true);
  } finally {
    if (previous === undefined) delete process.env.JT_RUST_COMMAND_REGISTRY;
    else process.env.JT_RUST_COMMAND_REGISTRY = previous;
  }
});

