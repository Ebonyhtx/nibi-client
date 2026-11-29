//! 会话级 MCP（NIBI `createSession.mcpServers`）：每会话一套连接、按会话可见、关闭即释放。

use std::sync::Arc;

use nibi_kernel_api::ids::SessionId;
use nibi_kernel_api::mcp::McpTransportConfig;
use nibi_kernel_api::mcp_session::{McpIsolation, SessionMcpServer};
use nibi_kernel_base::TaskScope;
use serde_json::json;

use super::*;
use crate::mcp::ProjectMcpTrust;
use crate::test_support::{FakeMcp, server, workspace};

fn stdio(name: &str) -> SessionMcpServer {
    SessionMcpServer {
        name: name.to_owned(),
        transport: McpTransportConfig::Stdio {
            command: "node".to_owned(),
            args: Vec::new(),
            env: Default::default(),
            cwd: None,
        },
        always_load: false,
        timeout_ms: None,
        isolation: McpIsolation::Session,
        oauth: None,
        protocol_version: Default::default(),
    }
}

/// 列出一个工具 `echo` 的服务器。
fn echo_server() -> Arc<crate::test_support::Handler> {
    server(json!({"tools": {}}), None, |method, _| match method {
        "tools/list" => Some(Ok(json!({"tools": [
            {"name": "echo", "description": "Echo", "inputSchema": {"type": "object"}}
        ]}))),
        _ => None,
    })
}

fn pools(fake: Arc<FakeMcp>, scope: &TaskScope) -> SessionMcp {
    SessionMcp::new(
        fake,
        scope.spawner(),
        McpSettings::default(),
        crate::clock_tests::TokioClock::new(),
        None,
        None,
        None,
    )
}

#[tokio::test]
async fn each_session_gets_its_own_connections_and_tools() {
    let fake = Arc::new(
        FakeMcp::default()
            .with("files", echo_server())
            .with("other", echo_server()),
    );
    let scope = TaskScope::root("test", |_| {});
    let pools = pools(fake, &scope);
    let first = SessionId::new("sess_a");
    let second = SessionId::new("sess_b");
    // 两个会话各带一个同名服务器（Node 的 isolation=session 缺省：连接不共享）。
    pools.start(&first, &workspace(), vec![stdio("files")]);
    pools.start(&second, &workspace(), vec![stdio("files")]);
    let (first_manager, second_manager) = (
        pools.manager_of(&first).expect("first"),
        pools.manager_of(&second).expect("second"),
    );
    // isolation=session（缺省）：两套连接没有交集。
    let (first_ids, second_ids) = (first_manager.identities(), second_manager.identities());
    assert!(first_ids.iter().all(|id| !second_ids.contains(id)));
    first_manager.wait_ready().await;
    second_manager.wait_ready().await;
    let names = |manager: &Arc<SessionConnections>| -> Vec<String> {
        manager
            .tools()
            .into_iter()
            .map(|tool| tool.name().to_owned())
            .collect()
    };
    assert!(
        names(&first_manager)
            .iter()
            .any(|name| name == "mcp__files__echo")
    );
    // 一个会话的停止不影响另一个。
    pools.stop(&first);
    assert!(pools.manager_of(&first).is_none());
    assert!(pools.manager_of(&second).is_some());
}

#[tokio::test]
async fn a_later_start_replaces_the_previous_set() {
    let fake = Arc::new(
        FakeMcp::default()
            .with("files", echo_server())
            .with("web", echo_server()),
    );
    let scope = TaskScope::root("test", |_| {});
    let pools = pools(fake, &scope);
    let session = SessionId::new("sess_a");
    let first = pools.start(&session, &workspace(), vec![stdio("files")]);
    first.wait_ready().await;
    let second = pools.replace(&session, &workspace(), vec![stdio("web")]);
    second.wait_ready().await;
    assert_ne!(first.identities(), second.identities());
    let tools: Vec<String> = second
        .tools()
        .into_iter()
        .map(|tool| tool.name().to_owned())
        .collect();
    assert!(
        tools.iter().any(|name| name == "mcp__web__echo"),
        "{tools:?}"
    );
    assert!(
        !tools.iter().any(|name| name == "mcp__files__echo"),
        "{tools:?}"
    );
    assert!(pools.manager_of(&session).is_some());
    pools.stop(&session);
    assert!(pools.manager_of(&session).is_none());
}

