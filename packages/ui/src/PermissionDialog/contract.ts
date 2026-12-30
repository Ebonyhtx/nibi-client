import type { NibiPermissionOption, NibiPermissionRequest, NibiProvider } from "@nibi/shared";

/**
 * 权限弹窗（PermissionDialog）的 controller 输入契约。
 *
 * 弹窗 UI 本身只负责渲染工具块、选项列表、模式切换确认与反馈输入框，不直接改写会话 store；
 * 所有授权应答都通过 `onRespond` 回传给调用方处理。
 */
export interface PermissionDialogControllerInput {
  /** 待审批的权限请求；requestId 变化时应重置当前高亮与反馈草稿。 */
  request: NibiPermissionRequest;
  /** 当前会话所在工作区绝对路径（供文件摘要与主机展示能力解析）。 */
  workspacePath: string;
  /** 是否运行在手机 Web 远控视口（决定是否启用防 iOS 输入框自动放大字号）。 */
  isWebRemoteControl: boolean;
  /** 审批提交中状态；为 true 时阻止重复点击或快捷键提交。 */
  responding: boolean;
  /** 会话当前权限模式（如 build/edit/plan/guarded/yolo）。 */
  permissionMode?: string;
  /** V4 协议模式切换能力；缺省时不渲染切换确认或目标模式选择器。 */
  modeSwitch?: "choose" | "fullAccessOnly";
  /** 当前模型 provider，用于匹配历史/特定选项文案。 */
  provider?: NibiProvider;
  /** 用户选择任意权限项或提交拒绝/Refine 反馈时的统一回调。 */
  onRespond: (
    requestId: string,
    option: NibiPermissionOption,
    feedback?: string,
    content?: Record<string, unknown>,
  ) => void;
}
