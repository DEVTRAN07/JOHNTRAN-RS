"use strict";

const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { performance } = require("node:perf_hooks");

const folderMenu = require("../core/runtime/folderMenu");
const avatarUrl = require("../core/runtime/avatarUrl");
const errorJournal = require("../core/runtime/errorJournal");
const recovery = require("../core/runtime/recovery");
const { createAdminGroupsStore } = require("../core/runtime/adminGroups");
const { SlidingWindowLimiter, getNativeDiagnostics } = require("../core/runtime/rateLimiter");
const cooldown = require("../core/runtime/middleware/cooldown");
const nativeCore = require("../native");

function measure(label, iterations, operation) {
  const samples = [];
  for (let i = 0; i < iterations; i++) {
    const started = performance.now();
    operation();
    samples.push(performance.now() - started);
  }
  const totalMs = samples.reduce((sum, value) => sum + value, 0);
  return {
    label,
    iterations,
    totalMs: Number(totalMs.toFixed(2)),
    avgUs: Number((totalMs * 1000 / iterations).toFixed(3))
  };
}

function makeCommand(name, category, role = 0) {
  return { config: { name, category, role, usage: name, description: name } };
}

function benchmarkRateLimiter() {
  const iterations = 100000;
  const users = 1000;
  const trials = 3;

  function runJavaScriptReference() {
    const samples = [];
    for (let trial = 0; trial < trials + 1; trial++) {
      const entries = new Map();
      const started = performance.now();
      for (let index = 0; index < iterations; index++) {
        const key = "user-" + (index % users);
        const now = 1000000 + index;
        let entry = entries.get(key);
        if (!entry) {
          entry = { timestamps: [], cursor: 0 };
          entries.set(key, entry);
        }
        while (entry.cursor < entry.timestamps.length &&
               now - entry.timestamps[entry.cursor] > 60000) entry.cursor++;
        if (entry.timestamps.length - entry.cursor < 2000) {
          entry.timestamps.push(now);
          if (entry.cursor >= 64 && entry.cursor * 2 >= entry.timestamps.length) {
            entry.timestamps = entry.timestamps.slice(entry.cursor);
            entry.cursor = 0;
          }
        }
      }
      const elapsed = performance.now() - started;
      if (trial > 0) samples.push(elapsed);
    }
    samples.sort((a, b) => a - b);
    const medianMs = samples[Math.floor(samples.length / 2)];
    return {
      iterations, trials,
      medianTotalMs: Number(medianMs.toFixed(2)),
      avgUs: Number((medianMs * 1000 / iterations).toFixed(3))
    };
  }

  function runRust() {
    const samples = [];
    for (let trial = 0; trial < trials + 1; trial++) {
      const limiter = new SlidingWindowLimiter({
        windowMs: 60000, max: 2000, maxKeys: users + 100
      });
      const started = performance.now();
      for (let index = 0; index < iterations; index++) {
        limiter.allow("user-" + (index % users), 1000000 + index);
      }
      const elapsed = performance.now() - started;
      if (trial > 0) samples.push(elapsed);
      limiter.clear();
    }
    samples.sort((a, b) => a - b);
    const medianMs = samples[Math.floor(samples.length / 2)];
    return {
      iterations, trials,
      nativeActive: true,
      medianTotalMs: Number(medianMs.toFixed(2)),
      avgUs: Number((medianMs * 1000 / iterations).toFixed(3))
    };
  }

  if (!getNativeDiagnostics().active) {
    return { available: false, reason: "Rust domain-core rate limiter is unavailable" };
  }
  const javascriptReference = runJavaScriptReference();
  const rust = runRust();
  return {
    available: true,
    javascriptReference,
    rust,
    speedup: Number((javascriptReference.avgUs / Math.max(rust.avgUs, 0.001)).toFixed(2)),
    note: "JS code exists only as a benchmark reference; production command admission always uses the Rust manager."
  };
}

