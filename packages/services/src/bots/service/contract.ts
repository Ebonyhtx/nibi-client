/**
 * services-bots 对外契约：聚合机器人通道、会话上下文、群聊话题与流式回复协作模块。
 */
export type { BotsServiceDeps, BotsServiceInstance } from "./types.js";
export { botsServiceHelpers, createBotsServiceInstance } from "./index.js";