#[tokio::test]
async fn a_later_start_merges_the_previous_set() {
    let fake = Arc::new(
        FakeMcp::default()
            .with("files", echo_server())
            .with("web", echo_server()),
    );
    let scope = TaskScope::root("test", |_| {});
    let pools = pools(fake, &scope);
    let session = SessionId::new("sess_merge");
    let first = pools.start(&session, &workspace(), vec![stdio("files")]);
    first.wait_ready().await;
    let second = pools.start(&session, &workspace(), vec![stdio("web")]);
    second.wait_ready().await;
    let tools: Vec<String> = second
        .tools()
        .into_iter()
        .map(|tool| tool.name().to_owned())
        .collect();
    assert!(
        tools.iter().any(|name| name == "mcp__files__echo"),
        "{tools:?}"
    );
    assert!(
        tools.iter().any(|name| name == "mcp__web__echo"),
        "{tools:?}"
    );
    pools.stop(&session);
}

#[test]
fn protocol_servers_become_dynamic_config_with_options() {
    let servers = to_servers(vec![
        SessionMcpServer {
            always_load: true,
            timeout_ms: Some(1200),
            ..stdio("files")
        },
        SessionMcpServer {
            name: "cloud".to_owned(),
            transport: McpTransportConfig::Http {
                url: "https://example.invalid/mcp".to_owned(),
                headers: Default::default(),
            },
            always_load: false,
            timeout_ms: None,
            isolation: McpIsolation::Workspace,
            oauth: None,
            protocol_version: Default::default(),
        },
    ]);
    assert_eq!(servers.len(), 2);
    assert_eq!(servers[0].scope, McpScope::Dynamic);
    assert!(servers[0].options.always_load);
    assert_eq!(servers[0].options.timeout_ms, Some(1200));
    assert_eq!(servers[1].options.timeout_ms, None);
    assert!(servers[1].machine.is_none());
}

#[tokio::test]
async fn a_child_session_borrows_its_parents_connections() {
    let fake = Arc::new(FakeMcp::default().with("files", echo_server()));
    let scope = TaskScope::root("test", |_| {});
    let pools = pools(fake, &scope);
    let parent = SessionId::new("sess_parent");
    let child = SessionId::new("sess_child");
    pools.start(&parent, &workspace(), vec![stdio("files")]);
    let parent_manager = pools.manager_of(&parent).expect("parent");
    parent_manager.wait_ready().await;

    // 没继承前子会话没有会话级 MCP（回落到进程级配置）。
    assert!(pools.manager_of(&child).is_none());
    pools.inherit(&parent, &child);
    let child_manager = pools.manager_of(&child).expect("child");
    assert_eq!(parent_manager.identities(), child_manager.identities());
    let names: Vec<String> = child_manager
        .tools()
        .into_iter()
        .map(|tool| tool.name().to_owned())
        .collect();
    assert!(
        names.iter().any(|name| name == "mcp__files__echo"),
        "{names:?}"
    );

    // 子会话关闭只移掉借用条目：父会话的连接还在。
    pools.stop(&child);
    assert!(pools.manager_of(&child).is_none());
    assert!(pools.manager_of(&parent).is_some());
    // 父会话没有会话级 MCP 时继承是空操作。
    pools.inherit(&child, &SessionId::new("sess_grandchild"));
    assert!(
        pools
            .manager_of(&SessionId::new("sess_grandchild"))
            .is_none()
    );
}

fn workspace_at(root: &str) -> nibi_kernel_api::env::WorkspaceRef {
    nibi_kernel_api::env::WorkspaceRef {
        environment: nibi_kernel_api::ids::EnvironmentId::new("local"),
        root: nibi_kernel_api::env::EnvPath::new(root),
    }
}

