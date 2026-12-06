# ui-file-menu-actions

Workspace 文件“另存为”菜单项与安全的分块读取导出模块，供顶部按钮、消息附件链接与文件树右键菜单复用。

意图：

- 先将源文件分块读取为完整字节后再触发原生保存对话，防止用户选择写回原路径时先把原文件截断。
- 在桌面端提示已保存到本地，在浏览器下载场景下提示已开始下载。

不变量：

- 单文件读取大小上限为 `MAX_FILE_COPY_BYTES`（50 MiB），非普通文件、尺寸不可用或读取过程中文件变更（大小/mtime 变化）一律抛出显式错误码，不写入损坏数据。
- 当运行环境没有 `platform.saveFile` 或未挂载 workspace `services` 时，`FileSaveAsMenuItem` 整项不渲染，不展示不可用入口。

与其他模块的交集：

- [OpenSplitButton.tsx](../OpenSplitButton.tsx) 与 [message.tsx](../components/ai-elements/message.tsx) 通过 `@/file-menu/index.js` 引入 `FileSaveAsMenuItem`。
