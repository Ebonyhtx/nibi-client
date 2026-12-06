/**
 * ui-file-menu-actions 标准调用示例。
 */
import type { FileSaveAsMenuItemContractProps } from "./contract.js";
import { fileSaveSuccessMessageId } from "./fileCopy.js";

export function exampleFileSaveAsAction(path: string): {
  props: FileSaveAsMenuItemContractProps;
  desktopMessageId: string | null;
  webMessageId: string | null;
} {
  return {
    props: {
      path,
      variant: "dropdown",
    },
    desktopMessageId: fileSaveSuccessMessageId({ success: true }, true),
    webMessageId: fileSaveSuccessMessageId({ success: true }, false),
  };
}