fn workspace_stdio(name: &str) -> SessionMcpServer {
    SessionMcpServer {
        isolation: McpIsolation::Workspace,
        oauth: None,
        protocol_version: Default::default(),
        ..stdio(name)
    }
}

/// `isolation: "workspace"`：同一工作区的两个会话共用一条连接（Node pool 的 workspace key）。
#[tokio::test]
async fn a_workspace_isolated_server_is_shared_between_sessions() {
    let fake = Arc::new(FakeMcp::default().with("cloud", echo_server()));
    let scope = TaskScope::root("test", |_| {});
    let pools = pools(fake, &scope);
    let (first_session, second_session) = (SessionId::new("sess_a"), SessionId::new("sess_b"));
    pools.start(&first_session, &workspace(), vec![workspace_stdio("cloud")]);
    let first = pools
        .start(
            &second_session,
            &workspace(),
            vec![workspace_stdio("cloud")],
        )
        .clone();
    let second = pools.manager_of(&second_session).expect("second");
    first.wait_ready().await;

    // 共享的那一套是同一条连接；会话自己的（这里为空）各自独立。
    assert_eq!(first.shared_identities(), second.shared_identities());
    assert!(!first.shared_identities().is_empty());
    let tools: Vec<String> = second
        .tools()
        .into_iter()
        .map(|tool| tool.name().to_owned())
        .collect();
    assert!(
        tools.iter().any(|name| name == "mcp__cloud__echo"),
        "{tools:?}"
    );

    // 别的工作区不共享。
    let other = SessionId::new("sess_other");
    let elsewhere = pools.start(
        &other,
        &workspace_at("/w/other"),
        vec![workspace_stdio("cloud")],
    );
    assert_ne!(first.shared_identities(), elsewhere.shared_identities());

    // 引用计数：关掉一个会话，另一个还能用；两个都关掉之后连接释放（再开会是新的）。
    pools.stop(&first_session);
    assert!(pools.manager_of(&second_session).is_some());
    pools.stop(&second_session);
    pools.stop(&other);
    let reopened = pools.start(
        &SessionId::new("sess_again"),
        &workspace(),
        vec![workspace_stdio("cloud")],
    );
    assert_ne!(first.shared_identities(), reopened.shared_identities());
    pools.stop(&SessionId::new("sess_again"));
}

/// 混合集合：会话自己的服务器与工作区共享的服务器在同一个工具表里。
#[tokio::test]
async fn a_session_mixes_its_own_and_shared_servers() {
    let fake = Arc::new(
        FakeMcp::default()
            .with("files", echo_server())
            .with("cloud", echo_server()),
    );
    let scope = TaskScope::root("test", |_| {});
    let pools = pools(fake, &scope);
    let session = SessionId::new("sess_mix");
    let connections = pools.start(
        &session,
        &workspace(),
        vec![stdio("files"), workspace_stdio("cloud")],
    );
    connections.wait_ready().await;
    let tools: Vec<String> = connections
        .tools()
        .into_iter()
        .map(|tool| tool.name().to_owned())
        .collect();
    assert!(
        tools.iter().any(|name| name == "mcp__files__echo"),
        "{tools:?}"
    );
    assert!(
        tools.iter().any(|name| name == "mcp__cloud__echo"),
        "{tools:?}"
    );
    // 两个服务器在两套 manager 里：自己的一套 + 共享的一套。
    assert_eq!(connections.identities().len(), 2);
    assert_eq!(connections.shared_identities().len(), 1);
    // 状态视图合并后按名字排序。
    let view = connections.view();
    assert_eq!(
        view.servers
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        ["cloud", "files"]
    );
    pools.stop(&session);
}

/// 带工作区身份的会话级 MCP（身份从 [`McpSettings::project_trust`] 的同一份快照取）。
fn pools_with_identity(fake: Arc<FakeMcp>, scope: &TaskScope, identity: &str) -> SessionMcp {
    SessionMcp::new(
        fake,
        scope.spawner(),
        McpSettings {
            project_trust: ProjectMcpTrust::from_records(identity, &[], Vec::new(), false),
            ..McpSettings::default()
        },
        crate::clock_tests::TokioClock::new(),
        None,
        None,
        None,
    )
}

