const fs = require("fs");
const path = require("path");
const logger = require("./logger");
const { JsonStore } = require("../core/storage");
const { getJsonPersistenceStatus } = require("../core/storage/diagnostics");
const { STORE_TABLES } = require("../src/infrastructure/storage/schema");
cfunction resolveDatabaseConfigFallback(env = process.env) {
  const requestedDriver = String(env.JT_DB_DRIVER || "").trim().toLowerCase();
  if (requestedDriver && !["json", "supabase"].includes(requestedDriver)) {
    throw new Error("JT_DB_DRIVER chỉ nhận json hoặc supabase.");
  }

  const url = String(env.SUPABASE_URL || "").trim();
  // Only the service-role key may be used by this private server-side bot.
  // Anon/publishable keys are intentionally not accepted as a database admin key.
  const serviceKey = String(env.SUPABASE_SECRET_KEY || env.SUPABASE_SERVICE_KEY || "").trim();
  const keyName = env.SUPABASE_SECRET_KEY ? "SUPABASE_SECRET_KEY" : "SUPABASE_SERVICE_KEY";
  const disabled = String(env.SUPABASE_DISABLE || "").trim().toLowerCase() === "true";

  if (disabled && requestedDriver === "supabase") {
    throw new Error("Cấu hình xung đột: JT_DB_DRIVER=supabase nhưng SUPABASE_DISABLE=true.");
  }

  const explicitlyJson = requestedDriver === "json";
  const explicitlySupabase = requestedDriver === "supabase";
  const remoteDatabaseEnabled = String(env.JT_ENABLE_REMOTE_DATABASE || "").trim().toLowerCase() === "true";

  // Old .env files may already contain JT_DB_DRIVER=supabase and credentials.
  // Require a second, deliberate opt-in so a copied template cannot silently
  // restore remote I/O or block startup on a database network round-trip.
  if (!explicitlySupabase || !remoteDatabaseEnabled) {
    return {
      driver: "json",
      url: "",
      serviceKey: "",
      forced: explicitlyJson || disabled || explicitlySupabase
    };
  }

  if (explicitlySupabase && remoteDatabaseEnabled) {
    if (!url || !serviceKey) {
      throw new Error(
        "Thiếu cấu hình Supabase: cần SUPABASE_URL và SUPABASE_SECRET_KEY " +
        "(hoặc SUPABASE_SERVICE_KEY cũ). Không dùng anon/publishable key cho bot."
      );
    }
    return { driver: "supabase", url, serviceKey, keyName, forced: explicitlySupabase };
  }

  return { driver: "json", url: "", serviceKey: "", forced: false };
}


function resolveDatabaseConfig(env = process.env) {
  const input = {
    JT_DB_DRIVER: env.JT_DB_DRIVER ?? null,
    SUPABASE_URL: env.SUPABASE_URL ?? null,
    SUPABASE_SECRET_KEY: env.SUPABASE_SECRET_KEY ?? null,
    SUPABASE_SERVICE_KEY: env.SUPABASE_SERVICE_KEY ?? null,
    SUPABASE_DISABLE: env.SUPABASE_DISABLE ?? null,
    JT_ENABLE_REMOTE_DATABASE: env.JT_ENABLE_REMOTE_DATABASE ?? null
  };

  if (process.env.JT_RUST_CONFIG_CORE !== "0") {
    const result = nativeCore.tryConfigCoreOperation(
      "config_resolve_database_config",
      [JSON.stringify(input)]
    );
    if (result?.used && typeof result.value === "string") {
      const decoded = JSON.parse(result.value);
      if (decoded?.ok !== true || !decoded.config || typeof decoded.config !== "object") {
        throw new Error(decoded?.error || "Rust database config resolver returned an invalid result");
      }
      return decoded.config;
    }

    const diagnostics = nativeCore.getConfigCoreDiagnostics?.();
    if (diagnostics?.loaded && diagnostics?.enabled) {
      throw new Error(
        "Rust database config resolver is unavailable: " +
        (diagnostics?.lastError || diagnostics?.loadError || "native operation missing")
      );
    }
  }

  // Explicit JT_RUST_CONFIG_CORE=0 or an older build keeps a safe compatibility path.
  return resolveDatabaseConfigFallback(env);
}
: "", serviceKey: "", forced: false };
}