function benchmarkCooldownManager() {
  const iterations = 100000;
  const users = 1000;
  const trials = 3;

  function runJavaScriptReference() {
    const samples = [];
    for (let trial = 0; trial < trials + 1; trial++) {
      const state = new Map();
      const started = performance.now();
      for (let index = 0; index < iterations; index++) {
        const command = "benchmark";
        const user = "user-" + (index % users);
        let bucket = state.get(command);
        if (!bucket) {
          bucket = new Map();
          state.set(command, bucket);
        }
        const lastUsed = bucket.get(user);
        if (lastUsed !== undefined && 1000000 - lastUsed < 60000) continue;
        bucket.set(user, 1000000);
      }
      const elapsed = performance.now() - started;
      if (trial > 0) samples.push(elapsed);
    }
    samples.sort((a, b) => a - b);
    const medianMs = samples[Math.floor(samples.length / 2)];
    return {
      iterations, users, trials,
      medianTotalMs: Number(medianMs.toFixed(2)),
      avgUs: Number((medianMs * 1000 / iterations).toFixed(3))
    };
  }

  function runRust() {
    const samples = [];
    for (let trial = 0; trial < trials + 1; trial++) {
      const cooldowns = new Map();
      const started = performance.now();
      for (let index = 0; index < iterations; index++) {
        cooldown.consumeCooldown({
          cooldowns,
          commandName: "benchmark",
          userId: "user-" + (index % users),
          cooldownMs: 60000,
          now: 1000000
        });
      }
      const elapsed = performance.now() - started;
      if (trial > 0) samples.push(elapsed);
    }
    samples.sort((a, b) => a - b);
    const medianMs = samples[Math.floor(samples.length / 2)];
    return {
      iterations, users, trials, nativeActive: true,
      medianTotalMs: Number(medianMs.toFixed(2)),
      avgUs: Number((medianMs * 1000 / iterations).toFixed(3))
    };
  }

  if (!cooldown.getNativeDiagnostics().active) {
    return { available: false, reason: "Rust NativeCooldownManager is unavailable" };
  }
  const javascriptReference = runJavaScriptReference();
  const rust = runRust();
  return {
    available: true,
    javascriptReference,
    rust,
    speedup: Number((javascriptReference.avgUs / Math.max(rust.avgUs, 0.001)).toFixed(2)),
    note: "JS code exists only as a benchmark reference; production command cooldowns always use Rust."
  };
}

