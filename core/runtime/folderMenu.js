"use strict";

const FOLDER_ALIASES = Object.freeze({
  tienich: ["tools", "public", "info"],
  hethong: ["admin", "mybot", "hidden"],
  nhom: ["manager", "anti"],
  nhac: ["music"],
  giaitri: ["fun", "entertainment"],
  hanhdong: ["action"],
  game: ["games"],
  ai: ["assistant"]
});

const FOLDER_META = Object.freeze({
  "Tiện ích": { icon: "🧰", slug: "tienich", hint: "Công cụ hỗ trợ" },
  "Hệ thống": { icon: "⚙️", slug: "hethong", hint: "Quản trị hệ thống" },
  "Nhóm": { icon: "🛡️", slug: "nhom", hint: "Quản lý nhóm" },
  "Nhạc": { icon: "🎵", slug: "nhac", hint: "Âm nhạc trực tuyến" },
  "Giải trí": { icon: "🎮", slug: "giaitri", hint: "Giải trí và thư giãn" },
  "Hành động": { icon: "✨", slug: "hanhdong", hint: "Tương tác thành viên" },
  "Game": { icon: "🎮", slug: "game", hint: "Mini-games and fun" },
  "AI": { icon: "🤖", slug: "ai", hint: "Trí tuệ nhân tạo" },
  "Khác": { icon: "📦", slug: "khac", hint: "Các tiện ích khác" }
});

const ALL_FOLDER_KEYS = new Set(["tong", "all", "total", "tatca", "allcommands"]);
const nativeCore = require("../../native");
const { isBotAdmin, isSupportUser } = require("./requesterGreeting");

function normalizeFolder(value) {
  return String(value || "").trim().toLowerCase()
    .normalize("NFD").replace(/[\u0300-\u036f]/g, "")
    .replace(/đ/g, "d").replace(/[^a-z0-9]/g, "");
}

function canSee(command, userId) {
  const role = Number(command?.config?.role || 0);
  if (role === 0) return true;
  if (role === 1) return Boolean(isBotAdmin(userId) || isSupportUser(userId));
  if (role === 2) return Boolean(isBotAdmin(userId));
  return false;
}

function canonicalCategory(value) {
  const key = normalizeFolder(value);
  if (key === "hethong") return "Hệ thống";
  if (key === "tienich") return "Tiện ích";
  return String(value || "Khác").trim() || "Khác";
}

function folderMeta(category) {
  const meta = FOLDER_META[category];
  if (meta) return meta;
  const slug = normalizeFolder(category) || "khac";
  return { icon: "📁", slug, hint: `Các lệnh thuộc nhóm ${category}` };
}

function collectFolders(commands, userId) {
  const groups = new Map();
  for (const command of commands.values()) {
    if (!canSee(command, userId)) continue;
    const category = canonicalCategory(command?.config?.category);
    groups.set(category, (groups.get(category) || 0) + 1);
  }

  return [...groups.entries()].map(([category, count]) => {
    const meta = folderMeta(category);
    return {
      category, name: category, slug: meta.slug,
      aliases: FOLDER_ALIASES[meta.slug] || [],
      icon: meta.icon, description: meta.hint, count
    };
  }).sort((a, b) => a.name.localeCompare(b.name, "vi"));
}

function resolveFolder(commands, userId, value) {
  const key = normalizeFolder(value);
  if (!key || ALL_FOLDER_KEYS.has(key)) return null;
  return collectFolders(commands, userId).find(folder =>
    normalizeFolder(folder.name) === key || folder.slug === key || folder.aliases.includes(key)
  ) || null;
}

function collectFolderCommands(commands, userId, folder) {
  const result = [];
  for (const command of commands.values()) {
    if (!canSee(command, userId)) continue;
    if (canonicalCategory(command?.config?.category) !== folder.category) continue;
    const name = String(command?.config?.name || "").toLowerCase();
    result.push({
      name,
      usage: command?.config?.usage || name,
      description: command?.config?.description || "Chưa có mô tả"
    });
  }
  return result.sort((a, b) => a.name.localeCompare(b.name, "vi"));
}

