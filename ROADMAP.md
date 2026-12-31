# NIBI 开源演进路线图 / Open-Source Roadmap

NIBI 的目标是打造一个 **纯 Rust 宿主、零 Electron / 零 Node 运行时、本地优先、协议开放、零中心化绑定** 的通用桌面 AI 智能体工作台。本路线图记录已完成的基础里程碑与后续开放演进方向，欢迎通过 [GitHub Issues](https://github.com/Ebonyhtx/nibi-client/issues) 与 [Pull Requests](https://github.com/Ebonyhtx/nibi-client/pulls) 参与讨论与共建。

---

## 已完成里程碑（v4.3.0 · Route B 纯 Rust 宿主与开源去中心化基座）

- **纯 Rust 宿主 + 编译期静态前端架构落地**：`apps/nibi-desktop-gpui` 基于 `tao` + `wry`（Windows WebView2 / Linux `webkit2gtk-4.1`）编译期内嵌白名单化的 Vite Folio Desk 纯前端产物，搭配 `nibi-rs` 内核（`kernel/`）与零外部依赖 `tools/nibi-xtask` 构建、打包（NSIS / 零 FUSE `.AppImage` / `.deb` / `.rpm` / `.pkg.tar.zst` / Source Server）及策略门禁工具链，分发二进制彻底零 Electron、零 Node.js 运行时。
- **彻底去中心化与零付费锁**：
  - 全量移除中心化官服域名、付费插件 License 验签锁、会员充值面板与后台强制轮询；
  - 保留完整的免费安全底座：包 SHA-256 完整性校验、撤销列表与本地细粒度权限开关；
  - 自动更新直连 GitHub Releases；不内置中心化远端插件市场 URL，免费内置技能开箱即用并支持用户自由添加自定义 GitHub / HTTPS / 本地目录插件源；会话分享默认本地独立 HTML/Markdown 导出，反馈默认本地脱敏诊断包 + GitHub Issues；
  - 手机远控升级为 BYO-Relay / 局域网 / Tailscale 自托管直连（一次性 CSPRNG 配对票据）。
- **宣纸书案（Folio Desk）视觉体系**：完整保留宣纸书案字体与样式设计 tokens、定制矢量图标、一体化无边框顶栏、四套宣纸/暗夜高对比度主题、语法高亮、终端与 Windows WebView2 视觉快照回归基座。

---

## 阶段一：开放协议生态（MCP / ACP / 扩展标准化）

- **Model Context Protocol（MCP）深度集成**：
  - 完善 stdio / Streamable HTTP 传输、OAuth/自定义 Header 鉴权与细粒度工具权限审批；
  - 持续增强内核内置 Host MCP 桥（`nibi-rs __internal-host-mcp`），支持将桌面原生能力（CUA、浏览器、本地文件与终端状态）按权限边界安全暴露给任意兼容智能体。
- **Agent Client Protocol（ACP）互通**：
  - 探索将 `nibi-rs app-server` 与桌面前端会话流对齐开放的 ACP 协议语义，允许社区在 NIBI 宣纸工作台中无缝接入第三方纯本地或开源智能体后端。
- **中性扩展规范（`dev.nibi.ext`）与自定义插件源生态**：
  - 全面推广中性的 `dev.nibi.ext` 插件清单与 MCP 元数据命名空间；
  - 完善社区自定义 GitHub / HTTPS / 本地插件源规范、SHA-256 清单生成与纯 Rust / MCP 插件开发模板。

---

## 阶段二：纯 Rust 通用桌面智能体体验深化

- **代码与知识工作流一体化**：
  - 强化基于 `tree-sitter` 的流式代码块、内联语法高亮 Diff 审查、虚拟化多级文件树与大仓库 Git 工作区性能；
  - 增强内嵌浏览器、原生纯 Rust CUA 操控与文档产物预览的协同编排。
- **长任务与多智能体可观测性**：
  - 面向 `RustWorkflowEngine`、子代理协作、后台任务队列与定时自动化提供更清晰的轨迹回放、成本/Token 统计（100% 本地统计）与检查点回滚。
- **跨平台质量与可访问性**：
  - 持续完善 Windows（x64）与 Linux（Wayland / X11）下的 DPI 缩放、IME 输入法、快捷键、无障碍语义与自动化视觉快照回归门禁。

---

## 阶段三：自托管联邦与可验证开源供应链

- **多机自托管与端到端加密中继**：
  - 扩展 `nibi-rs serve` 多工作区管理与健康观测，让开发者可在家庭服务器、云主机与开发机间以统一体验切换；
  - 在 BYO-Relay 之上探索可选端到端加密载荷层，即使经过不受信任的第三方中继也能保护会话内容机密性。
- **可复现构建与供应链溯源**：
  - 在无商业代码签名证书的前提下，持续推进 GitHub Actions 构建溯源证明（SLSA / GitHub Artifact Attestations）、`SHA256SUMS.txt` 与 CycloneDX SBOM 自动化验证。