function benchmarkEventRegistry() {
  const diagnostics = nativeCore.getEventRegistryDiagnostics();
  const Manager = nativeCore.NativeEventRegistryManager;
  if (!diagnostics.loaded || typeof Manager !== "function") {
    return {
      available: false,
      reason: "Persistent Rust event registry manager is not built"
    };
  }

  const eventEntries = [];
  const eventOwners = [];
  const eventOwnerIds = [];
  const commandEntries = [];
  for (let owner = 0; owner < 120; owner++) {
    const key = owner % 24 === 0 ? "topchatcounter"
      : owner % 19 === 0 ? "guard"
      : owner % 17 === 0 ? "noitu"
      : owner % 13 === 0 ? "tlmn"
      : "event-" + owner;
    eventEntries.push({
      owner,
      key,
      hasRun: true,
      types: owner % 11 === 0 ? ["message", "reaction", "message"] : ["message"],
      ignoreCommandMessages: owner % 29 === 0,
      allowCommandMessages: owner % 4 !== 0
    });
    eventOwners.push({ owner, key,
      ignoreCommandMessages: owner % 29 === 0,
      allowCommandMessages: owner % 4 !== 0
    });
    for (const type of (owner % 11 === 0 ? ["message", "reaction", "message"] : ["message"])) {
      if (type === "message") eventOwnerIds.push(owner);
    }

    const commandKey = owner % 23 === 0 ? "anti"
      : owner % 17 === 0 ? "noitu"
      : owner % 13 === 0 ? "tlmn"
      : "command-" + owner;
    commandEntries.push({
      owner,
      key: commandKey,
      hasHandleEvent: true,
      eventTypes: owner % 7 === 0 ? null : owner % 9 === 0 ? [] : ["message"],
      ignoreCommandMessages: owner % 31 === 0,
      allowCommandMessages: owner % 5 !== 0
    });
  }

  const snapshot = { events: eventEntries, commands: commandEntries };
  const manager = new Manager(JSON.stringify(snapshot));
  const eventHandlers = [{ type: "message", owners: eventOwnerIds }];
  const legacyPayload = {
    eventType: "message",
    isCommandMessage: true,
    skipTopchatCounter: true,
    skipGameConsumers: true,
    skipAnti: true,
    skipGuard: true,
    events: eventOwners,
    eventHandlers,
    commandHandlers: commandEntries.map(entry => ({
      owner: entry.owner,
      key: entry.key,
      eventTypes: entry.eventTypes,
      ignoreCommandMessages: entry.ignoreCommandMessages,
      allowCommandMessages: entry.allowCommandMessages
    }))
  };

  function javascriptPlan() {
    const events = [];
    for (const owner of eventOwnerIds) {
      const entry = eventOwners[owner];
      if (entry.key === "topchatcounter" || entry.key === "guard" ||
          entry.key === "noitu" || entry.key === "tlmn" ||
          entry.ignoreCommandMessages || !entry.allowCommandMessages) continue;
      events.push(entry.owner);
    }
    const commands = [];
    for (const entry of commandEntries) {
      if (entry.eventTypes !== null && !entry.eventTypes.includes("message")) continue;
      if (entry.key === "anti" || entry.key === "noitu" || entry.key === "tlmn") continue;
      if (entry.ignoreCommandMessages || !entry.allowCommandMessages) continue;
      commands.push(entry.owner);
    }
    return { events, commands };
  }

  const expected = javascriptPlan();
  const persistent = manager.planDispatch("message", true, true, true, true, true);
  const legacyRaw = nativeCore.tryEventRegistryOperation(
    "event_registry_plan_dispatch", [JSON.stringify(legacyPayload)]
  );
  if (!legacyRaw.used) {
    return { available: false, reason: "Legacy Rust event planner is not available" };
  }
  const legacy = JSON.parse(String(legacyRaw.value));
  if (JSON.stringify(persistent) !== JSON.stringify(expected) ||
      JSON.stringify(legacy) !== JSON.stringify(expected)) {
    throw new Error("Event registry benchmark implementations returned different plans");
  }

  const iterations = 30000;
  const trials = 3;
  function measureTrials(operation) {
    const samples = [];
    for (let trial = 0; trial < trials + 1; trial++) {
      const started = performance.now();
      for (let index = 0; index < iterations; index++) operation();
      const elapsed = performance.now() - started;
      if (trial > 0) samples.push(elapsed);
    }
    samples.sort((left, right) => left - right);
    const medianMs = samples[Math.floor(samples.length / 2)];
    return {
      iterations,
      trials,
      medianTotalMs: Number(medianMs.toFixed(2)),
      avgUs: Number((medianMs * 1000 / iterations).toFixed(3))
    };
  }

  const javascript = measureTrials(javascriptPlan);
  const legacyRust = measureTrials(() => {
    const raw = nativeCore.tryEventRegistryOperation(
      "event_registry_plan_dispatch", [JSON.stringify(legacyPayload)]
    );
    if (!raw.used) throw new Error("Legacy event registry planner stopped working");
    JSON.parse(String(raw.value));
  });
  const persistentRust = measureTrials(() => {
    manager.planDispatch("message", true, true, true, true, true);
  });

  return {
    available: true,
    handlersPerFamily: 120,
    javascript,
    legacyRustJsonPerEvent: legacyRust,
    persistentRustManager: persistentRust,
    speedupVsJavascript: Number((javascript.avgUs / Math.max(persistentRust.avgUs, 0.001)).toFixed(2)),
    speedupVsLegacyRust: Number((legacyRust.avgUs / Math.max(persistentRust.avgUs, 0.001)).toFixed(2)),
    note: "Synthetic event selection throughput only; excludes handler execution, Zalo network/API and JS callback scheduling."
  };
}

function benchmarkMenuLookup() {
  global.users = { admin: ["bench-admin"], support: ["bench-support"] };
  const categories = ["Tiện ích", "Hệ thống", "Nhóm", "Nhạc", "Game", "Giải trí", "AI"];
  const commands = new Map();
  for (let i = 0; i < 3000; i++) {
    const name = i === 0 ? "noitu" : "benchcmd" + i;
    const category = i === 0 ? "Game" : categories[i % categories.length];
    commands.set(name, makeCommand(name, category, i % 17 === 0 ? 2 : i % 5 === 0 ? 1 : 0));
  }

  const expected = folderMenu.__test.collectMenuGroupsFallback(commands, "bench-admin");
  const actual = folderMenu.collectMenuGroups(commands, "bench-admin");
  if (JSON.stringify(actual) !== JSON.stringify(expected)) {
    throw new Error("Rust menu group index differs from the JavaScript reference");
  }

  // Compare the complete index build, including JSON boundary costs, rather
  // than benchmarking only the Rust inner function.
  const baseline = measure("menu-group-index-build (JS reference)", 250, () => {
    folderMenu.__test.collectMenuGroupsFallback(commands, "bench-admin");
  });
  const rust = measure("menu-group-index-build (Rust integration)", 250, () => {
    folderMenu.collectMenuGroups(commands, "bench-admin");
  });

  folderMenu.invalidateMenuGroupIndex(commands);
  folderMenu.resolveMenuGroup(commands, "bench-admin", "game"); // warm once
  const cached = measure("menu-shortcut-resolve (cached)", 20000, () => {
    folderMenu.resolveMenuGroup(commands, "bench-admin", "game");
  });

  const diagnostics = folderMenu.getNativeDiagnostics?.() || {};
  return {
    commands: commands.size,
    nativeActive: diagnostics.active === true,
    baseline,
    rust,
    rustSpeedupVsJavascript: Number((baseline.avgUs / Math.max(rust.avgUs, 0.001)).toFixed(2)),
    cached,
    speedup: Number((baseline.avgUs / Math.max(cached.avgUs, 0.001)).toFixed(1))
  };
}