/// K3：工作区共享连接的 scope 用 Host 注入的工作区身份（Node `workspaceKey`）：同一身份、
/// 不同根目录（worktree / 别名）的会话共享同一条连接（以前按根路径建键，会话各漂一套）。
#[tokio::test]
async fn sessions_with_the_same_identity_share_across_roots() {
    let fake = Arc::new(FakeMcp::default().with("cloud", echo_server()));
    let scope = TaskScope::root("test", |_| {});
    let pools = pools_with_identity(fake, &scope, "remote:ssh:host:/repo");
    let (first_session, second_session) = (SessionId::new("sess_a"), SessionId::new("sess_b"));
    let first = pools.start(
        &first_session,
        &workspace_at("/w/main"),
        vec![workspace_stdio("cloud")],
    );
    let second = pools.start(
        &second_session,
        &workspace_at("/w/worktree-of-main"),
        vec![workspace_stdio("cloud")],
    );
    first.wait_ready().await;
    assert_eq!(first.shared_identities(), second.shared_identities());
    assert!(!first.shared_identities().is_empty());
    pools.stop(&first_session);
    pools.stop(&second_session);
}

/// K3：同一根目录、不同身份不共享（以前这两者错误地共享同一条连接）。
#[tokio::test]
async fn sessions_with_different_identities_do_not_share_the_same_root() {
    let fake = Arc::new(FakeMcp::default().with("cloud", echo_server()));
    let scope = TaskScope::root("test", |_| {});
    let pools = pools(fake, &scope);
    let (first_session, second_session) = (SessionId::new("sess_a"), SessionId::new("sess_b"));
    let first = pools.start_with_identity(
        &first_session,
        &workspace_at("/w/same"),
        Some("remote:ssh:host:/repo"),
        vec![workspace_stdio("cloud")],
    );
    let second = pools.start_with_identity(
        &second_session,
        &workspace_at("/w/same"),
        Some("local:/w/same"),
        vec![workspace_stdio("cloud")],
    );
    first.wait_ready().await;
    assert_ne!(first.shared_identities(), second.shared_identities());
    assert!(!first.shared_identities().is_empty());
    assert!(!second.shared_identities().is_empty());
    pools.stop(&first_session);
    pools.stop(&second_session);
}

/// K3：缺失身份回退根路径——`workspace_identity()` 为 None 时键取工作区根，与既有行为一致
/// （同根共享，见上面缺省设置的行为测试）。
#[test]
fn a_missing_identity_falls_back_to_the_root() {
    let settings = McpSettings::default();
    assert_eq!(settings.workspace_identity(), None);
    let injected = McpSettings {
        project_trust: ProjectMcpTrust::from_records(
            "remote:ssh:host:/repo",
            &[],
            Vec::new(),
            false,
        ),
        ..McpSettings::default()
    };
    assert_eq!(injected.workspace_identity(), Some("remote:ssh:host:/repo"));
}

// ---- P3 MCP 配置热重载（`SessionMcpConfigSource` 探针 + 失效对账）----

/// 探针与解析都可控的会话 MCP 配置实时来源：`set` 模拟入口侧的配置/插件变化，`resolve_count`
/// 给 memoize 断言用（指纹没变时不做全量解析）。
struct FakeConfigSource {
    state: std::sync::Mutex<FakeConfigState>,
    resolves: std::sync::atomic::AtomicUsize,
}

#[derive(Default)]
struct FakeConfigState {
    identity: Option<String>,
    servers: Vec<SessionMcpServer>,
    fail: bool,
}

