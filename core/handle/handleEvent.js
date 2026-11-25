const logger = require("../../utils/logger");
const { wrapForEvent } = require("../runtime/adapters/zalo");
const { ThreadType } = require("zalo-client");
const { performance } = require("node:perf_hooks");
const metrics = require("../metrics");

const Users = require("../runtime/services/userService");
const Threads = require("../runtime/services/threadService");
const { dispatchEvent, classifyEvent } = require("../runtime/eventRegistry");
const { createEventContext } = require("../runtime/eventContext");
const {
  isEnabled: isGroupBotEnabled,
  resolveGameMessageRoutes
} = require("../runtime/groupBotState");

function classifyEventPayload(eventType, eventData, isSelf = false) {
  return classifyEvent({
    eventType,
    isGroupThreadType: eventData?.type === ThreadType.Group,
    eventDataIsGroup: eventData?.isGroup === true,
    isSelfMessage: isSelf === true,
    eventDataIsSelf: eventData?.isSelf === true
  });
}

function isGroupEventPayload(eventType, eventData) {
  return classifyEventPayload(eventType, eventData, false).isGroupEvent;
}

function getDispatchSources(eventType, eventData, isSelf, events, commands, classification = null) {
  const resolved = classification || classifyEventPayload(eventType, eventData, isSelf);
  return { events, commands, onlyAnti: resolved.onlyAnti };
}

async function handleEvent(eventType, eventData, api, isSelf = false, dispatchOptions = {}) {
  // Safety net: suppress every event source when this group has disabled the bot.
  // Use the synchronous hot cache so the event path never waits for a database round-trip.
  const eventClassification = classifyEventPayload(eventType, eventData, isSelf);
  const isGroupEvent = eventClassification.isGroupEvent;
  if (isGroupEvent && eventData?.threadId) {
    const thread = dispatchOptions.threadData || Threads.getCachedData?.(eventData.threadId);
    // Fail closed: an uncached/missing setting remains OFF until /bot on.
    if (!isGroupBotEnabled(thread)) return;
  }

  // Active mini-games get first refusal on plain-text answers. Only a user
  // enrolled in the matching session can consume a message; unrelated group
  // conversations continue through the regular event plugins unchanged.
  if (!dispatchOptions.skipGameConsumers && eventType === "message") {
    // Runtime session lookup stays in JS, but Rust owns eligibility and the
    // Noitu/TLMN route decision used by both listener and safety-net dispatch.
    let noituCommand = null;
    let hasActiveNoituSession = false;
    try {
      noituCommand = require("../../plugins/commands/noitu");
      hasActiveNoituSession = typeof noituCommand?.hasActiveGameForThread === "function"
        ? noituCommand.hasActiveGameForThread(eventData?.threadId)
        : true;
    } catch (error) {
      logger.log("Lỗi kiểm tra phiên Nối Từ: " + (error?.message || error), "error", {
        source: "game-message-consumer",
        groupId: eventData?.threadId
      });
    }

    const routes = resolveGameMessageRoutes({
      hasThreadId: Boolean(String(eventData?.threadId || "").trim()) && eventData?.type != null,
      isGroupThread: isGroupEvent,
      isSelfMessage: isSelf === true || eventData?.isSelf === true,
      allowSelfMessage: global.config?.allow_self_command === true,
      hasActiveNoituSession
    });

    if (routes.noitu && typeof noituCommand?.handleEvent === "function") {
      try {
        const gameApi = wrapForEvent(api, eventData, "noitu-active-game", eventData?.type);
        const consumed = await noituCommand.handleEvent({
          api: gameApi,
          event: eventData,
          eventType,
          isSelf,
          Users,
          Threads,
          threadData: dispatchOptions.threadData || null
        });
        if (consumed === true) {
          return { consumed: true, eventModules: 0, commandModules: 0 };
        }
      } catch (error) {
        logger.log("Lỗi xử lý câu trả lời game: " + (error?.message || error), "error", {
          source: "game-message-consumer",
          groupId: eventData?.threadId
        });
      }
    }
  }

  const sources = getDispatchSources(
    eventType,
    eventData,
    isSelf,
    global.client?.events,
    global.client?.commands,
    eventClassification
  );
  return dispatchEvent({
    events: sources.events,
    commands: sources.commands,
    eventType,
    dispatchOptions: {
      ...dispatchOptions,
      onlyAnti: sources.onlyAnti,
      allowOnlyAnti: global.config?.allow_self_anti === true
    },
    async onEventModule(eventModule, name) {
      const startedAt = performance.now();
      try {
        const context = createEventContext({
          api, eventData, name, eventType, ThreadType, wrapForEvent
        });
        return await eventModule.run({
          api: context.api,
          event: eventData,
          eventType,
          isSelf,
          reply: context.reply,
          Users,
          Threads,
          threadData: dispatchOptions.threadData || null,
          replyData: context.replyData,
          threadType: context.threadType
        });
      } finally {
        metrics.trackListenerStageLatency?.("event:" + name, performance.now() - startedAt);
      }
    },
    async onCommandModule(commandModule, name) {
      const startedAt = performance.now();
      try {
        const context = createEventContext({
          api, eventData, name, eventType, ThreadType, wrapForEvent
        });
        return await commandModule.handleEvent({
          api: context.api,
          event: eventData,
          eventType,
          isSelf,
          reply: context.reply,
          Users,
          Threads,
          threadData: dispatchOptions.threadData || null,
          cachedThreadRecord: dispatchOptions.threadData || null,
          cachedThreadCacheChecked: Boolean(dispatchOptions.threadData),
          replyData: context.replyData,
          threadType: context.threadType
        });
      } finally {
        metrics.trackListenerStageLatency?.("command-event:" + name, performance.now() - startedAt);
      }
    },
    onError(error, kind, name) {
      const label = kind === "event" ? "event" : "handleEvent trong command";
      logger.log(`Lỗi khi xử lý ${label} ${name}: ${error?.stack || error?.message || error}`, "error", { source: kind === "event" ? "event" : "command-event", eventName: name, eventType, isGroup: isGroupEvent || eventType === "group_event", groupId: eventData?.threadId });
    }
  });
}

module.exports = handleEvent;

module.exports._test = { isGroupEventPayload, getDispatchSources };