function benchmarkIntentionalRecallCache() {
  const Native = nativeCore.NativeLruCacheManager;
  const maxEntries = 10000;
  const iterations = 5000;
  const now = 2000000;
  const ttl = 600000;
  const jsSweep = new Map();
  const jsTargetedMap = new Map();
  for (let index = 0; index < maxEntries; index++) {
    const key = "recall-group-" + (index % 50) + "\\u0000message-" + index;
    const record = { expiresAt: now + ttl, source: "benchmark" };
    jsSweep.set(key, record);
    jsTargetedMap.set(key, record);
  }
  const target = "recall-group-49\\u0000message-9999";
  const jsFullSweep = measure("anti-recall (legacy JS full prune)", iterations, () => {
    for (const [key, value] of jsSweep) {
      if (value.expiresAt <= now) jsSweep.delete(key);
    }
    const hit = jsSweep.get(target);
    if (!hit || hit.expiresAt <= now) throw new Error("JS full-sweep lookup failed");
  });
  const jsDirect = measure("anti-recall (JS targeted Map lookup)", iterations, () => {
    const hit = jsTargetedMap.get(target);
    if (!hit || hit.expiresAt <= now) throw new Error("JS targeted lookup failed");
  });
  if (typeof Native !== "function") {
    return { available: false, reason: "Rust LRU manager is not built", jsFullSweep, jsDirect };
  }
  const rust = new Native(maxEntries, ttl);
  for (let index = 0; index < maxEntries; index++) {
    rust.set("recall-group-" + (index % 50) + "\\u0000message-" + index, ttl, now);
  }
  if (!jsTargetedMap.has(target) || !rust.getInclusive(target, now)) {
    throw new Error("Rust Anti-Recall cache lookup differs from JS");
  }
  rust.getInclusive(target, now);
  const rustLookup = measure("anti-recall (Rust persistent LRU lookup)", iterations, () => {
    if (!rust.getInclusive(target, now)) throw new Error("Rust Anti-Recall lookup failed");
  });
  return {
    available: true,
    maxEntries,
    iterations,
    jsFullSweep,
    jsTargetedLookup: jsDirect,
    rust: rustLookup,
    rustSpeedupVsFullSweep: Number((jsFullSweep.avgUs / Math.max(rustLookup.avgUs, 0.001)).toFixed(2)),
    rustSpeedupVsTargetedJs: Number((jsDirect.avgUs / Math.max(rustLookup.avgUs, 0.001)).toFixed(2)),
    note: "Synthetic cache lookup only; compares prior full Map sweep, targeted Map lookup and Rust N-API."
  };
}

function benchmarkErrorJournalRedaction() {
  const input = [
    "request failed",
    "Bearer abc.def.ghi",
    "https://api.example/path?token=very-secret",
    "SUPABASE_SERVICE_KEY=service-secret",
    "Cookie=session-secret",
    "AIza0123456789ABCDEFGHIJKLMN0123456789"
  ].join(" ");
  const iterations = 5000;
  const expected = errorJournal.__test.redactFallback(input);
  const javascript = measure("error-journal-redact (JS reference)", iterations, () => {
    errorJournal.__test.redactFallback(input);
  });
  const previous = process.env.JT_RUST_ERROR_JOURNAL;
  process.env.JT_RUST_ERROR_JOURNAL = "1";
  try {
    const actual = errorJournal.redact(input);
    if (actual !== expected) throw new Error("Rust error-journal redaction differs from JS fallback");
    const diagnostics = errorJournal.getRedactionDiagnostics();
    if (!diagnostics.active) return { available: false, javascript };
    const rust = measure("error-journal-redact (Rust + N-API)", iterations, () => {
      errorJournal.redact(input);
    });
    return {
      available: true,
      javascript,
      rust,
      rustSpeedupVsJavascript: Number((javascript.avgUs / Math.max(rust.avgUs, 0.001)).toFixed(2)),
      productionDefault: "JavaScript; set JT_RUST_ERROR_JOURNAL=1 to opt into Rust",
      note: "Compares secret redaction only; filesystem and JSONL persistence remain in JavaScript."
    };
  } finally {
    if (previous === undefined) delete process.env.JT_RUST_ERROR_JOURNAL;
    else process.env.JT_RUST_ERROR_JOURNAL = previous;
  }
}