function collectAllCommands(commands, userId) {
  const folders = collectFolders(commands, userId);
  return folders.map(folder => ({
    ...folder,
    commands: collectFolderCommands(commands, userId, folder)
  }));
}

function renderFolders(folders, prefix, botName, version) {
  const total = folders.reduce((n, folder) => n + folder.count, 0);
  const lines = folders.map((folder, index) =>
    `${String(index + 1).padStart(2, "0")} ${folder.icon} ${folder.name} · ${folder.count} lệnh · ${prefix}${folder.slug}`
  );
  return [
    `╭━━━〔 ${botName} · DANH MỤC 〕━━━╮`,
    `│ 📂 ${folders.length} thư mục · ${total} lệnh`,
    "├────────────────────────",
    ...lines.map(line => `│ ${line}`),
    "├────────────────────────",
    `│ 💡 Gõ ${prefix}<tên thư mục> để xem lệnh`,
    `│ 📚 Gõ ${prefix}folder tổng để xem toàn bộ lệnh`,
    "╰────────────────────────",
    `JOHNTRAN · v${version}`
  ].join("\n");
}

function renderFolder(folder, commands, prefix, botName, version) {
  const lines = commands.map(command =>
    `➜ ${prefix}${command.usage} — ${command.description}`
  );
  return [
    `╭━━━〔 ${folder.icon} ${folder.name.toUpperCase()} 〕━━━╮`,
    `│ ${folder.description}`,
    `│ 📋 Danh sách lệnh · ${commands.length} lệnh`,
    "├────────────────────────",
    ...lines.map(line => `│ ${line}`),
    "├────────────────────────",
    `│ Gõ ${prefix}menu để quay lại danh mục`,
    `╰────────────────────────`,
    `${botName} · v${version}`
  ].join("\n");
}

function renderAllCommands(groups, prefix, botName, version) {
  const total = groups.reduce((sum, group) => sum + group.commands.length, 0);
  const lines = [];
  for (const group of groups) {
    lines.push(`〔${group.icon} ${group.name} · ${group.commands.length}〕`);
    for (const command of group.commands) {
      lines.push(`  • ${prefix}${command.usage} — ${command.description}`);
    }
  }
  return [
    `╭━━━〔 ${botName} · TOÀN BỘ LỆNH 〕━━━╮`,
    `│ ${groups.length} thư mục · ${total} lệnh`,
    "├────────────────────────",
    ...lines.map(line => `│ ${line}`),
    "├────────────────────────",
    `│ Gõ ${prefix}menu để xem thư mục`,
    "╰────────────────────────",
    `JOHNTRAN · v${version}`
  ].join("\n");
}



/*
 * User-facing /menu sections.
 * These are virtual folders built from the real command metadata, not aliases
 * of broad internal categories. Keeping the classifier here makes /menu and
 * shortcuts such as /game, /tools and /admin show the exact same commands.
 */
const MENU_GROUPS = Object.freeze([
  { name: "Info", slug: "info", icon: "💡", description: "Thông tin tài khoản & hướng dẫn" },
  { name: "Utility", slug: "public", icon: "🌐", description: "Tiện ích dùng chung cho mọi người" },
  { name: "Music", slug: "music", icon: "🎵", description: "Tìm kiếm và nghe nhạc" },
  { name: "Game", slug: "game", icon: "🎮", description: "Game và hoạt động giải trí" },
  { name: "Tools", slug: "tools", icon: "🧰", description: "Công cụ tự động và xử lý tác vụ" },
  { name: "Anti", slug: "anti", icon: "🛡️", description: "Bảo vệ nhóm và chống spam" },
  { name: "Group", slug: "manager", icon: "👥", description: "Quản lý thành viên và tin nhắn" },
  { name: "Admin", slug: "admin", icon: "👑", description: "Lệnh dành cho quản trị viên" },
  { name: "Bot", slug: "bot", icon: "🤖", description: "Theo dõi và điều khiển hoạt động bot" },
  { name: "Special", slug: "hidden", icon: "🔒", description: "Các lệnh đặc biệt, không hiển thị công khai" },
  { name: "Test", slug: "test", icon: "🧪", description: "Các lệnh đang thử nghiệm" }
]);

