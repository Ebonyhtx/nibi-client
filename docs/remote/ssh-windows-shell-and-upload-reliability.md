# SSH 远端 Windows 原生 shell 识别与上传断连收口

> 状态（2026-12-19）：已实现并补齐单测。对应上游 4.2.0 的远端连接修复；NIBI 保留自己的
> `PublicNibiErrorCode` 与 i18n 文案（中文为产品默认语言，其余 9 种语言与上游同步）。

## 问题与根因

1. **Windows 原生 SSH 主机被笼统报成预检失败**
   - Windows OpenSSH 默认 shell 是 cmd / PowerShell，固定的 `/bin/sh` 无法启动。
   - 旧 probe 按英文 stderr 特征判断 Windows；中文 cmd 的 GBK 报错按 UTF-8 解码后是乱码，
     无法命中特征，用户只看到「远端环境检查失败」。
   - 乱码不能作为平台证据：POSIX 登录 shell 的启动脚本或 WSL 的 UTF-16LE 提示都可能产生乱码。
2. **上传期间 SSH 通道断开会让上传 Promise 永不结束**
   - ssh2 在通道断开时可能只销毁 `WriteStream` 并丢弃后续错误，既不发出 `error` 也不发出 `close`。
   - Host 上传 flight 一直占位，后续连接被 `update-in-progress` 阻塞，只能重启应用。
3. **probe 不完整输出被当成空值**
   - 命令退出 0 不代表脚本完整执行；缺失 `PLATFORM` / `ARCH` / `ROOT` / `INSTALLED` / `END`
     曾被默认成空，可能误判平台或把已安装状态覆盖成未安装。

## 行为合同

- `SSHBackend.diagnoseExecFailure()`：
  - 通过远端**默认 shell**执行 `echo %OS% $env:OS`（不经过 `/bin/sh`）。
  - cmd 展开 `%OS%`、PowerShell 展开 `$env:OS`，两者输出 `Windows_NT`；POSIX shell 不展开这两个变量。
  - 输出命中 `Windows_NT` 时抛出带公开码 `remote-platform-unsupported` 的错误；诊断自身失败时保留原错误。
- 环境 probe 在命令非零退出后先调用 `backend.diagnoseExecFailure?.()`；平台不支持错误不包装成
  `SourceServerProbeEnvironmentError`，直接携带公开码上抛，由 UI 显示专用标题与原因。
- `remote-platform-unsupported` 在 UI 映射到 `remote.error.platformUnsupported`（主操作 `details`），
  10 种语言均提供标题与 `.reason` 文案；`PUBLIC_NIBI_ERROR_CODES` 增加该码后，未知/未映射码测试自动覆盖。
- probe 成功退出后校验输出完整性：`PLATFORM`、`ARCH`、`ROOT` 非空，`INSTALLED` 只能是 `0` 或 `1`，
  必须存在 `END` 段；否则抛 `SourceServerProbeEnvironmentError` 并带缺失字段列表。
- SFTP 上传增加通道关闭监听：上传 settle 前收到 `sftp.close` 时以失败类型 `sftp-channel-closed` 拒绝，
  清理两端 stream；该失败**不回退** exec 管道（避免传输已断开后重复上传），保留 `sftp-session` /
  `sftp-write` 的 exec fallback 行为。

## 验收

- `packages/server/test/sshBackend.test.ts`：Windows_NT 诊断走默认 shell；SFTP 通道提前关闭时上传拒绝且不回退。
- `packages/server/test/sourceServerProbe.test.ts`：非零退出调用诊断并透传平台码；缺字段输出被拒绝；
  正常 probe 不回归。
- `packages/ui/test/remoteConnectionPresentation.test.ts`：`remote-platform-unsupported` 映射标题与 `details`。
- `pnpm --dir apps/nibi-cli --filter @nibi/server run typecheck`、根 `pnpm typecheck`、
  `pnpm run check:i18n-keys`、`packages/server` 与 `packages/ui` 定向测试。