function benchmarkAvatarLookup() {
  const uid = "avatar-benchmark-user-099";
  const response = {
    data: {
      avatars: Array.from({ length: 100 }, (_, index) => ({
        userId: "avatar-benchmark-user-" + String(index).padStart(3, "0"),
        avatar_url: index === 99
          ? "https://cdn.example/benchmark-target.jpg"
          : "https://cdn.example/benchmark-" + index + ".jpg"
      }))
    }
  };
  const expected = avatarUrl.__test.pickAvatarByUidFallback(response, uid);
  const previous = process.env.JT_RUST_AVATAR_URLS;
  process.env.JT_RUST_AVATAR_URLS = "1";
  try {
    const actual = avatarUrl.pickAvatarByUid(response, uid);
    if (actual !== expected) {
      throw new Error("Rust avatar lookup differs from the JavaScript reference");
    }
    const javascript = measure("avatar-lookup (JS reference)", 3000, () => {
      avatarUrl.__test.pickAvatarByUidFallback(response, uid);
    });
    const diagnostics = avatarUrl.getNativeDiagnostics?.() || {};
    if (diagnostics.active !== true) {
      return { available: false, nativeActive: false, javascript };
    }
    const rust = measure("avatar-lookup (Rust + JSON boundary)", 3000, () => {
      avatarUrl.pickAvatarByUid(response, uid);
    });
    return {
      available: true,
      nativeActive: true,
      javascript,
      rust,
      rustSpeedupVsJavascript: Number((javascript.avgUs / Math.max(rust.avgUs, 0.001)).toFixed(2)),
      productionDefault: "JavaScript; set JT_RUST_AVATAR_URLS=1 to opt into Rust",
      note: "Includes JS JSON serialization and N-API costs; profile network calls are excluded."
    };
  } finally {
    if (previous === undefined) delete process.env.JT_RUST_AVATAR_URLS;
    else process.env.JT_RUST_AVATAR_URLS = previous;
  }
}

function benchmarkRecoveryResourcePolicy() {
  const fixture = {
    cpuPercent: 95, cpuWarnPercent: 85,
    rssRatio: 0.95, rssWarnRatio: 0.8, rssCriticalRatio: 0.92,
    eventLoopP95Ms: 1200, loopWarnMs: 250, loopCriticalMs: 1000,
    pending: 90, maxPending: 100, queueWarnRatio: 0.75,
    workerBacklogs: ["image"], workerCircuits: ["video"], workerPending: 3
  };
  const iterations = 10000;
  const expected = recovery.__test.buildResourceAlertsFallback(fixture);
  const javascript = measure("recovery-resource-alerts (JS reference)", iterations, () => {
    recovery.__test.buildResourceAlertsFallback(fixture);
  });
  const previous = process.env.JT_RUST_RECOVERY_POLICY;
  process.env.JT_RUST_RECOVERY_POLICY = "1";
  try {
    const actual = recovery.buildResourceAlerts(fixture);
    if (JSON.stringify(actual) !== JSON.stringify(expected)) {
      throw new Error("Rust Recovery policy differs from JavaScript fallback");
    }
    if (!recovery.getNativeDiagnostics().active) return { available: false, javascript };
    const rust = measure("recovery-resource-alerts (Rust + JSON/N-API)", iterations, () => {
      recovery.buildResourceAlerts(fixture);
    });
    return {
      available: true,
      javascript,
      rust,
      rustSpeedupVsJavascript: Number((javascript.avgUs / Math.max(rust.avgUs, 0.001)).toFixed(2)),
      productionDefault: "JavaScript; set JT_RUST_RECOVERY_POLICY=1 to opt into Rust"
    };
  } finally {
    if (previous === undefined) delete process.env.JT_RUST_RECOVERY_POLICY;
    else process.env.JT_RUST_RECOVERY_POLICY = previous;
  }
}

