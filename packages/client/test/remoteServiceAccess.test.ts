import { describe, expect, it, vi } from "vitest";
import type { IChannel, IChannelClient } from "@nibi/rpc";
import { IManagedWorktreeService, ISourceServerManagementService } from "@nibi/services";
import { RemoteServiceAccess } from "../src/remoteServiceAccess.js";

const channel: IChannel = {
  call: vi.fn(),
  listen: vi.fn(),
};

describe("RemoteServiceAccess", () => {
  it("公开配置经独立频道 RPC 读取", async () => {
    const call = vi.fn(async () => ({ pluginStoreOrder: null }));
    const requested: string[] = [];
    const services = new RemoteServiceAccess({
      getChannel: (name) => {
        requested.push(name);
        return { call, listen: vi.fn() } as IChannel;
      },
    });
    expect(await services.clientConfigService.getSnapshot({ forceRefresh: true })).toEqual({
      pluginStoreOrder: null,
    });
    expect(requested).toContain("client-config");
    expect(call.mock.calls[0]?.slice(0, 2)).toEqual(["getSnapshot", [{ forceRefresh: true }]]);
  });
});

describe("RemoteServiceAccess optional channels", () => {
  it("does not construct a Source management proxy for scopes that do not publish it", () => {
    const getChannel = vi.fn(() => channel);
    const services = new RemoteServiceAccess({ getChannel } as IChannelClient, {
      sourceServerManagementService: false,
    });

    expect(services.sourceServerManagementService).toBeUndefined();
    expect(getChannel).not.toHaveBeenCalledWith(ISourceServerManagementService.channelName);
  });

  it("only constructs the managed worktree proxy for the local base attachment", async () => {
    const getChannel = vi.fn(() => channel);
    const remote = new RemoteServiceAccess({ getChannel } as IChannelClient);
    expect(remote.managedWorktreeService).toBeUndefined();
    expect(getChannel).not.toHaveBeenCalledWith(IManagedWorktreeService.channelName);

    const local = new RemoteServiceAccess({ getChannel } as IChannelClient, {
      managedWorktreeService: true,
    });
    expect(local.managedWorktreeService).toBeDefined();
    expect(getChannel).toHaveBeenCalledWith(IManagedWorktreeService.channelName);
  });

  it("omits host-only marketing/plugin-ui/app-control proxies unless explicitly enabled", () => {
    const getChannel = vi.fn(() => channel);
    const scoped = new RemoteServiceAccess({ getChannel } as IChannelClient);
    expect(scoped.marketingTouchService).toBeUndefined();
    expect(scoped.pluginUiBridgeService).toBeUndefined();
    expect(scoped.appControlNavigationService).toBeUndefined();

    const local = new RemoteServiceAccess({ getChannel } as IChannelClient, {
      marketingTouchService: true,
      pluginUiBridgeService: true,
      appControlNavigationService: true,
    });
    expect(local.marketingTouchService).toBeDefined();
    expect(local.pluginUiBridgeService).toBeDefined();
    expect(local.appControlNavigationService).toBeDefined();
  });
});

it("MRO02：窗口目录只由显式能力创建，原工作区 project 频道保留", async () => {
  const calls: string[] = [];
  const getChannel = vi.fn((name: string) => ({
    call: async () => {
      calls.push(name);
      return name === "window-project-changes" ? { version: 1 } : { projects: [], tasks: [] };
    },
    listen: vi.fn(),
  }));
  const legacy = new RemoteServiceAccess({ getChannel });
  expect(legacy.windowProjectDirectory).toBeUndefined();
  expect(getChannel).not.toHaveBeenCalledWith("window-project");
  const services = new RemoteServiceAccess({ getChannel }, { windowProjectDirectory: true });
  expect(services.windowProjectDirectory).toBeDefined();
  await services.windowProjectDirectory!.changesService.getCapabilities();
  await services.windowProjectDirectory!.projectService.readTree();
  await services.projectService.readTree();
  expect(calls).toEqual(["window-project-changes", "window-project", "project"]);
});
