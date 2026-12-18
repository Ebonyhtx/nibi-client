// Bots 弹窗主体（数据加载、二维码注册轮询、绑定激活与右侧卡片均已拆至 BotsDialog/* 子模块）。
import { Bot, Loader2, Plus } from "lucide-react";
import { isFeishuBotProvider, type BotProvider } from "@nibi/shared";
import {
  BOT_PROVIDERS,
  getBotProviderRegionTagLabelId,
  type BotProviderEntryId,
} from "@/botsUi.js";
import {
  BotDangerCard,
  BotReplyGranularityCard,
  BotSummaryCard,
  BoundGroupsCard,
  ProviderIcon,
  ProviderSettingsCard,
  WorkspaceAccessCard,
  formatBotDisplayName,
  runtimeDot,
  useBotsDialogController,
} from "@/BotsDialog/index.js";
import { cn } from "@/components/lib/utils.js";
import { Button } from "@/components/ui/button.js";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog.js";
import { SettingsGroupCard } from "@/settings/SettingsPageParts.js";

export function BotsDialog({
  open,
  onOpenChange,
  entryProvider,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  entryProvider?: BotProvider | null;
}) {
  const controller = useBotsDialogController({ open, entryProvider });
  const { intl } = controller;

  const formatChannelName = (provider: BotProviderEntryId) =>
    intl.formatMessage({ id: `bots.channel.${provider}` });
  const renderChannelName = (provider: BotProviderEntryId) => {
    const regionTagLabelId = getBotProviderRegionTagLabelId(provider);

    return (
      <span className="inline-flex min-w-0 items-center gap-1.5">
        <span className="min-w-0 truncate">{formatChannelName(provider)}</span>
        {regionTagLabelId ? (
          <span className="inline-flex h-5 shrink-0 items-center rounded-full border border-border px-2 text-ui-xs font-medium leading-none text-foreground-subtle">
            {intl.formatMessage({ id: regionTagLabelId })}
          </span>
        ) : null}
      </span>
    );
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        className="flex h-[calc(100vh-6rem)] max-h-168 max-w-4xl flex-col overflow-hidden rounded-2xl"
        onEscapeKeyDown={controller.handleDialogEscapeKeyDown}
      >
        <DialogHeader>
          <div className="flex flex-wrap items-center gap-2">
            <Bot className="size-5 text-foreground" />
            <DialogTitle className="text-ui-lg font-medium text-foreground">
              {intl.formatMessage({ id: "bots.title" })}
            </DialogTitle>
            <DialogDescription className="ml-3">
              {intl.formatMessage({ id: "bots.description" })}
            </DialogDescription>
          </div>
        </DialogHeader>

        {controller.hasStorageIssue ? (
          <div
            role="alert"
            className="flex flex-wrap items-center gap-3 rounded-lg border border-border bg-warning-surface p-3 text-warning-surface-foreground"
          >
            <div className="min-w-0 flex-1 text-ui-base">
              <p className="font-medium">
                {intl.formatMessage({ id: "bots.storageRecovery.title" })}
              </p>
              <p className="mt-1 break-words">
                {intl.formatMessage(
                  { id: "bots.storageRecovery.description" },
                  { files: controller.storageIssues.map((issue) => issue.filename).join(", ") },
                )}
              </p>
            </div>
            <Button
              type="button"
              variant="outline"
              data-testid="bot-storage-recover"
              disabled={controller.recoveringStorage}
              onClick={() => void controller.handleRecoverStorage()}
            >
              {controller.recoveringStorage ? (
                <Loader2 className="mr-2 size-4 animate-spin" />
              ) : null}
              {intl.formatMessage({ id: "bots.storageRecovery.action" })}
            </Button>
          </div>
        ) : null}

        <div className="flex min-h-0 flex-1 flex-col gap-3 md:flex-row">
          <aside className="flex max-h-40 w-full shrink-0 flex-col md:max-h-none md:w-64">
            <div className="min-h-0 flex-1 overflow-y-auto">
              <Button
                type="button"
                variant="outline"
                size="lg"
                onClick={controller.handleBeginAddBot}
                className="mb-3 w-full justify-start gap-2 rounded-xl"
              >
                <Plus className="size-4" />
                <span className="min-w-0 truncate">
                  {intl.formatMessage({ id: "bots.addBot" })}
                </span>
              </Button>
              {controller.config.bots.length === 0 ? (
                <div className="p-4 text-ui-base text-foreground-subtle">
                  {controller.creatingBot
                    ? intl.formatMessage({
                        id: "bots.newBot.selectProviderHint",
                      })
                    : intl.formatMessage({ id: "bots.empty" })}
                </div>
              ) : (
                controller.config.bots.map((bot) => {
                  const runtime = controller.status?.botRuntime.find(
                    (item) => item.botId === bot.id,
                  );
                  const selected = bot.id === controller.selectedBotId;
                  return (
                    <button
                      key={bot.id}
                      type="button"
                      onClick={() => {
                        controller.setCreatingBot(false);
                        controller.setSelectedBotId(bot.id);
                      }}
                      className={cn(
                        "mb-1 w-full rounded-xl px-2.5 pr-4 py-3 text-left transition-colors",
                        selected
                          ? "bg-surface-hover text-foreground"
                          : "text-foreground-subtle hover:bg-surface-hover hover:text-foreground",
                      )}
                    >
                      <div className="flex items-center gap-2">
                        <ProviderIcon
                          provider={bot.provider}
                          className="size-10 shrink-0 object-contain text-foreground-subtle"
                        />
                        <span className="min-w-0 flex-1">
                          <span className="block text-foreground truncate text-ui-base font-medium">
                            {formatBotDisplayName(bot.name, controller.fallbackBotName)}
                          </span>
                          <span className="mt-0.5 flex min-w-0 text-ui-base text-foreground-subtle">
                            {renderChannelName(bot.provider)}
                          </span>
                        </span>
                        <span
                          className={cn(
                            "size-2 shrink-0 rounded-full",
                            runtimeDot(runtime, bot.enabled),
                          )}
                        />
                      </div>
                    </button>
                  );
                })
              )}
            </div>
          </aside>

          <section className="min-w-0 flex-1 overflow-y-auto rounded-xl border border-border bg-background p-4">
            {controller.creatingBot ? (
              <div className="mx-auto flex min-h-full max-w-3xl flex-col justify-start gap-6">
                <div className="space-y-2">
                  <div className="text-ui-lg font-medium">
                    {intl.formatMessage({ id: "bots.newBot.title" })}
                  </div>
                  <p className="max-w-2xl text-ui-base leading-6 text-foreground-subtle">
                    {intl.formatMessage({ id: "bots.newBot.description" })}
                  </p>
                </div>
                <div className="grid gap-3 md:grid-cols-2">
                  {BOT_PROVIDERS.filter((provider) => provider.id !== "webhook").map((provider) => {
                    const implemented = provider.implemented;
                    const isCreatingThisProvider = controller.creatingProvider === provider.id;
                    const isCreatingAnyProvider =
                      controller.creatingProvider !== null || controller.recoveringStorage;
                    return (
                      <button
                        key={provider.id}
                        type="button"
                        disabled={!implemented || isCreatingAnyProvider}
                        aria-busy={isCreatingThisProvider}
                        onClick={() =>
                          implemented ? void controller.handleAddBot(provider.id) : undefined
                        }
                        className={cn(
                          "flex items-start gap-3 rounded-lg border border-card-border bg-card py-4 px-3 text-left transition-colors",
                          implemented && !isCreatingAnyProvider
                            ? "hover:border-input-border-focused hover:bg-surface-hover"
                            : "cursor-not-allowed opacity-60",
                          isCreatingThisProvider &&
                            "border-input-border-focused bg-surface-hover opacity-100",
                        )}
                      >
                        {isCreatingThisProvider ? (
                          <div className="flex size-10 items-center justify-center">
                            <Loader2 className="size-6 shrink-0 animate-spin text-foreground-subtle" />
                          </div>
                        ) : (
                          <ProviderIcon
                            provider={provider.id}
                            className="size-10 shrink-0 text-foreground"
                          />
                        )}
                        <span className="min-w-0 flex-1">
                          <span className="flex min-w-0 text-ui-lg font-medium">
                            {renderChannelName(provider.id)}
                          </span>
                          <span className="mt-1 block text-ui-base text-foreground-subtle">
                            {implemented
                              ? intl.formatMessage({
                                  id: `bots.newBot.providerDescription.${provider.id}`,
                                })
                              : intl.formatMessage({
                                  id: "bots.newBot.comingSoon",
                                })}
                          </span>
                        </span>
                      </button>
                    );
                  })}
                </div>
              </div>
            ) : !controller.selectedBot ? (
              <div className="flex h-full flex-col items-center justify-center gap-3 text-ui-base text-foreground-subtle">
                <Bot className="size-8" />
                <div>{intl.formatMessage({ id: "bots.empty" })}</div>
                <Button variant="outline" size="lg" onClick={controller.handleBeginAddBot}>
                  <Plus className="size-4" />
                  {intl.formatMessage({ id: "bots.addBot" })}
                </Button>
              </div>
            ) : (
              <div className="space-y-4">
                <BotSummaryCard
                  bot={controller.selectedBot}
                  runtime={controller.selectedRuntime}
                  selectedBotDisplayName={controller.selectedBotDisplayName}
                  selectedBotName={controller.selectedBotName}
                  fallbackBotName={controller.fallbackBotName}
                  renaming={controller.renamingBotId === controller.selectedBot.id}
                  onStartRename={controller.startBotNameRename}
                  onCommitNameDraft={controller.commitBotNameDraft}
                  onNameDraftChange={(value) => {
                    const currentBot = controller.selectedBot;
                    if (!currentBot) return;
                    controller.setBotNameDraft({
                      botId: currentBot.id,
                      value,
                    });
                  }}
                  onNameCompositionEnd={() => {
                    controller.botNameCompositionActiveRef.current = false;
                  }}
                  onNameCompositionStart={() => {
                    controller.botNameCompositionActiveRef.current = true;
                  }}
                  onNameInputKeyDown={controller.handleBotNameKeyDown}
                  onPatchBot={controller.patchSelectedBot}
                />

                <ProviderSettingsCard
                  bot={controller.selectedBot}
                  runtime={controller.selectedRuntime}
                  credentialValue={controller.credentialValue}
                  bindCode={controller.bindCode}
                  bindExpired={controller.bindExpired}
                  bindRemainingMs={controller.bindRemainingMs}
                  bindCountdownProgress={controller.bindCountdownProgress}
                  feishuRegistration={controller.feishuRegistration}
                  feishuRegistrationLoading={controller.feishuRegistrationLoading}
                  weixinRegistration={controller.weixinRegistration}
                  weixinRegistrationLoading={controller.weixinRegistrationLoading}
                  weixinActivated={Boolean(controller.selectedBotState?.weixinActivatedAt)}
                  secretSaving={controller.secretSaving}
                  onCredentialValueChange={controller.setCredentialValue}
                  onSaveSecret={() => void controller.handleSaveSecret()}
                  onRemoveSecret={() => void controller.handleRemoveSecret()}
                  onOpenTelegramBotFather={controller.handleOpenTelegramBotFather}
                  onStartWeixinRegistration={() => void controller.handleStartWeixinRegistration()}
                  onStartFeishuRegistration={() => void controller.handleStartFeishuRegistration()}
                  onCreateBindCode={() => void controller.handleCreateBindCode()}
                  onUnbind={() => void controller.handleUnbind()}
                  onCopyBindCommand={() => void controller.copyBindCommand()}
                />

                <SettingsGroupCard>
                  <BotReplyGranularityCard
                    bot={controller.selectedBot}
                    onPatchBot={controller.patchSelectedBot}
                  />

                  {/*
                    暂不暴露命令权限编辑入口，避免用户在 bot 可用前把关键命令关掉。
                    如果要恢复 UI，重新渲染 selectedBot.allowedCommands 的列表并用 patchSelectedBot 保存。
                  */}

                  <WorkspaceAccessCard
                    bot={controller.selectedBot}
                    workspaceRefs={controller.workspaceRefs}
                    loading={controller.workspaceAccessSaving}
                    onPatchAllowedWorkspaces={controller.patchAllowedWorkspaces}
                    onToggleWorkspaceAccess={controller.toggleWorkspaceAccess}
                  />
                </SettingsGroupCard>

                {isFeishuBotProvider(controller.selectedBot.provider) && (
                  <BoundGroupsCard
                    key={controller.selectedBot.id + ":" + controller.selectedBot.providerUserId}
                    bot={controller.selectedBot}
                  />
                )}

                <BotDangerCard onDelete={() => void controller.handleDelete()} />
              </div>
            )}
          </section>
        </div>
      </DialogContent>
    </Dialog>
  );
}