const DATABASE_CONFIG = resolveDatabaseConfig();
const PERSISTENT_DIR = process.env.JT_PERSISTENT_DIR || process.env.JT_DB_PERSISTENT_PATH || "";

let db;
let dbFile = null;

if (DATABASE_CONFIG.driver === "supabase") {
  // Load the remote SDK only when an operator explicitly enables it.
  const { SupabaseStore } = require("../core/storage/supabase");
  db = new SupabaseStore(DATABASE_CONFIG.url, DATABASE_CONFIG.serviceKey);
  logger.log("Database: Supabase (bot_threads / bot_users / bot_metrics / bot_stats / bot_media_cache)", "info");
} else {
  if (process.env.SUPABASE_URL || process.env.SUPABASE_SECRET_KEY || process.env.SUPABASE_SERVICE_KEY) {
    logger.log("Database: bỏ qua Supabase credentials vì chưa chọn JT_DB_DRIVER=supabase; đang dùng JSON local.", "warn");
  }

  // Khi có Persistent Disk nhưng không chỉ định JT_DB_FILE, đặt file JSON
  // trực tiếp trong mount path để tránh ghi nhầm vào filesystem tạm của Render.
  dbFile = process.env.JT_DB_FILE ||
    (PERSISTENT_DIR ? path.join(PERSISTENT_DIR, "store.json") : path.join(__dirname, "..", "data", "store.json"));

  // Copy the old master JSON database into the configured disk on first use.
  // The source is retained, and an existing destination is never overwritten.
  const legacyDbFile = path.join(__dirname, "..", "data", "store.json");
  if (PERSISTENT_DIR && !process.env.JT_DB_FILE &&
      path.resolve(legacyDbFile) !== path.resolve(dbFile) &&
      fs.existsSync(legacyDbFile) && !fs.existsSync(dbFile)) {
    fs.mkdirSync(path.dirname(dbFile), { recursive: true });
    fs.copyFileSync(legacyDbFile, dbFile, fs.constants.COPYFILE_EXCL);
    logger.log("Đã sao chép master store.json sang JT_PERSISTENT_DIR; giữ nguyên file nguồn.", "info");
  }

  db = new JsonStore(dbFile, STORE_TABLES);
  logger.log(`Database: JSON store (${dbFile})`, "info");
  if (process.env.RENDER || process.env.RENDER_SERVICE_ID) {
    logger.log("CẢNH BÁO: JSON store trên Render chỉ bền vững khi JT_DB_FILE nằm trong Persistent Disk đã gắn. Cấu hình JT_PERSISTENT_DIR đúng mount path để kiểm tra.", "warn");
  }
}

function isPathInside(filePath, directoryPath) {
  if (!filePath || !directoryPath) return false;
  const relative = path.relative(path.resolve(directoryPath), path.resolve(filePath));
  return relative === "" || (!relative.startsWith("..") && !path.isAbsolute(relative));
}

/**
 * Use the shared filesystem inspector so the storage adapter and Panel agree
 * on what counts as a verified Render disk mount.
 */
