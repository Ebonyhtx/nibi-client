import { useCallback } from "react";
import type { NibiMembershipStatus } from "@nibi/services";
import type { NibiMembershipPhase } from "@/settings/nibiMembershipState.js";

/** No-op in decentralized Route B: no commercial membership checks. */
export function notifyNibiMembershipInvalidated(): void {}

/**
 * Decentralized Route B: all plugins and capabilities are unlocked with zero remote license checks.
 */
export function useNibiMembership(): {
  status: NibiMembershipStatus | null;
  phase: NibiMembershipPhase;
  canUsePaidPlugins: boolean;
  refreshing: boolean;
  refresh: (options?: { force?: boolean }) => Promise<NibiMembershipStatus | null>;
} {
  const refresh = useCallback(async (): Promise<NibiMembershipStatus | null> => null, []);
  return {
    status: null,
    phase: "active",
    canUsePaidPlugins: true,
    refreshing: false,
    refresh,
  };
}
