import { app } from "electron";
import { readCachedBootstrapSettingsRaw } from "./desktopDataBaseDirBootstrap.js";
import { applyEarlyChromiumHardwareAccelerationBootstrap } from "./desktopChromiumHardwareAccelerationBootstrap.js";

applyEarlyChromiumHardwareAccelerationBootstrap(app, readCachedBootstrapSettingsRaw());