function inspectPersistentDisk({ render = Boolean(process.env.RENDER || process.env.RENDER_SERVICE_ID), mountPath = PERSISTENT_DIR, databaseFile = dbFile } = {}) {
  if (!render) {
    return { applicable: false, status: "not_applicable", mounted: null, databaseFileOnDisk: null, mountPath: null };
  }

  const report = getJsonPersistenceStatus(databaseFile || path.join(process.cwd(), "data", "store.json"), {
    RENDER: "true",
    RENDER_SERVICE_ID: "render",
    JT_DB_PERSISTENT_PATH: mountPath || ""
  });
  const rawStatus = report.status;
  const status = rawStatus === "verified-mount" ? "mounted_and_used"
    : rawStatus === "database-outside-disk" ? "database_outside_disk"
      : rawStatus === "mount-not-verified" ? "mount_not_verified"
        : rawStatus === "mount-detected-unverified" ? "mount_detected_unverified"
          : "unknown";

  return {
    applicable: true,
    status,
    rawStatus,
    mounted: rawStatus === "verified-mount" ? true : rawStatus === "mount-not-verified" ? false : null,
    databaseFileOnDisk: rawStatus === "verified-mount"
      ? true
      : rawStatus === "database-outside-disk"
        ? false
        : null,
    mountPath: report.configuredRoot || report.mountPoint || null,
    fsType: report.fsType || null,
    message: report.message
  };
}

function getDatabaseStatus(backend = db, options = {}) {
  if (!backend) {
    return { driver: "unknown", ok: false, message: "Database backend chưa khởi tạo." };
  }

  if (typeof backend.getStatus === "function" && typeof backend.healthCheck === "function") {
    const source = backend.getStatus() || {};
    return {
      driver: "supabase",
      ok: source.ok === true,
      lastSyncAt: source.lastSyncAt || null,
      syncError: source.syncError || null,
      consecutiveFailures: source.consecutiveFailures || 0,
      classified: source.classified || null,
      metrics: source.metrics || null,
      storage: {
        kind: "remote_database",
        persistent: true,
        message: "Dữ liệu được lưu trên Supabase, không phụ thuộc filesystem của Render."
      }
    };
  }

  const source = typeof backend.getStatus === "function" ? (backend.getStatus() || {}) : {};
  const filePath = options.databaseFile || source.filePath || backend.file || dbFile;
  let stat = null;
  if (filePath) {
    try { stat = fs.statSync(path.resolve(filePath)); } catch { /* file chưa được tạo trước lần ghi đầu tiên */ }
  }
  const file = {
    exists: source.fileExists !== undefined ? source.fileExists : Boolean(stat?.isFile()),
    sizeBytes: source.fileSizeBytes != null ? source.fileSizeBytes : (stat?.size || 0),
    modifiedAt: stat?.mtime?.toISOString?.() || null
  };

  const render = options.render !== undefined
    ? Boolean(options.render)
    : Boolean(process.env.RENDER || process.env.RENDER_SERVICE_ID);
  const persistentDisk = inspectPersistentDisk({
    render,
    mountPath: options.persistentDir !== undefined ? options.persistentDir : PERSISTENT_DIR,
    databaseFile: filePath
  });
  const durability = persistentDisk.status === "mounted_and_used" ? "persistent"
    : persistentDisk.status === "database_outside_disk" ? "disk_not_used"
      : persistentDisk.status === "not_applicable" ? "local"
        : "unknown";
  const lastFlushError = source.lastFlushError || source.loadError ||
    backend.lastFlushError || backend.loadError || null;
  const healthy = source.ok !== undefined ? source.ok === true : !lastFlushError;

  return {
    driver: "json",
    ok: healthy,
    ready: source.ready !== undefined ? source.ready : true,
    filePath: filePath ? path.resolve(filePath) : null,
    file,
    lastWriteAt: source.lastWriteAt || null,
    lastFlushAt: source.lastFlushAt || backend.lastFlushAt || null,
    pendingFlush: Boolean(source.pendingFlush),
    tableCounts: source.tableCounts || null,
    lastFlushError,
    persistentDisk,
    storage: {
      kind: "local_json",
      durability,
      persistent: durability === "persistent",
      message: render
        ? (durability === "persistent"
          ? "File JSON nằm trong Persistent Disk đã được xác minh."
          : durability === "disk_not_used"
            ? "JT_DB_FILE nằm ngoài JT_DB_PERSISTENT_PATH."
            : "Chưa xác minh được Persistent Disk; không được coi JSON store là lưu trữ bền vững.")
        : "JSON được lưu trên filesystem của máy chủ hiện tại."
    }
  };
}