function benchmarkJobQueueScheduler() {
  const Native = nativeCore.NativeJobQueueScheduler;
  if (typeof Native !== "function") return { available: false };
  const rounds = 200;
  const jobsPerRound = 48;
  const javascript = measure("job-queue-scheduler (JS priority queue)", rounds, () => {
    let active = null;
    const pending = [];
    const insert = job => {
      const index = pending.findIndex(item => item.priority < job.priority);
      if (index < 0) pending.push(job);
      else pending.splice(index, 0, job);
    };
    for (let index = 0; index < jobsPerRound; index++) {
      const job = { id: String(index), priority: index % 7 };
      if (!active) active = job;
      else insert(job);
    }
    while (active) active = pending.shift() || null;
  });
  const scheduler = new Native(1, jobsPerRound + 1, 16);
  if (!scheduler.registerLane("benchmark", 1, jobsPerRound, jobsPerRound + 1, false)) {
    throw new Error("Rust job queue benchmark lane registration failed");
  }
  const rust = measure("job-queue-scheduler (Rust persistent manager + N-API)", rounds, () => {
    // Reuse the same long-lived manager as the production integration. Only
    // clear its per-round state; do not include addon construction each time.
    scheduler.clear();
    const active = [];
    for (let index = 0; index < jobsPerRound; index++) {
      const result = JSON.parse(scheduler.enqueue("benchmark", String(index), index % 7));
      if (result.accepted !== true) throw new Error("Rust job queue benchmark enqueue rejected");
      active.push(...result.started);
    }
    while (active.length) {
      const job = active.shift();
      const result = JSON.parse(scheduler.finishJob(job.id));
      active.push(...result.started);
    }
  });
  return {
    available: true,
    rounds,
    jobsPerRound,
    javascript,
    rust,
    rustSpeedupVsJavascript: Number((javascript.avgUs / Math.max(rust.avgUs, 0.001)).toFixed(2)),
    productionDefault: "JavaScript; set JT_RUST_JOB_QUEUE=1 to opt into the Rust scheduler"
  };
}

async function benchmarkTopchatCommandFilter() {
  const counter = require("../plugins/events/topchatCounter");
  const { ThreadType } = require("zalo-client");
  const threadId = "hotpath-command-filter-benchmark";
  global.config = { ...(global.config || {}), prefix: "/" };
  const threadRecord = {
    threadId,
    data: { prefix: "/", bot_enabled: true }
  };
  const Threads = {
    getCachedData() { return threadRecord; },
    async getData() { return threadRecord; }
  };
  const event = {
    type: ThreadType.Group,
    threadId,
    isSelf: false,
    data: {
      uidFrom: "benchmark-user",
      dName: "Benchmark",
      cliMsgId: "benchmark-command",
      content: "/menu",
      msgType: "text",
      ts: String(Date.now())
    }
  };
  const iterations = 500;

  // Baseline reproduces the old listener path: diagnostic snapshot allocation,
  // setImmediate, then a TopChat async handler that reads the same cache and
  // rejects the prefixed command before queueing a write.
  const legacyStartedAt = performance.now();
  for (let i = 0; i < iterations; i++) {
    counter.observeIncomingEvent(event);
    await new Promise((resolve, reject) => {
      setImmediate(() => {
        counter.run({ event, Threads }).then(resolve, reject);
      });
    });
  }
  const legacyMs = performance.now() - legacyStartedAt;

  // Fast path keeps the same event/rejected counters but does not schedule the
  // no-op TopChat Promise or repeat the group-cache lookup.
  const fastStartedAt = performance.now();
  for (let i = 0; i < iterations; i++) {
    counter.observeIncomingEvent(event, { snapshot: false });
    counter.observeRejectedCommand(event);
  }
  const fastMs = performance.now() - fastStartedAt;

  return {
    iterations,
    legacyDeferredNoop: {
      totalMs: Number(legacyMs.toFixed(2)),
      avgUs: Number((legacyMs * 1000 / iterations).toFixed(3))
    },
    directDiagnosticFastPath: {
      totalMs: Number(fastMs.toFixed(2)),
      avgUs: Number((fastMs * 1000 / iterations).toFixed(3))
    },
    speedup: Number((legacyMs / Math.max(fastMs, 0.001)).toFixed(1))
  };
}

