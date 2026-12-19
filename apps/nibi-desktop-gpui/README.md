# NIBI Desktop (GPUI)

NIBI 桌面端的 GPUI + gpui-kit 原生壳。当前为独立 Spike：先验证原生窗口、主题、侧栏、会话视图与输入体验，再接入 Rust 内核的 V4 协议替换演示数据。

## 运行

```bash
cd apps/nibi-desktop-gpui
cargo run
```

`rust-toolchain.toml` 固定在 Rust 1.100.0（GPUI Kit 1.0 要求），与 `kernel/` 的 1.95 工具链隔离。

## 当前范围

- 原生三栏工作区：项目/任务侧栏、会话区、输入区。
- 使用 NIBI 宣纸浅（`nibi-light`）配色 token。
- 演示任务与消息；发送消息只更新本地 Markdown 视图，不连接内核。
