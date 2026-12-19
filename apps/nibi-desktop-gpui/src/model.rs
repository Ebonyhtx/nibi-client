//! 原生壳 Spike 的演示数据；接入内核后由 V4 协议快照替换。

pub struct DemoTask {
    pub title: &'static str,
    pub meta: &'static str,
    pub markdown: &'static str,
}

pub const DEMO_TASKS: &[DemoTask] = &[
    DemoTask {
        title: "重构 GPUI 原生桌面壳",
        meta: "本地 · 进行中",
        markdown: "# 重构 GPUI 原生桌面壳\n\n这是 NIBI 桌面端在 **GPUI + gpui-kit** 上的第一个原生壳。\n\n当前只验证三件事：\n\n- 原生窗口与宣纸浅主题是否稳定；\n- 侧栏、会话区、输入区的基本交互；\n- 中文排版与 Markdown 渲染质量。\n\n> 下一步接入 `nibi-rs app-server --stdio`，读取真实的项目与会话快照。\n\n```rust\nlet app = gpui_kit::application();\napp.run(move |cx| {\n    gpui_kit::init(cx);\n});\n```\n",
    },
    DemoTask {
        title: "整理下一版发布门槛",
        meta: "本地 · 待处理",
        markdown: "# 整理下一版发布门槛\n\n后续版本必须攒够 **8 个新功能 + 8 个问题修复**，且与上一版至少间隔 **14 天**。\n\n- 不再往 Electron 旧框架堆新功能；\n- 新功能优先落在 GPUI 原生壳；\n- 旧框架仅保留安全与稳定性修复。\n",
    },
    DemoTask {
        title: "验证中文输入与 IME",
        meta: "本地 · 待验证",
        markdown: "# 验证中文输入与 IME\n\n请在下方的原生输入框里输入中文、英文与标点，确认：\n\n1. 输入法组合过程中不丢字；\n2. 回车发送、`Shift+Enter` 换行；\n3. 中文字体回退与光标位置正确。\n",
    },
];
