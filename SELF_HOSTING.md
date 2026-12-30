# NIBI 自托管与 BYO-Relay 指南 / Self-Hosting & BYO-Relay Guide

开源版 NIBI **不包含任何内置中心化服务器或默认中继域名**。未配置自建中继 URL 时，桌面端与内核绝不向任何云端发后台心跳或连接请求。

当你需要在多台机器间接入远端工作区，或用手机端 [NIBI-GO](https://github.com/Ebonyhtx/nibi-go) 远程查看/审批桌面会话时，可以通过以下任意一种自托管方式实现端到端直连：

1. **局域网直连（LAN）**：同一 Wi-Fi / 家庭或办公室局域网内的 `ws://192.168.x.x:<port>`。
2. **Tailscale / Headscale 私有组网**：跨公网零端口映射直连 `ws://100.x.y.z:<port>` 或 `wss://<machine>.<tailnet>.ts.net`。
3. **公网反向代理 TLS（BYO-Relay）**：将自建中继或 `nibi-rs serve` 挂载在自有域名下，通过 `wss://relay.example.com` 访问。

---

## 一、三步启动远端 `nibi-rs serve`

### 第 1 步：获取纯 Rust `nibi-rs` 二进制

- 从 [GitHub Releases](https://github.com/Ebonyhtx/nibi-client/releases) 下载对应架构的 Source Server 归档（`linux-x64` 或 `linux-arm64`），并按 `SHA256SUMS.txt` 校验完整性；
- 或在目标 Linux/Windows 主机直接从源码编译：
  ```bash
  cd kernel
  cargo build --locked -p nibi-kernel-cli --bin nibi-rs --release
  ```

### 第 2 步：启动守护进程

```bash
# 仅监听本机回环（推荐配合 Tailscale Serve 或反向代理）
nibi-rs serve start --host 127.0.0.1 --port 8787

# 或在受信任的局域网 / Tailscale 网卡上监听
nibi-rs serve start --host 0.0.0.0 --port 8787

# 查看运行状态与监听端口
nibi-rs serve status
```

> 也可以在 NIBI 桌面端侧栏 **「远程工作区」** 中通过 SSH 直接拉起远端 Linux 主机上的 `nibi-rs serve`，无需手工管理端口转发。

### 第 3 步：在 NIBI 桌面端配置 BYO-Relay 并配对手机

1. 打开 NIBI 桌面端顶栏 / 菜单中的 **「手机远控（BYO-Relay）」** 面板；
2. 填入你的中继或 `nibi-rs serve` 地址：
   - 局域网示例：`ws://192.168.1.20:8787`
   - Tailscale 示例：`ws://100.64.10.20:8787` 或 `wss://devbox.tailnet.ts.net`
   - 公网自建域名示例：`wss://relay.example.com`
3. （可选）如果自建网关开启了 Bearer 鉴权，填入你的鉴权凭证（**仅驻留当前进程内存，不写入明文配置文件**）；
4. 点击 **「保存并连接」** 后，界面会自动生成带一次性 CSPRNG 配对票据的二维码；使用手机端 NIBI-GO 扫码即可连接。

也可以通过环境变量预填地址与可选凭证：

```bash
export NIBI_RELAY_URL="wss://devbox.tailnet.ts.net"
export NIBI_RELAY_TOKEN="<optional-self-hosted-bearer-token>"
```

---

## 二、常见网络部署模板

### 方案 A：Tailscale Serve（推荐，自动 HTTPS/WSS，无需公网 IP）

在运行 `nibi-rs serve start --host 127.0.0.1 --port 8787` 的主机上执行：

```bash
tailscale serve --bg http://127.0.0.1:8787
```

随后即可在桌面端与 NIBI-GO 中直接填写 `wss://<your-host>.<your-tailnet>.ts.net`。

### 方案 B：Caddy 反向代理（公网自建域名，自动申请 Let's Encrypt 证书）

```caddyfile
relay.example.com {
    reverse_proxy 127.0.0.1:8787
}
```

### 方案 C：Nginx 反向代理（支持 WebSocket 升级）

```nginx
server {
    listen 443 ssl http2;
    server_name relay.example.com;

    # ssl_certificate / ssl_certificate_key ...

    location / {
        proxy_pass http://127.0.0.1:8787;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_set_header Host $host;
        proxy_read_timeout 3600s;
    }
}
```

---

## 三、安全边界与硬约束

NIBI 在桌面端与内核层面对自建中继强制执行以下安全门禁：

- **传输加密约束**：公网域名与公网 IP **强制要求 `wss://` / `https://`**，明文 `ws://` / `http://` 会直接被拒绝；仅对回环（`127.0.0.1` / `::1` / `localhost`）、RFC 1918 私网（`10.0.0.0/8`、`172.16.0.0/12`、`192.168.0.0/16`）、Tailscale CGNAT（`100.64.0.0/10`）、Tailscale IPv6（`fd7a:115c:a1e0::/48`）及 `*.ts.net` / `*.local` 放行局域网明文连接。
- **二维码零长效凭据泄露**：配对二维码 URL 仅编码自建中继地址、路由与一次性 CSPRNG 配对票据（`ticket`），**绝不在 query/fragment 中暴露长期 JWT、API Key 或 Bearer 密钥**。
- **凭据最小落盘**：`<config_dir>/byo-relay.json` 仅保存非敏感的中继 URL，不持久化鉴权 Token。

---

## 四、可选自托管扩展端点（默认全关 / 走公开 GitHub）

开源版所有可选服务端能力默认均处于关闭或本地/GitHub 原生闭环状态；团队内部部署时可按需通过环境变量或界面显式覆盖：

| 能力 | 开源默认行为 | 自托管覆盖方式 |
| --- | --- | --- |
| 模型推理 | 用户自有 API Key / 自定义 Base URL / 本地模型 | 桌面端「设置 → 模型提供方」 |
| 插件市场目录 | 公开 GitHub 仓 `Ebonyhtx/nibi-plugin-catalog`（Raw + jsDelivr 回退） | 插件页「添加源」（支持任意 `https://` 清单 URL 或本地目录） |
| 自动更新 | GitHub Releases (`Ebonyhtx/nibi-client/releases/latest`) + 哈希校验 | `NIBI_UPDATE_FEED_URL`（支持自定义 YAML feed） |
| 会话分享 | 导出脱敏本地单文件 HTML / Markdown | `NIBI_SHARE_API_ORIGIN` / `NIBI_SHARE_WEB_ORIGIN` |
| 问题反馈 | 导出本地脱敏诊断 `.zip` + 打开 GitHub Issues | `NIBI_FEEDBACK_API_BASE` |
| 性能遥测 | **彻底关闭**（默认白名单为空，fail-closed） | 仅源码级显式传入自建白名单时启用 |
| 预装工具镜像 | 默认关闭外部下载（不发请求） | `NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL` |
| 身份登录（OIDC） | 默认关闭（无需账号） | `NIBI_AUTH_ORIGIN` |