impl FakeConfigSource {
    fn new(identity: &str, servers: Vec<SessionMcpServer>) -> Self {
        Self {
            state: std::sync::Mutex::new(FakeConfigState {
                identity: Some(identity.to_owned()),
                servers,
                fail: false,
            }),
            resolves: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn set(&self, identity: &str, servers: Vec<SessionMcpServer>) {
        let mut state = self.state.lock().unwrap();
        state.identity = Some(identity.to_owned());
        state.servers = servers;
    }

    fn hide_identity(&self) {
        self.state.lock().unwrap().identity = None;
    }

    fn fail_resolutions(&self) {
        self.state.lock().unwrap().fail = true;
    }

    fn allow_resolutions(&self) {
        self.state.lock().unwrap().fail = false;
    }

    fn resolve_count(&self) -> usize {
        self.resolves.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl SessionMcpConfigSource for FakeConfigSource {
    async fn identity(&self, _workspace: &WorkspaceRef) -> Option<String> {
        self.state.lock().unwrap().identity.clone()
    }

    async fn resolve(&self, _workspace: &WorkspaceRef) -> Result<Vec<SessionMcpServer>, String> {
        self.resolves
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let state = self.state.lock().unwrap();
        if state.fail {
            return Err("fake source failure".to_owned());
        }
        Ok(state.servers.clone())
    }
}

fn tool_names(connections: &Arc<SessionConnections>) -> Vec<String> {
    connections
        .tools()
        .into_iter()
        .map(|tool| tool.name().to_owned())
        .collect()
}

fn roots_of(fake: &Arc<FakeMcp>, server: &str) -> usize {
    fake.roots()
        .iter()
        .filter(|(name, _)| name == server)
        .count()
}

/// 指纹没变：第一次刷新建立基线（要解析一次），之后的探针只做指纹比较——不做全量解析、
/// 连接原样保留（普通请求路径上只有这次探针）。
#[tokio::test]
async fn an_unchanged_probe_identity_keeps_the_connections() {
    let fake = Arc::new(FakeMcp::default().with("files", echo_server()));
    let scope = TaskScope::root("test", |_| {});
    let pools = pools(fake, &scope);
    let source = Arc::new(FakeConfigSource::new("v1", vec![stdio("files")]));
    pools.set_config_source(source.clone());
    let session = SessionId::new("sess_probe");
    let connections = pools.start(&session, &workspace(), vec![stdio("files")]);
    pools.note_config_servers(&session, vec![stdio("files")]);
    connections.wait_ready().await;
    pools.refresh_config(&session, &workspace()).await;
    assert_eq!(
        source.resolve_count(),
        1,
        "the first refresh resolves once to establish the baseline"
    );
    let before = connections.identities();
    pools.refresh_config(&session, &workspace()).await;
    pools.refresh_config(&session, &workspace()).await;
    assert_eq!(
        source.resolve_count(),
        1,
        "an unchanged identity must not re-resolve"
    );
    assert_eq!(
        pools.manager_of(&session).expect("kept").identities(),
        before,
        "the connections are reused as-is"
    );
    pools.stop(&session);
}

/// 配置面变化：探针翻指纹后下一次刷新直接反映（新增的启动、移除的退役），不需要新会话。
#[tokio::test]
async fn session_servers_follow_config_changes_without_a_new_session() {
    let fake = Arc::new(
        FakeMcp::default()
            .with("files", echo_server())
            .with("web", echo_server()),
    );
    let scope = TaskScope::root("test", |_| {});
    let pools = pools(fake.clone(), &scope);
    let source = Arc::new(FakeConfigSource::new("v1", vec![stdio("files")]));
    pools.set_config_source(source.clone());
    let session = SessionId::new("sess_live");
    let connections = pools.start(&session, &workspace(), vec![stdio("files")]);
    pools.note_config_servers(&session, vec![stdio("files")]);
    connections.wait_ready().await;
    pools.refresh_config(&session, &workspace()).await;
    // 配置面换成 web：files 退役（连接关闭），web 启动。
    source.set("v2", vec![stdio("web")]);
    pools.refresh_config(&session, &workspace()).await;
    let after = pools.manager_of(&session).expect("kept");
    after.wait_ready().await;
    let tools = tool_names(&after);
    assert!(
        tools.iter().any(|name| name == "mcp__web__echo"),
        "{tools:?}"
    );
    assert!(
        !tools.iter().any(|name| name == "mcp__files__echo"),
        "{tools:?}"
    );
    // files 的旧连接退役（旧客户端关闭），且没有为它再建新连接。
    assert!(
        !fake.closed_connections().is_empty(),
        "the retired server's connection is closed: {:?}",
        fake.closed_connections()
    );
    assert_eq!(
        roots_of(&fake, "files"),
        1,
        "the retired server is not reconnected"
    );
    pools.stop(&session);
}

/// 同名服务器的配置变化：换代重启（旧连接退役、新任务接上），工具表保持同一批名字。
#[tokio::test]
async fn a_changed_config_restarts_the_same_named_server() {
    let fake = Arc::new(FakeMcp::default().with("files", echo_server()));
    let scope = TaskScope::root("test", |_| {});
    let pools = pools(fake.clone(), &scope);
    let source = Arc::new(FakeConfigSource::new("v1", vec![stdio("files")]));
    pools.set_config_source(source.clone());
    let session = SessionId::new("sess_gen");
    let connections = pools.start(&session, &workspace(), vec![stdio("files")]);
    pools.note_config_servers(&session, vec![stdio("files")]);
    connections.wait_ready().await;
    pools.refresh_config(&session, &workspace()).await;
    let connections_before = roots_of(&fake, "files");
    // 同名、命令变了：换代 restart。
    let mut changed = stdio("files");
    if let McpTransportConfig::Stdio { args, .. } = &mut changed.transport {
        args.push("--changed".to_owned());
    }
    source.set("v2", vec![changed]);
    pools.refresh_config(&session, &workspace()).await;
    let after = pools.manager_of(&session).expect("kept");
    after.wait_ready().await;
    assert!(
        roots_of(&fake, "files") > connections_before,
        "the server reconnects with the new config"
    );
    let tools = tool_names(&after);
    assert!(
        tools.iter().any(|name| name == "mcp__files__echo"),
        "the tool keeps its name across the restart: {tools:?}"
    );
    pools.stop(&session);
}

/// 解析失败：保持上次集合、不前移身份——下次刷新重试，成功后对账生效（fail-soft）。
#[tokio::test]
async fn a_failed_resolution_keeps_the_previous_servers() {
    let fake = Arc::new(
        FakeMcp::default()
            .with("files", echo_server())
            .with("web", echo_server()),
    );
    let scope = TaskScope::root("test", |_| {});
    let pools = pools(fake.clone(), &scope);
    let source = Arc::new(FakeConfigSource::new("v1", vec![stdio("files")]));
    pools.set_config_source(source.clone());
    let session = SessionId::new("sess_fail");
    let connections = pools.start(&session, &workspace(), vec![stdio("files")]);
    pools.note_config_servers(&session, vec![stdio("files")]);
    connections.wait_ready().await;
    pools.refresh_config(&session, &workspace()).await;
    source.set("v2", vec![stdio("web")]);
    source.fail_resolutions();
    pools.refresh_config(&session, &workspace()).await;
    assert_eq!(
        source.resolve_count(),
        2,
        "the changed identity triggers a resolution attempt"
    );
    let kept = tool_names(&pools.manager_of(&session).expect("kept"));
    assert!(
        kept.iter().any(|name| name == "mcp__files__echo")
            && !kept.iter().any(|name| name == "mcp__web__echo"),
        "the previous servers are kept: {kept:?}"
    );
    // 身份没有前移：下一次刷新重试，成功后生效。
    source.allow_resolutions();
    pools.refresh_config(&session, &workspace()).await;
    assert_eq!(source.resolve_count(), 3, "the refresh is retried");
    let after = pools.manager_of(&session).expect("kept");
    after.wait_ready().await;
    let tools = tool_names(&after);
    assert!(
        tools.iter().any(|name| name == "mcp__web__echo"),
        "{tools:?}"
    );
    pools.stop(&session);
}

/// 探针给不出身份（None）：按「有变化」处理——每次刷新都解析，不把旧集合冻结在会话里（fail-open）。
#[tokio::test]
async fn a_missing_probe_identity_resolves_every_time() {
    let fake = Arc::new(FakeMcp::default().with("files", echo_server()));
    let scope = TaskScope::root("test", |_| {});
    let pools = pools(fake, &scope);
    let source = Arc::new(FakeConfigSource::new("v1", vec![stdio("files")]));
    pools.set_config_source(source.clone());
    let session = SessionId::new("sess_open");
    let connections = pools.start(&session, &workspace(), vec![stdio("files")]);
    pools.note_config_servers(&session, vec![stdio("files")]);
    connections.wait_ready().await;
    source.hide_identity();
    pools.refresh_config(&session, &workspace()).await;
    pools.refresh_config(&session, &workspace()).await;
    assert_eq!(
        source.resolve_count(),
        2,
        "a missing identity treats every refresh as changed"
    );
    pools.stop(&session);
}

/// Host `createSession.mcpServers` 注入的连接不归配置面管：对账不退役、不重启它们；
/// 配置面自己的服务器照常对账（被移除的退役、新增的启动）。
#[tokio::test]
async fn host_injected_servers_survive_the_config_reconcile() {
    let fake = Arc::new(
        FakeMcp::default()
            .with("files", echo_server())
            .with("web", echo_server())
            .with("cloud", echo_server()),
    );
    let scope = TaskScope::root("test", |_| {});
    let pools = pools(fake.clone(), &scope);
    let source = Arc::new(FakeConfigSource::new("v1", vec![stdio("files")]));
    pools.set_config_source(source.clone());
    let session = SessionId::new("sess_host");
    let connections = pools.start(&session, &workspace(), vec![stdio("files")]);
    pools.note_config_servers(&session, vec![stdio("files")]);
    connections.wait_ready().await;
    // Host 后装 web（创建期配置的另一半）。
    let merged = pools.start(&session, &workspace(), vec![stdio("web")]);
    merged.wait_ready().await;
    pools.refresh_config(&session, &workspace()).await;
    // 配置面换成 cloud：files 退役、cloud 启动、web（Host 注入）不动。
    source.set("v2", vec![stdio("cloud")]);
    pools.refresh_config(&session, &workspace()).await;
    let after = pools.manager_of(&session).expect("kept");
    after.wait_ready().await;
    let tools = tool_names(&after);
    assert!(
        tools.iter().any(|name| name == "mcp__web__echo"),
        "the host server keeps its connection: {tools:?}"
    );
    assert!(
        tools.iter().any(|name| name == "mcp__cloud__echo"),
        "{tools:?}"
    );
    assert!(
        !tools.iter().any(|name| name == "mcp__files__echo"),
        "{tools:?}"
    );
    let closed = fake.closed_connections();
    // files 的旧客户端被关闭（对账退役）；web（Host 注入）的连接原样保留、也没有重连。
    assert!(
        !closed.is_empty(),
        "the retired config server's connection is closed"
    );
    assert_eq!(
        roots_of(&fake, "web"),
        1,
        "the host server keeps its single connection"
    );
    assert_eq!(
        roots_of(&fake, "files"),
        2,
        "the retired server is not reconnected (its second connection is the host install's rebuild)"
    );
    pools.stop(&session);
}

/// 继承的连接面不参与对账：子会话不做探针，父会话照常刷新自己的连接面。
#[tokio::test]
async fn inherited_connections_are_not_reconciled() {
    let fake = Arc::new(
        FakeMcp::default()
            .with("files", echo_server())
            .with("web", echo_server()),
    );
    let scope = TaskScope::root("test", |_| {});
    let pools = pools(fake.clone(), &scope);
    let source = Arc::new(FakeConfigSource::new("v1", vec![stdio("files")]));
    pools.set_config_source(source.clone());
    let (parent, child) = (SessionId::new("sess_parent"), SessionId::new("sess_child"));
    let connections = pools.start(&parent, &workspace(), vec![stdio("files")]);
    pools.note_config_servers(&parent, vec![stdio("files")]);
    connections.wait_ready().await;
    pools.inherit(&parent, &child);
    source.set("v2", vec![stdio("web")]);
    pools.refresh_config(&child, &workspace()).await;
    assert_eq!(
        source.resolve_count(),
        0,
        "an inherited entry does not probe at all"
    );
    pools.refresh_config(&parent, &workspace()).await;
    assert_eq!(source.resolve_count(), 1, "the parent reconciles its own");
    let parent_manager = pools.manager_of(&parent).expect("parent");
    parent_manager.wait_ready().await;
    let tools = tool_names(&pools.manager_of(&child).expect("child"));
    assert!(
        tools.iter().any(|name| name == "mcp__web__echo"),
        "the child sees the parent's reconciled connections: {tools:?}"
    );
    pools.stop(&parent);
    pools.stop(&child);
}

/// 创建时零服务器的会话（没有连接面条目）：配置面出现服务器时按当前配置补装（新增语义）。
#[tokio::test]
async fn a_session_without_servers_gets_its_config_face_when_it_appears() {
    let fake = Arc::new(FakeMcp::default().with("web", echo_server()));
    let scope = TaskScope::root("test", |_| {});
    let pools = pools(fake, &scope);
    let source = Arc::new(FakeConfigSource::new("v1", Vec::new()));
    pools.set_config_source(source.clone());
    let session = SessionId::new("sess_empty");
    // 配置面还是空：不建条目（回落到进程级配置，与今天一致）。
    pools.refresh_config(&session, &workspace()).await;
    assert!(pools.manager_of(&session).is_none());
    // 配置面出现 web：补装。
    source.set("v2", vec![stdio("web")]);
    pools.refresh_config(&session, &workspace()).await;
    let installed = pools.manager_of(&session).expect("installed");
    installed.wait_ready().await;
    let tools = tool_names(&installed);
    assert!(
        tools.iter().any(|name| name == "mcp__web__echo"),
        "{tools:?}"
    );
    pools.stop(&session);
}

/// 工作区共享（`isolation: "workspace"`）的服务器随配置面对账：同配置的键保持同一条共享连接
/// （不重复借），移除后归还引用、换成新键的连接。
#[tokio::test]
async fn workspace_shared_servers_follow_the_config_face() {
    let fake = Arc::new(
        FakeMcp::default()
            .with("cloud", echo_server())
            .with("web", echo_server()),
    );
    let scope = TaskScope::root("test", |_| {});
    let pools = pools(fake, &scope);
    let source = Arc::new(FakeConfigSource::new("v1", vec![workspace_stdio("cloud")]));
    pools.set_config_source(source.clone());
    let session = SessionId::new("sess_shared");
    let connections = pools.start(&session, &workspace(), vec![workspace_stdio("cloud")]);
    pools.note_config_servers(&session, vec![workspace_stdio("cloud")]);
    connections.wait_ready().await;
    pools.refresh_config(&session, &workspace()).await;
    let shared_before = connections.shared_identities();
    assert!(!shared_before.is_empty());
    // 同配置的键：对账后仍是同一条共享连接（引用数没有翻倍——否则关闭时要归还两次）。
    pools.refresh_config(&session, &workspace()).await;
    let kept = pools.manager_of(&session).expect("kept");
    assert_eq!(kept.shared_identities(), shared_before);
    // 配置面换成 web：cloud 的键归还（最后一个引用者，连接退役），web 借入。
    source.set("v2", vec![workspace_stdio("web")]);
    pools.refresh_config(&session, &workspace()).await;
    let after = pools.manager_of(&session).expect("kept");
    after.wait_ready().await;
    let tools = tool_names(&after);
    assert!(
        tools.iter().any(|name| name == "mcp__web__echo")
            && !tools.iter().any(|name| name == "mcp__cloud__echo"),
        "{tools:?}"
    );
    let shared_after = after.shared_identities();
    assert_eq!(shared_after.len(), 1);
    assert_ne!(shared_after, shared_before, "a new shared connection");
    pools.stop(&session);
}
