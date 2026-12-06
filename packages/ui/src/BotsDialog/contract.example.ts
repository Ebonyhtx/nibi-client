/**
 * ui-bots-dialog 标准调用示例。
 */
import type { BotsDialogOpenOptions } from "./contract.js";
import { createDefaultCommands, formatBotDisplayName } from "./shared.js";

export function exampleBotsDialogSelection(
  botName: string,
  options: BotsDialogOpenOptions = { open: true, entryProvider: "feishu" },
) {
  return {
    options,
    displayName: formatBotDisplayName(botName, "New Bot"),
    defaultCommands: createDefaultCommands(),
  };
}