const MENU_COMMAND_GROUPS = Object.freeze({
  info: new Set(["id", "infofb"]),
  public: new Set(["card", "getavt", "getlink", "getvd", "getvoice", "tiktok"]),
  music: new Set(["scl", "lyric"]),
  game: new Set(["noitu"]),
  tools: new Set(["autodown", "autosend", "stk"]),
  test: new Set([]),
  anti: new Set(["anti", "antinude", "antirecall", "antilink", "antispam", "autokick"]),
  manager: new Set(["adduser", "delmsg"]),
  admin: new Set(["adc", "admin", "reloadconfig", "restart", "spam", "spamsticker", "theme"]),
  bot: new Set(["bot", "cmd", "command", "events", "jobs", "stats", "status", "mybot"]),
  hidden: new Set(["girl", "hon", "noi", "vdgirl"])
});

const MENU_COMMAND_GROUP_BY_NAME = new Map();
for (const [slug, names] of Object.entries(MENU_COMMAND_GROUPS)) {
  for (const name of names) {
    if (!MENU_COMMAND_GROUP_BY_NAME.has(name)) MENU_COMMAND_GROUP_BY_NAME.set(name, slug);
  }
}

// A command message only needs to know whether its first token is a menu
// shortcut. Building all visible menu folders on every message used to scan
// every loaded command and sort each folder again. Cache by command Map and
// permission class; loaders explicitly invalidate this cache after hot reload.
const menuGroupIndexCache = new WeakMap();

function menuVisibilityKey(userId) {
  if (isBotAdmin(userId)) return "admin";
  if (isSupportUser(userId)) return "support";
  return "public";
}

function getMenuGroupIndex(commands, userId) {
  if (!(commands instanceof Map)) return new Map();
  const size = commands.size;
  let entry = menuGroupIndexCache.get(commands);
  if (!entry || entry.size !== size) {
    entry = { size, visibility: new Map() };
    menuGroupIndexCache.set(commands, entry);
  }

  const key = menuVisibilityKey(userId);
  let index = entry.visibility.get(key);
  if (!index) {
    // These three visibility classes have identical command visibility for
    // every user in that class, so the index can safely be shared.
    const groups = collectMenuGroups(commands, userId);
    index = new Map(groups.map(group => [group.slug, group]));
    entry.visibility.set(key, index);
  }
  return index;
}

function invalidateMenuGroupIndex(commands) {
  if (commands && (typeof commands === "object" || typeof commands === "function")) {
    menuGroupIndexCache.delete(commands);
  }
}

function shouldOpenMenuShortcut(command, args) {
  return Array.isArray(args) &&
    args.length === 0 &&
    command?.config?.preferCommandOnBare !== true;
}

function menuGroupForCommand(command) {
  const config = command?.config || {};
  const name = String(config.name || "").toLowerCase();
  if (!name || name === "menu") return null;

  const commandGroup = MENU_COMMAND_GROUP_BY_NAME.get(name);
  if (commandGroup) return commandGroup;

  const category = normalizeFolder(config.category);
  if (category === "game") return "game";
  if (category === "tienich" || category === "tie n ich") {
    const name = String(config.name || "").toLowerCase();
    if (["id", "infofb"].includes(name)) return "info";
    if (["card", "getavt", "getlink", "getvd", "getvoice", "tiktok"].includes(name)) return "public";
    return "tools";
  }
  if (category === "nhac" || category === "music") return "music";
  if (category === "anti") return "anti";
  if (["nhom", "quanlynhom", "group", "groupmanagement"].includes(category)) {
    const name = String(config.name || "").toLowerCase();
    if (["anti", "antinude", "antirecall", "antilink", "antispam", "autokick"].includes(name)) return "anti";
    return "manager";
  }
  if (category === "hethong") {
    const name = String(config.name || "").toLowerCase();
    if (["bot", "cmd", "command", "events", "jobs", "stats", "status"].includes(name)) return "bot";
    return "admin";
  }
  if (config.test === true || ["test", "thunghiem", "kiemthu", "testing"].includes(category)) return "test";
  if (["giaitri", "hanhdong", "ai", "khac"].includes(category)) return "hidden";
  return "hidden";
}

