// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { IPlatformService } from "@nibi/shared";
import { createElement } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { NibiIntlProvider } from "@/i18n/IntlProvider.js";
import { UpdateStatusDialogController } from "@/UpdateStatusDialogController.js";

afterEach(() => {
  cleanup();
});

describe("UpdateStatusDialogController error handling", () => {
  it("surfaces inline error instead of leaving unhandled rejection when download fails", async () => {
    const downloadUpdate = vi
      .fn()
      .mockRejectedValue(new Error("Network timeout while fetching update"));
    const platform = {
      openExternal: vi.fn(),
      downloadUpdate,
      cancelUpdateDownload: vi.fn().mockResolvedValue(undefined),
      getAutoUpdatePreferences: vi.fn().mockResolvedValue({ autoDownloadAndInstallUpdates: false }),
      setAutoDownloadAndInstallUpdates: vi.fn().mockResolvedValue(undefined),
      skipUpdateVersion: vi.fn().mockResolvedValue(undefined),
      quitAndInstallUpdate: vi.fn().mockResolvedValue(undefined),
      onSettingsChanged: vi.fn(() => () => {}),
    } as unknown as IPlatformService;

    render(
      createElement(
        NibiIntlProvider,
        { initialLocale: "en-US" },
        createElement(UpdateStatusDialogController, {
          platform,
          version: null,
          updateState: {
            kind: "update-available",
            enabled: true,
            version: "4.1.8",
          },
          open: true,
          onOpenChange: vi.fn(),
          edgeToEdge: true,
        }),
      ),
    );

    const downloadButton = screen.getByRole("button", { name: "Download update" });
    fireEvent.click(downloadButton);

    await waitFor(() => {
      const alert = screen.getByTestId("update-dialog-error");
      expect(alert.getAttribute("role")).toBe("alert");
      expect(alert.textContent).toContain("Network timeout while fetching update");
    });
    expect(downloadUpdate).toHaveBeenCalledTimes(1);
    expect((downloadButton as HTMLButtonElement).disabled).toBe(false);
  });
});
