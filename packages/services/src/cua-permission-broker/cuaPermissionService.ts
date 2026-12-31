// Computer Use Helper permission service — pure browser contract & descriptor.
// Self-contained TS type definitions (no @nibi/cua dependency in Route B browser workspace).

import { ServiceChannels } from "@nibi/shared";

import { createServiceDescriptor } from "../descriptors.js";

export type CuaPermissionState = "granted" | "stale" | "denied" | "unknown";

export interface CuaPermissionStatus {
  available?: true;
  platform?: string;
  grantOwner: string | null;
  owner?: { display_name?: string } | null;
  accessibility: CuaPermissionState;
  accessibility_probe_ok?: boolean;
  accessibilityProbeOk?: boolean;
  grantOwnerDisplayName?: string | null;
  screenRecording: CuaPermissionState;
  screenCaptureProbeOk?: boolean;
  idle?: boolean;
  reason?: string;
}

export interface CuaPermissionStatusUnavailable {
  available: false;
  reason: string;
  idle?: boolean;
  grantOwnerDisplayName?: string | null;
}

export type CuaPermissionStatusResult = CuaPermissionStatus | CuaPermissionStatusUnavailable;

export interface CuaPermissionStatusQueryOptions {
  probeScreenCapture?: boolean;
  [key: string]: unknown;
}

export interface CuaPermissionRestartResult {
  ok: boolean;
  reason?: string;
  [key: string]: unknown;
}

export interface CuaPermissionRestartOptions {
  onboardingSessionId?: string;
  reason?: string;
  beforeFreshStart?: () => void;
  [key: string]: unknown;
}

export interface ICuaPermissionService {
  getStatus(
    workspacePath: string,
    workspaceIdentity?: string,
    options?: CuaPermissionStatusQueryOptions,
  ): Promise<CuaPermissionStatusResult>;
  restartHelper(
    workspacePath?: string,
    workspaceIdentity?: string,
    options?: CuaPermissionRestartOptions,
  ): Promise<CuaPermissionRestartResult>;
}

export function isCuaPermissionStatusAvailable(
  result: CuaPermissionStatusResult | undefined,
): result is CuaPermissionStatus {
  return Boolean(result) && typeof result === "object" && result?.available === true;
}

export function shouldRunCuaScreenCaptureProbe(
  _state: CuaPermissionState | undefined,
  _options?: CuaPermissionStatusQueryOptions,
): boolean {
  return false;
}

export const ICuaPermissionService = createServiceDescriptor<ICuaPermissionService>(
  ServiceChannels.CuaPermission,
);
