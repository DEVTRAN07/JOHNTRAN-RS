"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");

const audit = require("../core/commands/audit");
const native = require("../native");

function withGlobals(values, run) {
  const previous = new Map();
  for (const [key, value] of Object.entries(values)) {
    previous.set(key, {
      present: Object.prototype.hasOwnProperty.call(global, key),
      value: global[key]
    });
    global[key] = value;
  }
  try {
    return run();
  } finally {
    for (const [key, old] of previous) {
      if (old.present) global[key] = old.value;
      else delete global[key];
    }
  }
}

test("command audit marks required and optional nested config independently", () => {
  const status = audit.__test.commandStatusFallback("media", {
    category: "Tiện ích",
    role: 1,
    requires: [
      { key: "services.endpoint", label: "Endpoint" },
      { key: "services.token", optional: true },
      { key: "services.enabled", optional: true },
      { key: "services.tags", optional: true }
    ]
  }, {
    services: { endpoint: " ", enabled: false, tags: [] }
  });

  assert.equal(status.ready, false);
  assert.deepEqual(status.missing, ["Endpoint"]);
  assert.deepEqual(status.optionalMissing, ["services.token", "services.enabled", "services.tags"]);
  assert.equal(status.category, "Tiện ích");
  assert.equal(status.role, 1);
});

test("command audit preserves empty-value and default-field behavior", () => {
  const status = audit.__test.commandStatusFallback("sample", {
    category: "",
    description: "",
    role: 0,
    usage: "",
    requires: []
  }, {});

  assert.equal(status.ready, true);
  assert.equal(status.category, "Khác");
  assert.equal(status.description, "");
  assert.equal(status.role, 0);
  assert.equal(status.usage, "sample");
  assert.deepEqual(status.missing, []);
  assert.deepEqual(status.optionalMissing, []);
});

test("command audit summary retains the legacy report shape", () => {
  const rows = [
    { name: "alpha", ready: true, missing: [] },
    { name: "beta", ready: false, missing: ["Token"] },
    { name: "gamma", ready: false, missing: ["URL", "Token"] }
  ];

  assert.deepEqual(audit.__test.summarizeFallback(rows), {
    total: 3,
    ready: 1,
    blocked: 2,
    blockedList: [
      { name: "beta", missing: ["Token"] },
      { name: "gamma", missing: ["URL", "Token"] }
    ]
  });
});

test("Rust command audit adapter handles single, batch and summary calls", t => {
  const diagnostics = native.getCommandAuditDiagnostics?.() || {};
  if (!diagnostics.active) {
    t.skip("Rust command audit N-API addon is built and activated in CI");
    return;
  }

  const previousFlag = process.env.JT_RUST_COMMAND_AUDIT;
  delete process.env.JT_RUST_COMMAND_AUDIT;
  try {
    const status = audit.commandStatus("media", {
      category: "Media",
      requires: [
        { key: "services.endpoint", label: "Endpoint" },
        { key: "services.token", optional: true }
      ]
    });
    assert.equal(status.ready, false);
    assert.deepEqual(status.missing, ["Endpoint"]);
    assert.deepEqual(status.optionalMissing, ["services.token"]);

    const list = withGlobals({
      config: { services: { endpoint: "https://example.invalid" } },
      client: {
        commands: new Map([
          ["zeta", { config: { category: "Khác", requires: [] } }],
          ["alpha", { config: { requires: [{ key: "services.token" }] } }]
        ])
      }
    }, () => audit.getAllCommandStatus());

    assert.deepEqual(list.map(row => row.name), ["alpha", "zeta"]);
    assert.equal(list[0].ready, false);
    assert.deepEqual(list[0].missing, ["services.token"]);
    assert.equal(list[1].ready, true);
    assert.equal(Object.prototype.hasOwnProperty.call(list[0], "config"), true);
    assert.equal(list[0].config, undefined);

    assert.deepEqual(audit.summarize(list), {
      total: 2,
      ready: 1,
      blocked: 1,
      blockedList: [{ name: "alpha", missing: ["services.token"] }]
    });
  } finally {
    if (previousFlag === undefined) delete process.env.JT_RUST_COMMAND_AUDIT;
    else process.env.JT_RUST_COMMAND_AUDIT = previousFlag;
  }
});
