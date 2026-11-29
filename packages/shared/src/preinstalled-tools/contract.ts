import { z } from "zod";

/**
 * 预装工具契约（桌面预装工具入口，机制借用自上游 preinstalled-document-tools 合同）。
 *
 * `NIBI_PREINSTALLED_TOOLS_AVAILABLE` 的规则：
 * - **用途**：表示「这台电脑可以在 帮助 → 预装工具 中管理预装工具」。插件只用它判断
 *   工具都不可用时给哪种提示：有这个变量，提示查看「帮助 → 预装工具」；没有，保持
 *   原有的安装引导。查找程序不使用这个变量。
 * - **值**：固定为 `1`。插件只判断它是否非空。
 * - **何时注入**：本机桌面总是注入，与安装状态和当前平台是否有资源无关。`<bin>`
 *   可以暂时不存在或为空（半预装场景）。
 * - **优先级**：执行端 Host 给出的值优先。Agent 进程管理在 spawn 边界只采用 Host
 *   的值，不继承用户 shell 或部署命令中的同名值；Host 不注入时，即使继承到同名值
 *   也清除。
 * - **不注入的环境**：远端 Host（SSH、WSL、Docker）、Web 服务端和独立 CLI 不注入
 *   这个变量，也不在 PATH 前加 `<bin>`。
 * - **错误行为**：变量不存在或为空时，插件按非受管环境处理，保持原有的安装引导。
 *   CLI 不解释这个变量，不调度安装。变量只作提示判定，查找只靠 PATH。
 */
export const NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV = "NIBI_PREINSTALLED_TOOLS_AVAILABLE";
export const preinstalledToolsReleaseSchema = z.enum(["production", "preview", "development"]);
export type PreinstalledToolsRelease = z.infer<typeof preinstalledToolsReleaseSchema>;
