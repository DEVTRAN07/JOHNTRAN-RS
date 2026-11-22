"use strict";

const nativeCore = require("../../../native");

const STORE_SCHEMA_VERSION = 1;
const STORE_TABLES = Object.freeze(["Users", "Threads", "Metrics", "BotStats", "MediaCache"]);

function isPlainObject(value) {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

function toStringArray(values) {
  try {
    return Array.from(values, value => String(value));
  } catch {
    return null;
  }
}

function normalizeStoreData(input, tableNames = STORE_TABLES) {
  if (!isPlainObject(input)) {
    throw new Error("Cấu trúc database JSON không hợp lệ");
  }

  const names = toStringArray(tableNames);
  // Validate table references first, then pass only the compact table shape to Rust.
  // This avoids serializing every user/thread record just to initialize the store schema.
  const tableValues = names ? names.map(name => input[name]) : null;
  const nativeSafe = Boolean(names) &&
    tableValues.every(value => value == null || isPlainObject(value));
  if (nativeSafe) {
    try {
      const shape = Object.create(null);
      for (let index = 0; index < names.length; index += 1) {
        shape[names[index]] = tableValues[index] == null ? null : {};
      }
      const serialized = JSON.stringify(shape);
      if (typeof serialized === "string") {
        const result = nativeCore.tryStorageSchemaOperation(
          "storage_normalize_store_data",
          [serialized, names]
        );
        if (result?.used && typeof result.value === "string") {
          const output = JSON.parse(result.value);
          if (isPlainObject(output)) {
            // Preserve decoded table object references used by existing JsonStore callers.
            for (let index = 0; index < names.length; index += 1) {
              output[names[index]] = tableValues[index] == null ? {} : tableValues[index];
            }
            return output;
          }
        }
      }
    } catch {
      // Non-serializable input retains the compatibility implementation below.
    }
  }

  const output = {};
  for (const name of names || tableNames) {
    const value = input[name];
    if (value != null && !isPlainObject(value)) {
      throw new Error("Bảng " + name + " không phải object hợp lệ");
    }
    output[name] = value || {};
  }
  return output;
}

function countStoreRecords(data, tableNames = Object.keys(data || {})) {
  const names = toStringArray(tableNames);
  if (isPlainObject(data) && names) {
    try {
      // Serialize only record keys, never the full data payload.
      const shape = Object.create(null);
      for (const name of names) {
        const table = data[name];
        shape[name] = isPlainObject(table)
          ? Object.fromEntries(Object.keys(table).map(key => [key, null]))
          : null;
      }
      const serialized = JSON.stringify(shape);
      if (typeof serialized === "string") {
        const result = nativeCore.tryStorageSchemaOperation(
          "storage_count_store_records",
          [serialized, names]
        );
        if (result?.used) return Math.max(0, Number(result.value) || 0);
      }
    } catch {
      // Non-serializable values use the compatibility implementation below.
    }
  }

  let count = 0;
  for (const name of names || tableNames) {
    const table = data?.[name];
    if (isPlainObject(table)) count += Object.keys(table).length;
  }
  return count;
}

module.exports = {
  STORE_SCHEMA_VERSION,
  STORE_TABLES,
  isPlainObject,
  normalizeStoreData,
  countStoreRecords,
  getNativeDiagnostics: nativeCore.getStorageSchemaDiagnostics
};
