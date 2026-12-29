//! TCP 监听与连接的唯一入口（README §4 网络类别）。
//!
//! 与 [`crate::local`] / [`crate::uds`] 对齐：`tokio::net` 的调用只集中在本 crate，
//! 上层（如 `nibi-rs serve`）经本模块绑定监听、接受连接与发起回环探测。
//! 只接受已解析的 [`SocketAddr`]，避免在库内隐式触发 DNS 解析。

use std::io;
use std::net::SocketAddr;

/// TCP 连接流。
pub type TcpStream = tokio::net::TcpStream;

/// 异步 TCP 监听端。
pub struct TcpListener {
    inner: tokio::net::TcpListener,
}

impl TcpListener {
    /// 在指定地址上绑定监听（`port == 0` 时由操作系统分配可用端口）。
    #[expect(
        clippy::disallowed_methods,
        reason = "net is the socket entry (README §4): TCP listener for nibi-rs serve"
    )]
    pub async fn bind(addr: SocketAddr) -> io::Result<Self> {
        Ok(Self {
            inner: tokio::net::TcpListener::bind(addr).await?,
        })
    }

    /// 实际绑定的本地地址（配合 `port == 0` 读取系统分配端口）。
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    /// 接受一条入站 TCP 连接。
    pub async fn accept(&self) -> io::Result<(TcpStream, SocketAddr)> {
        self.inner.accept().await
    }
}

/// 连接指定 TCP 地址（用于服务端自检与回环测试）。
#[expect(
    clippy::disallowed_methods,
    reason = "net is the socket entry (README §4): TCP client stream for nibi-rs serve probes and tests"
)]
pub async fn connect(addr: SocketAddr) -> io::Result<TcpStream> {
    tokio::net::TcpStream::connect(addr).await
}