/**
 * The storage engines already provide safe write behavior:
 * - JsonStore mutates its in-memory mirror and schedules an atomic disk flush.
 * - SupabaseStore updates its in-memory mirror and queues the remote write.
 *
 * Do not put reads or writes behind a timer queue here. The old 500ms batch
 * queue delayed cold-cache command reads and made controller contracts
 * inconsistent (some callers received Promises while expecting records).
 */
function createDatabaseFacade(backend, options = {}) {
  if (!backend) throw new TypeError("Database backend is required");

  return {
    getData(table, idField, id) {
      return backend.get(table, idField, id);
    },
    saveData(table, idField, id, data) {
      return backend.set(table, idField, id, data);
    },
    async saveDataAndWait(table, idField, id, data) {
      if (typeof backend.setAndWait === "function") {
        return backend.setAndWait(table, idField, id, data);
      }
      const result = await backend.set(table, idField, id, data);
      // Critical writes (money, balances, group switches) wait for the
      // background writer's durable acknowledgement without blocking the
      // Zalo listener's event loop with a full JSON serialization.
      if (typeof backend.flushAndWait === "function") {
        const flushed = await backend.flushAndWait();
        if (flushed !== true) throw new Error("Không thể ghi cấu hình xuống file database");
      } else if (typeof backend.flushSync === "function" && backend.flushSync() === false) {
        throw new Error("Không thể ghi cấu hình nhóm xuống file database");
      }
      return result;
    },
    hasData(table, idField, id) {
      return backend.has(table, idField, id);
    },
    delData(table, idField, id) {
      return backend.delete(table, idField, id);
    },
    allData(table) {
      return backend.all(table);
    },
    // Preserve the synchronous legacy flush() contract for old plugins.
    // New durability-sensitive code uses saveDataAndWait()/flushAndWait().
    flush() {
      if (typeof backend.flushSync === "function") return backend.flushSync();
      if (typeof backend.flush === "function") return backend.flush();
      return undefined;
    },
    flushAndWait() {
      if (typeof backend.flushAndWait === "function") return backend.flushAndWait();
      if (typeof backend.flushSync === "function") return Promise.resolve(backend.flushSync());
      if (typeof backend.flush === "function") return Promise.resolve(backend.flush());
      return Promise.resolve(undefined);
    },
    // Operational status is a memory-only snapshot for realtime listener
    // paths. The full getStatus() below performs file/mount diagnostics and is
    // reserved for Panel/health reporting.
    getOperationalStatus() {
      if (typeof backend.getOperationalStatus === "function") {
        return backend.getOperationalStatus();
      }
      return getDatabaseStatus(backend, options);
    },
    getStatus() {
      return getDatabaseStatus(backend, options);
    },
    async healthCheck() {
      const status = getDatabaseStatus(backend, options);
      if (typeof backend.healthCheck === "function") {
        try {
          const probe = await backend.healthCheck({ tables: ["bot_threads"] });
          return { ...status, ok: status.ok && probe.ok, probe };
        } catch (error) {
          return { ...status, ok: false, probe: { ok: false, error: error.message || String(error), checkedAt: new Date().toISOString() } };
        }
      }
      return {
        ...status,
        probe: {
          ok: status.ok,
          type: "local_file",
          checkedAt: new Date().toISOString(),
          fileExists: status.file?.exists || false,
          error: status.lastFlushError || null
        }
      };
    },
    db: backend
  };
}

const facade = createDatabaseFacade(db, {
  driver: typeof db?.healthCheck === "function" ? "supabase" : "json",
  databaseFile: dbFile,
  persistentDir: PERSISTENT_DIR,
  render: Boolean(process.env.RENDER || process.env.RENDER_SERVICE_ID)
});

module.exports = facade;
module.exports.createDatabaseFacade = createDatabaseFacade;
module.exports.getDatabaseStatus = getDatabaseStatus;
module.exports.inspectPersistentDisk = inspectPersistentDisk;
module.exports.isPathInside = isPathInside;
module.exports.resolveDatabaseConfig = resolveDatabaseConfig;
