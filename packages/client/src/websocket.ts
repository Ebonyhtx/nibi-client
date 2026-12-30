import {
  Emitter,
  VSBuffer,
  SocketProtocol,
  ChannelClient,
  type IMessagePassingProtocol,
  type ISocket,
} from "@nibi/rpc";
import type { IServiceAccessor } from "@nibi/services";
import { RemoteServiceAccess } from "./remoteServiceAccess.js";

export interface WebSocketConnectionCloseEvent {
  code: number;
  reason: string;
  wasClean: boolean;
}

export type ProtocolServiceAccessOptions = ConstructorParameters<typeof RemoteServiceAccess>[1];

interface WebSocketConnectionOptions {
  onClose?: (event: WebSocketConnectionCloseEvent) => void;
  onOpenSocket?: (socket: WebSocket) => void;
  serviceAccess?: ProtocolServiceAccessOptions;
}

function wrapBrowserWebSocket(ws: WebSocket): ISocket {
  const onData = new Emitter<VSBuffer>();
  const onClose = new Emitter<void>();
  const onEnd = new Emitter<void>();
  let ended = false;
  let disposed = false;

  const handleMessage = (e: MessageEvent) => {
    onData.fire(VSBuffer.wrap(new Uint8Array(e.data as ArrayBuffer)));
  };
  const detachListeners = () => {
    ws.removeEventListener("message", handleMessage);
    ws.removeEventListener("close", handleClose);
    ws.removeEventListener("error", handleError);
  };
  const emitEndedOnce = () => {
    if (ended || disposed) return;
    ended = true;
    detachListeners();
    onClose.fire();
    onEnd.fire();
  };
  const handleClose = () => {
    emitEndedOnce();
  };
  const handleError = () => {
    emitEndedOnce();
  };

  ws.binaryType = "arraybuffer";
  ws.addEventListener("message", handleMessage);
  ws.addEventListener("close", handleClose);
  ws.addEventListener("error", handleError);

  return {
    onData: onData.event,
    onClose: onClose.event,
    onEnd: onEnd.event,
    write(buffer: VSBuffer) {
      if (ws.readyState === WebSocket.OPEN) {
        ws.send(buffer.buffer as Uint8Array<ArrayBuffer>);
      }
    },
    end() {
      ws.close();
    },
    drain() {
      return Promise.resolve();
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      detachListeners();
      onData.dispose();
      onClose.dispose();
      onEnd.dispose();
      if (ws.readyState === WebSocket.CONNECTING || ws.readyState === WebSocket.OPEN) {
        ws.close();
      }
    },
  };
}

export function connectViaWebSocket(
  wsUrl: string,
  options?: WebSocketConnectionOptions,
): Promise<IServiceAccessor> {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(wsUrl);
    let settled = false;

    const cleanupConnectListeners = () => {
      ws.removeEventListener("error", handleError);
      ws.removeEventListener("open", handleOpen);
    };
    const handleError = () => {
      cleanupConnectListeners();
      if (!settled) {
        settled = true;
        reject(new Error(`WebSocket connection failed: ${wsUrl}`));
      }
    };
    const handleClose = (event: CloseEvent) => {
      cleanupConnectListeners();
      ws.removeEventListener("close", handleClose);
      options?.onClose?.({
        code: event.code,
        reason: event.reason,
        wasClean: event.wasClean,
      });

      if (!settled) {
        settled = true;
        reject(
          new Error(
            event.reason
              ? `WebSocket closed before ready: ${event.reason}`
              : `WebSocket closed before ready (${event.code})`,
          ),
        );
      }
    };
    const handleOpen = () => {
      cleanupConnectListeners();
      settled = true;
      options?.onOpenSocket?.(ws);
      const socket = wrapBrowserWebSocket(ws);
      resolve(connectViaProtocol(new SocketProtocol(socket), options?.serviceAccess));
    };

    ws.addEventListener("error", handleError);
    ws.addEventListener("close", handleClose);
    ws.addEventListener("open", handleOpen);
  });
}

export function connectViaProtocol(
  protocol: IMessagePassingProtocol,
  options: ProtocolServiceAccessOptions = {},
): IServiceAccessor {
  const client = new ChannelClient(protocol);
  return new RemoteServiceAccess(client, options);
}
