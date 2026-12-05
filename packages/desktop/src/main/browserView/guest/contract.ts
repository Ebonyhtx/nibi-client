/**
 * desktop-browser-guest 对外契约：IAB guest 生命周期、residency/recovery、截图录制、CDP 视口与命令分发。
 */
export type {
  BrowserGuestExecutionContext,
  BrowserGuestManagerCallbacks,
  BrowserGuestManagerResidencyOptions,
  BrowserGuestRuntime,
} from "./index.js";
export { createBrowserGuestRuntime, sanitizeBrowserMetaUrl } from "./index.js";