function benchmarkAdminGroupRead() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "johntran-hotpath-bench-"));
  const filePath = path.join(dir, "bot_admin_groups.json");
  const groups = Array.from({ length: 500 }, (_, index) => "group-" + index);
  fs.writeFileSync(filePath, JSON.stringify(groups), "utf8");

  try {
    const store = createAdminGroupsStore({ filePath, cacheTtlMs: 5000 });
    const raw = measure("admin-groups-read (raw JSON)", 2000, () => {
      JSON.parse(fs.readFileSync(filePath, "utf8"));
    });
    const cached = measure("admin-groups-read (cached)", 20000, () => {
      store.read();
    });
    return {
      groups: groups.length,
      raw,
      cached,
      diskReadsDuringCachedLoop: store.getStats().diskReads,
      speedup: Number((raw.avgUs / Math.max(cached.avgUs, 0.001)).toFixed(1))
    };
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

function benchmarkUserCommandGate() {
  const iterations = 100000;
  const trials = 3;
  const uid = "ordinary-user";
  const configuredAdmins = ["owner"];
  const runtimeAdmins = ["admin"];
  const runtimeSupport = ["helper"];
  const configuredSupport = ["support"];
  const oldAdminArgs = [uid, configuredAdmins, runtimeAdmins];
  const oldSupportArgs = [uid, runtimeSupport, configuredSupport];
  const oldGateArgs = [false, false, false, false, false, false, false, false, -1];
  const combinedArgs = [
    uid, configuredAdmins, runtimeAdmins, runtimeSupport, configuredSupport,
    false, false, false, false, false, false, -1
  ];

  function run(operation) {
    const samples = [];
    for (let trial = 0; trial < trials + 1; trial++) {
      const started = performance.now();
      for (let index = 0; index < iterations; index++) operation();
      const elapsed = performance.now() - started;
      if (trial > 0) samples.push(elapsed);
    }
    samples.sort((a, b) => a - b);
    return samples[Math.floor(samples.length / 2)];
  }

  if (!nativeCore.getPermissionPolicyDiagnostics?.().loaded ||
      !nativeCore.getRequesterGreetingDiagnostics?.().loaded) {
    return { available: false, reason: "Rust permission/requester addons are not built" };
  }
  const oldThreeCallsMs = run(() => {
    nativeCore.tryRequesterOperation("requester_is_bot_admin", oldAdminArgs);
    nativeCore.tryRequesterOperation("requester_is_support_user", oldSupportArgs);
    nativeCore.tryPermissionPolicyOperation("permission_evaluate_command_gate", oldGateArgs);
  });
  const combinedOneCallMs = run(() => {
    nativeCore.tryPermissionPolicyOperation("permission_evaluate_user_command_gate", combinedArgs);
  });
  return {
    available: true,
    iterations,
    oldThreeCalls: {
      medianTotalMs: Number(oldThreeCallsMs.toFixed(2)),
      avgUs: Number((oldThreeCallsMs * 1000 / iterations).toFixed(3))
    },
    combinedRustGate: {
      medianTotalMs: Number(combinedOneCallMs.toFixed(2)),
      avgUs: Number((combinedOneCallMs * 1000 / iterations).toFixed(3))
    },
    speedup: Number((oldThreeCallsMs / Math.max(combinedOneCallMs, 0.001)).toFixed(2)),
    note: "Synthetic identity+authorization microbenchmark: three old N-API calls versus one combined call; excludes command work and network."
  };
}

function benchmarkCombinedCommandGate() {
  const iterations = 100000;
  const trials = 3;
  const oldRoleArgs = [false, false, false, false];
  const oldGroupArgs = [false, false, false, false, false, false, false];
  const combinedArgs = [false, false, false, false, false, false, false, false, -1];

  function run(operation) {
    const samples = [];
    for (let trial = 0; trial < trials + 1; trial++) {
      const started = performance.now();
      for (let index = 0; index < iterations; index++) operation();
      const elapsed = performance.now() - started;
      if (trial > 0) samples.push(elapsed);
    }
    samples.sort((a, b) => a - b);
    return samples[Math.floor(samples.length / 2)];
  }

  if (!nativeCore.getPermissionPolicyDiagnostics?.().loaded) {
    return { available: false, reason: "Rust permission-policy addon is not built" };
  }
  const oldTwoCallsMs = run(() => {
    nativeCore.tryPermissionPolicyOperation("permission_check_command_role", oldRoleArgs);
    nativeCore.tryPermissionPolicyOperation("permission_evaluate_group", oldGroupArgs);
  });
  const combinedOneCallMs = run(() => {
    nativeCore.tryPermissionPolicyOperation("permission_evaluate_command_gate", combinedArgs);
  });
  return {
    available: true,
    iterations,
    oldTwoCalls: {
      medianTotalMs: Number(oldTwoCallsMs.toFixed(2)),
      avgUs: Number((oldTwoCallsMs * 1000 / iterations).toFixed(3))
    },
    combinedRustGate: {
      medianTotalMs: Number(combinedOneCallMs.toFixed(2)),
      avgUs: Number((combinedOneCallMs * 1000 / iterations).toFixed(3))
    },
    speedup: Number((oldTwoCallsMs / Math.max(combinedOneCallMs, 0.001)).toFixed(2)),
    note: "Synthetic synchronous authorization-only benchmark; excludes command logic and Zalo network/API latency."
  };
}


function benchmarkGroupMessageAdmission() {
  const iterations = 100000;
  const trials = 3;
  const oldEnabledArgs = [true];
  const oldControlArgs = ["/bot status extra", "/"];
  const oldCommandArgs = [true, "bot", "status"];
  const combinedArgs = [true, "/bot status extra", "/"];

  function run(operation) {
    const samples = [];
    for (let trial = 0; trial < trials + 1; trial++) {
      const started = performance.now();
      for (let index = 0; index < iterations; index++) operation();
      const elapsed = performance.now() - started;
      if (trial > 0) samples.push(elapsed);
    }
    samples.sort((a, b) => a - b);
    return samples[Math.floor(samples.length / 2)];
  }

  if (!nativeCore.getGroupStateDiagnostics?.().active) {
    return { available: false, reason: "Rust group-state addon is not active" };
  }

  const oldThreeCallsMs = run(() => {
    nativeCore.tryGroupStateOperation("group_is_enabled", oldEnabledArgs);
    nativeCore.tryGroupStateOperation("group_is_allowed_control_message", oldControlArgs);
    nativeCore.tryGroupStateOperation("group_can_run_command", oldCommandArgs);
  });
  const combinedOneCallMs = run(() => {
    nativeCore.tryGroupStateOperation("group_message_admission", combinedArgs);
  });
  return {
    available: true,
    iterations,
    oldThreeCalls: {
      medianTotalMs: Number(oldThreeCallsMs.toFixed(2)),
      avgUs: Number((oldThreeCallsMs * 1000 / iterations).toFixed(3))
    },
    combinedRustGate: {
      medianTotalMs: Number(combinedOneCallMs.toFixed(2)),
      avgUs: Number((combinedOneCallMs * 1000 / iterations).toFixed(3))
    },
    speedup: Number((oldThreeCallsMs / Math.max(combinedOneCallMs, 0.001)).toFixed(2)),
    note: "Synthetic group-message admission only; excludes event handlers and Zalo network/API latency."
  };
}

async function main() {
  const report = {
    benchmark: "JOHNTRAN-JS hot-path microbenchmark",
    node: process.version,
    note: "Synthetic in-process measurements only; Zalo network/API latency is not included.",
    rateLimiter: benchmarkRateLimiter(),
    cooldownManager: benchmarkCooldownManager(),
    combinedCommandGate: benchmarkCombinedCommandGate(),
    userCommandGate: benchmarkUserCommandGate(),
    groupMessageAdmission: benchmarkGroupMessageAdmission(),
    eventRegistry: benchmarkEventRegistry(),
    menu: benchmarkMenuLookup(),
    avatarLookup: benchmarkAvatarLookup(),
    errorJournalRedaction: benchmarkErrorJournalRedaction(),
    recoveryResourcePolicy: benchmarkRecoveryResourcePolicy(),
    jobQueueScheduler: benchmarkJobQueueScheduler(),
    intentionalRecallCache: benchmarkIntentionalRecallCache(),
    adminGroups: benchmarkAdminGroupRead(),
    topchatCommandFilter: await benchmarkTopchatCommandFilter()
  };
  console.log(JSON.stringify(report, null, 2));
}

main().catch(error => {
  console.error("[benchmark:hotpath] failed:", error?.stack || error);
  process.exitCode = 1;
});