function collectMenuGroupsFallback(commands, userId) {
  const buckets = new Map(MENU_GROUPS.map(group => [group.slug, []]));
  for (const command of commands.values()) {
    if (!canSee(command, userId)) continue;
    const slug = menuGroupForCommand(command);
    if (!slug || !buckets.has(slug)) continue;
    const config = command.config || {};
    const name = String(config.name || "").toLowerCase();
    buckets.get(slug).push({
      name,
      usage: config.usage || name,
      description: config.description || "Chưa có mô tả",
      role: Number(config.role || 0)
    });
  }

  return MENU_GROUPS.map(group => {
    const items = buckets.get(group.slug).sort((a, b) => a.name.localeCompare(b.name, "vi"));
    return { ...group, count: items.length, commands: items };
  }).filter(group => group.count > 0);
}

function collectMenuGroups(commands, userId) {
  const isAdmin = Boolean(isBotAdmin(userId));
  const isSupport = Boolean(isSupportUser(userId));
  const payload = {
    isBotAdmin: isAdmin,
    isSupport,
    commands: [...commands.values()].map(command => {
      const config = command?.config || {};
      const name = String(config.name || "").toLowerCase();
      return {
        name,
        category: String(config.category || ""),
        test: config.test === true,
        role: Number(config.role || 0),
        usage: config.usage || name,
        description: config.description || "Chưa có mô tả"
      };
    })
  };

  const native = nativeCore.tryMenuGroupOperation(
    "menu_group_build_index",
    [JSON.stringify(payload)]
  );
  if (native.used && typeof native.value === "string") {
    try {
      const parsed = JSON.parse(native.value);
      if (Array.isArray(parsed) && parsed.every(group =>
        group && typeof group.name === "string" &&
        typeof group.slug === "string" &&
        Array.isArray(group.commands)
      )) {
        // Keep the repository's Vietnamese-aware ordering contract in JS;
        // classification, visibility and grouping are performed by Rust.
        return parsed.map(group => ({
          ...group,
          commands: group.commands.slice().sort((a, b) =>
            String(a.name || "").localeCompare(String(b.name || ""), "vi")
          )
        }));
      }
    } catch {
      // Preserve the tested JavaScript implementation if native output is bad.
    }
  }

  return collectMenuGroupsFallback(commands, userId);
}

function resolveMenuGroup(commands, userId, value) {
  const key = normalizeFolder(value);
  if (!key || ALL_FOLDER_KEYS.has(key)) return null;
  const legacyNames = {
    info: ["info"], public: ["public"], music: ["music"], game: ["game"],
    tools: ["tools"], anti: ["anti"], manager: ["manager"], admin: ["admin"],
    bot: ["bot", "mybot"], hidden: ["hidden"], test: ["test"]
  };
  const group = MENU_GROUPS.find(item =>
    normalizeFolder(item.name) === key ||
    normalizeFolder(item.slug) === key ||
    (legacyNames[item.slug] || []).includes(key)
  );
  if (!group) return null;
  return getMenuGroupIndex(commands, userId).get(group.slug) || null;
}

function collectMenuGroupCommands(commands, userId, group) {
  if (!group) return [];
  const current = resolveMenuGroup(commands, userId, group.slug);
  return current?.commands || [];
}

module.exports = {
  collectFolders, resolveFolder, collectFolderCommands, collectAllCommands,
  canonicalCategory, renderFolders, renderFolder, renderAllCommands,
  normalizeFolder, ALL_FOLDER_KEYS,
  MENU_GROUPS, menuGroupForCommand, collectMenuGroups, resolveMenuGroup, collectMenuGroupCommands,
  invalidateMenuGroupIndex,
  shouldOpenMenuShortcut,
  getNativeDiagnostics: nativeCore.getMenuGroupDiagnostics,
  __test: { collectMenuGroupsFallback }
};
