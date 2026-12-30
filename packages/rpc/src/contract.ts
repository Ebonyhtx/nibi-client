import type { CancellationToken, Event } from "./foundation.js";

export type RpcChannelName = string;

export interface RpcChannelPort {
  call<TResult, TArg = unknown>(
    command: string,
    arg?: TArg,
    cancellationToken?: CancellationToken,
  ): Promise<TResult>;
  listen<TEvent, TArg = unknown>(event: string, arg?: TArg): Event<TEvent>;
}

export interface RpcChannelClientPort {
  getChannel(channelName: RpcChannelName): RpcChannelPort;
}

export interface RpcChannelServerPort {
  registerChannel(channelName: RpcChannelName, channel: RpcChannelPort): void;
}
