import type { BotConfig, BotProvider, BotWorkspaceRef } from "@nibi/shared";
import type { BindCodeState, FeishuRegistrationState, WeixinRegistrationState } from "./shared.js";

/**
 * ui-bots-dialog 对外契约：
 * 管理多渠道 Bot（Telegram / 飞书 / Lark / 微信 / Webhook 等）的配置、扫码接入、/bind 绑定与工作区访问控制。
 */
export interface BotsDialogOpenOptions {
  /** 弹窗是否打开。打开时触发全量配置加载并启动运行态轮询；关闭时清理定时器与进行中的请求标记。 */
  open: boolean;
  /** 从外部快捷入口直达指定渠道时传入；配置加载完毕后选中已有 Bot 或自动创建该渠道草稿。 */
  entryProvider?: BotProvider | null;
}

export interface UiBotsDialogContractState {
  readonly open: boolean;
  readonly selectedBot: BotConfig | null;
  readonly workspaceRefs: readonly BotWorkspaceRef[];
  readonly bindCode: BindCodeState | null;
  readonly feishuRegistration: FeishuRegistrationState | null;
  readonly weixinRegistration: WeixinRegistrationState | null;
}
