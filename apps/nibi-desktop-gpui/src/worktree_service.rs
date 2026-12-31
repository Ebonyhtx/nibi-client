//! 受管 worktree 编排服务（W1-08）。
//!
//! 对齐 `packages/services/src/managed-worktree-tasks/{service,removal,removal-gate}.ts`：
//! - 创建记录只存在于内存，是创建阶段的唯一数据源，经事件通道推送给窗口层；
//! - 新建任务：创建 worktree → 预留任务行（cwd/worktree_root/execution_directories）→
//!   发送带 Host 可信字段 `cwd` + `worktreeCreation` 的 `createSession`；
//! - fork：从父任务 cwd（tasks-index）检出并带入未提交改动 → 发送带 `targetCwd`
//!   的 `forkAssistant`；
//! - 失败后的重试 / 不使用 worktree / 放弃都会先向内核查询上一次命令裁决，
//!   无法确认时拒绝破坏性清理；
//! - 删除走删除租约 + 会话操作闸门 + 任务占用检查 + 内核 `session/releaseUnderDirectory`。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use smol::channel::Sender;

use crate::kernel::{CommandQueryResult, KernelClient, ReleaseUnderDirectoryResult};
use crate::project_storage::{ReleaseReservedTaskOutcome, ReserveCreatedTaskInput, TaskRef};
use crate::worktree::{
    CreateManagedWorktreeRequest, CreateManagedWorktreeResult, ManagedWorktreeEntry,
    ManagedWorktreeError, ManagedWorktreeGit, ManagedWorktreeGroup, ManagedWorktreeInfo,
    ManagedWorktreeStartRefs, RemoveManagedWorktreeRequest, RemoveManagedWorktreeResult,
    WorktreeStore, is_path_inside, is_path_inside_resolved, is_same_path,
    map_project_roots_into_worktree, realpath_or, same_path_resolved,
};

const COMMAND_QUERY_UNAVAILABLE_REASON: &str = "fault.command.queryUnavailable";
const COMMAND_UNCONFIRMED_ERROR: &str = "worktree.command-unconfirmed";
const WORKTREE_IN_USE_ERROR: &str = "worktree.worktree-in-use";
const SESSION_CLOSE_FAILED_ERROR: &str = "worktree.session-close-failed";
const SESSION_ID_PREFIX: &str = "sess_";
const OUTPUT_LIMIT_UNITS: usize = crate::worktree::MANAGED_WORKTREE_OUTPUT_LIMIT;

type TerminalChecker = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// 内核上 worktree 编排需要的四个调用面（便于测试注入替身）。
pub trait WorktreeKernel: Send + Sync {
    fn runtime_capabilities(&self) -> Result<Value, String>;
    fn send_v4_command_raw(
        &self,
        command_id: &str,
        session_id: Option<&str>,
        command_type: &str,
        payload: Value,
        base_revision: Option<u64>,
        base_log_epoch: Option<&str>,
    ) -> Result<Value, String>;
    fn query_command_result(
        &self,
        session_id: Option<&str>,
        command_id: &str,
    ) -> Result<CommandQueryResult, String>;
    fn release_sessions_under_directory(
        &self,
        directory: &str,
    ) -> Result<ReleaseUnderDirectoryResult, String>;
}

impl WorktreeKernel for KernelClient {
    fn runtime_capabilities(&self) -> Result<Value, String> {
        KernelClient::runtime_capabilities(self)
    }

    fn send_v4_command_raw(
        &self,
        command_id: &str,
        session_id: Option<&str>,
        command_type: &str,
        payload: Value,
        base_revision: Option<u64>,
        base_log_epoch: Option<&str>,
    ) -> Result<Value, String> {
        KernelClient::send_v4_command_raw(
            self,
            command_id,
            session_id,
            command_type,
            payload,
            base_revision,
            base_log_epoch,
        )
    }

    fn query_command_result(
        &self,
        session_id: Option<&str>,
        command_id: &str,
    ) -> Result<CommandQueryResult, String> {
        KernelClient::query_command_result(self, session_id, command_id)
    }

    fn release_sessions_under_directory(
        &self,
        directory: &str,
    ) -> Result<ReleaseUnderDirectoryResult, String> {
        KernelClient::release_sessions_under_directory(self, directory)
    }
}

/// 窗口层与 worktree 服务共享的内核槽：内核重启/工作区切换时由窗口层更新。
#[derive(Default)]
pub struct KernelSlot {
    inner: Mutex<Option<Arc<dyn WorktreeKernel>>>,
}

impl KernelSlot {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn set(&self, kernel: Option<Arc<dyn WorktreeKernel>>) {
        *self.inner.lock().unwrap_or_else(PoisonError::into_inner) = kernel;
    }

    pub fn get(&self) -> Option<Arc<dyn WorktreeKernel>> {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreationKind {
    NewTask,
    Fork,
}

impl CreationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NewTask => "new-task",
            Self::Fork => "fork",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreationPhase {
    Creating,
    StartingSession,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedWorktreeCreation {
    pub id: String,
    pub kind: CreationKind,
    pub project_id: String,
    pub workspace_path: String,
    pub phase: CreationPhase,
    pub ref_name: Option<String>,
    pub worktree_path: Option<String>,
    pub output: String,
    pub error: Option<ManagedWorktreeError>,
    pub prompt_text: Option<String>,
    pub parent_session_id: Option<String>,
    pub created_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagedWorktreeCreationSettlement {
    SessionStarted {
        creation_id: String,
        workspace_path: String,
        session_id: String,
    },
    Dismissed {
        creation_id: String,
        workspace_path: String,
        prompt_text: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeServiceEvent {
    Creations(Vec<ManagedWorktreeCreation>),
    Settled(ManagedWorktreeCreationSettlement),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartNewTaskRequest {
    pub project_id: String,
    pub workspace_path: String,
    pub workspace_identity: Option<String>,
    pub ref_name: Option<String>,
    pub payload: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkToWorktreeRequest {
    pub workspace_path: String,
    pub workspace_identity: Option<String>,
    pub parent_session_id: String,
    pub target_row_id: u64,
    pub target_entity_id: String,
    pub base_revision: u64,
    pub base_log_epoch: String,
}

/// 删除租约与会话操作闸门（对齐 Node `createWorktreeRemovalGate`）。
pub struct WorktreeRemovalGate {
    state: Mutex<GateState>,
    settled: Condvar,
}

#[derive(Default)]
struct GateState {
    leases: Vec<PathBuf>,
    inflight: usize,
}

impl GateState {
    fn is_removing(&self, path: &Path) -> bool {
        self.leases
            .iter()
            .any(|root| is_path_inside(root, path) || is_path_inside_resolved(root, path))
    }
}

impl Default for WorktreeRemovalGate {
    fn default() -> Self {
        Self {
            state: Mutex::new(GateState::default()),
            settled: Condvar::new(),
        }
    }
}

impl WorktreeRemovalGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn acquire(&self, worktree_root: &Path) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.is_removing(worktree_root) {
            return false;
        }
        state.leases.push(worktree_root.to_path_buf());
        true
    }

    pub fn release(&self, worktree_root: &Path) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = state
            .leases
            .iter()
            .position(|root| is_same_path(root, worktree_root))
        {
            state.leases.remove(index);
        }
        self.settled.notify_all();
    }

    pub fn is_removing(&self, path: &Path) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_removing(path)
    }

    /// 包裹一次会话操作：先登记进行中，再在存在删除租约时检查 cwd（未知 cwd 也拒绝）。
    pub fn run_session_operation<T>(
        &self,
        _session_id: &str,
        resolve_cwd: impl FnOnce() -> Option<String>,
        operation: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let has_leases = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.inflight += 1;
            !state.leases.is_empty()
        };
        let result = if has_leases {
            match resolve_cwd() {
                Some(cwd) if !self.is_removing(Path::new(&cwd)) => operation(),
                _ => Err("worktree.removing".to_owned()),
            }
        } else {
            operation()
        };
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.inflight = state.inflight.saturating_sub(1);
        if state.inflight == 0 {
            self.settled.notify_all();
        }
        result
    }

    pub fn settle(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        while state.inflight > 0 {
            state = self
                .settled
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

struct RemovalLease<'a> {
    gate: &'a WorktreeRemovalGate,
    worktree_root: PathBuf,
}

impl Drop for RemovalLease<'_> {
    fn drop(&mut self) {
        self.gate.release(&self.worktree_root);
    }
}

#[derive(Debug, Clone)]
struct CreatedWorktree {
    worktree: ManagedWorktreeInfo,
    cwd: String,
}

#[derive(Debug, Clone)]
struct SentCommand {
    key_session_id: Option<String>,
    command_id: String,
    expected_session_id: String,
}

#[derive(Debug, Clone)]
enum WorktreeCommandKind {
    NewTask {
        payload: Value,
    },
    Fork {
        parent_session_id: String,
        payload_base: Value,
        base_revision: u64,
        base_log_epoch: String,
    },
}

struct CreationState {
    record: ManagedWorktreeCreation,
    command: WorktreeCommandKind,
    source_path: PathBuf,
    workspace_identity: Option<String>,
    created: Option<CreatedWorktree>,
    session_id: String,
    sent_command: Option<SentCommand>,
    command_id: String,
    local_mode: bool,
    running: bool,
}

#[derive(Default)]
struct ServiceState {
    creations: Vec<Arc<Mutex<CreationState>>>,
}

pub struct WorktreeService {
    git: ManagedWorktreeGit,
    store: WorktreeStore,
    kernel_slot: Arc<KernelSlot>,
    events_tx: Sender<WorktreeServiceEvent>,
    state: Mutex<ServiceState>,
    removal_gate: WorktreeRemovalGate,
    local_host: bool,
    terminal_checker: Mutex<Option<TerminalChecker>>,
}

fn lock_state<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn new_uuid() -> String {
    crate::project_storage::new_uuid()
}

fn new_session_id() -> String {
    format!("{SESSION_ID_PREFIX}{}", new_uuid())
}

fn is_accepted(ack: &Value) -> bool {
    matches!(ack["status"].as_str(), Some("accepted" | "duplicate"))
}

fn started_session_id(ack: &Value, expected: &str) -> String {
    let result = &ack["result"];
    let result_type = result["type"].as_str();
    if matches!(result_type, Some("forkAssistant" | "createSession"))
        && let Some(session_id) = result["sessionId"].as_str().filter(|id| !id.is_empty())
    {
        return session_id.to_owned();
    }
    expected.to_owned()
}

fn failure_detail(ack: &Value) -> String {
    ack["reasonCode"]
        .as_str()
        .or_else(|| ack["status"].as_str())
        .unwrap_or("unknown")
        .to_owned()
}

fn trim_output_to_limit(output: &mut String) {
    let units: usize = output.encode_utf16().count();
    if units <= OUTPUT_LIMIT_UNITS {
        return;
    }
    let mut drop_units = units - OUTPUT_LIMIT_UNITS;
    let mut drop_bytes = 0usize;
    for (index, character) in output.char_indices() {
        if drop_units == 0 {
            break;
        }
        let char_units = character.len_utf16();
        drop_units = drop_units.saturating_sub(char_units);
        drop_bytes = index + character.len_utf8();
    }
    *output = output[drop_bytes..].to_owned();
}

fn is_rejected_action_error(error: &ManagedWorktreeError) -> bool {
    matches!(
        error.code.as_str(),
        COMMAND_UNCONFIRMED_ERROR | WORKTREE_IN_USE_ERROR | SESSION_CLOSE_FAILED_ERROR
    )
}

impl WorktreeService {
    pub fn new(
        data_base_dir: PathBuf,
        db_path: PathBuf,
        kernel_slot: Arc<KernelSlot>,
        events_tx: Sender<WorktreeServiceEvent>,
        local_host: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            git: ManagedWorktreeGit::new(data_base_dir),
            store: WorktreeStore::new(db_path),
            kernel_slot,
            events_tx,
            state: Mutex::new(ServiceState::default()),
            removal_gate: WorktreeRemovalGate::new(),
            local_host,
            terminal_checker: Mutex::new(None),
        })
    }

    pub fn kernel_slot(&self) -> &Arc<KernelSlot> {
        &self.kernel_slot
    }

    pub fn set_terminal_checker(&self, checker: TerminalChecker) {
        *self
            .terminal_checker
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(checker);
    }

    /// `path` 是否位于正在删除的 worktree 内（终端创建门禁）。
    pub fn is_removing_path(&self, path: &Path) -> bool {
        self.removal_gate.is_removing(&realpath_or(path)) || self.removal_gate.is_removing(path)
    }

    fn has_terminals_under(&self, path: &str) -> bool {
        self.terminal_checker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|checker| checker(path))
    }

    /// 若 `cwd` 位于受管目录布局内，返回对应的 worktree 根（词法判断，不要求目录仍存在）。
    pub fn worktree_root_for_cwd(&self, cwd: &str) -> Option<String> {
        let managed_root = realpath_or(&crate::worktree::resolve_managed_worktree_root(
            self.git.data_base_dir(),
        ));
        let parts = crate::worktree::parse_managed_worktree_path(
            &managed_root,
            &realpath_or(Path::new(cwd)),
        )?;
        Some(parts.worktree_root.to_string_lossy().into_owned())
    }

    /// 包裹一次会话命令：解析出的 cwd 位于删除中的 worktree 时拒绝（未知 cwd 也拒绝）。
    pub fn run_guarded_session_operation<T>(
        &self,
        session_id: &str,
        cwd: Option<String>,
        operation: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        self.removal_gate
            .run_session_operation(session_id, || cwd, operation)
    }

    fn snapshot(&self) -> Vec<ManagedWorktreeCreation> {
        let creations = lock_state(&self.state).creations.clone();
        creations
            .into_iter()
            .map(|state| lock_state(&state).record.clone())
            .collect()
    }

    fn publish(&self) {
        let snapshot = self.snapshot();
        let _ = self
            .events_tx
            .try_send(WorktreeServiceEvent::Creations(snapshot));
    }

    pub fn list_creations(&self) -> Vec<ManagedWorktreeCreation> {
        self.snapshot()
    }

    pub fn creating_count(&self) -> usize {
        self.snapshot()
            .into_iter()
            .filter(|record| record.phase != CreationPhase::Failed)
            .count()
    }

    fn is_creating_at(&self, path: &Path) -> bool {
        self.snapshot().iter().any(|record| {
            record
                .worktree_path
                .as_deref()
                .is_some_and(|worktree| same_path_resolved(Path::new(worktree), path))
        })
    }

    fn find_state(&self, creation_id: &str) -> Option<Arc<Mutex<CreationState>>> {
        lock_state(&self.state)
            .creations
            .iter()
            .find(|state| lock_state(state).record.id == creation_id)
            .cloned()
    }

    fn require_state(
        &self,
        creation_id: &str,
    ) -> Result<Arc<Mutex<CreationState>>, ManagedWorktreeError> {
        self.find_state(creation_id)
            .ok_or_else(|| ManagedWorktreeError::new("worktree.creation-not-found"))
    }

    fn assert_failed(state: &Arc<Mutex<CreationState>>) -> Result<(), ManagedWorktreeError> {
        let guard = lock_state(state);
        if guard.record.phase != CreationPhase::Failed || guard.running {
            return Err(ManagedWorktreeError::new("worktree.creation-not-failed"));
        }
        Ok(())
    }

    fn append_output(&self, state: &Arc<Mutex<CreationState>>, text: &str) {
        {
            let mut guard = lock_state(state);
            guard.record.output.push_str(text);
            trim_output_to_limit(&mut guard.record.output);
        }
        self.publish();
    }

    fn fail(&self, state: &Arc<Mutex<CreationState>>, error: ManagedWorktreeError) {
        {
            let mut guard = lock_state(state);
            guard.record.phase = CreationPhase::Failed;
            guard.record.error = Some(error.clone());
            crate::logging::warn(
                "worktree",
                &format!(
                    "worktree 创建失败 creation={} kind={} code={} detail={}",
                    guard.record.id,
                    guard.record.kind.as_str(),
                    error.code,
                    error.detail.as_deref().unwrap_or("")
                ),
            );
        }
        self.publish();
    }

    fn settle(
        &self,
        state: &Arc<Mutex<CreationState>>,
        settlement: ManagedWorktreeCreationSettlement,
    ) {
        let creation_id = lock_state(state).record.id.clone();
        {
            let mut service_state = lock_state(&self.state);
            service_state
                .creations
                .retain(|entry| lock_state(entry).record.id != creation_id);
        }
        let _ = self
            .events_tx
            .try_send(WorktreeServiceEvent::Settled(settlement));
        self.publish();
    }

    fn settle_started(&self, state: &Arc<Mutex<CreationState>>, session_id: String) {
        let (creation_id, kind) = {
            let guard = lock_state(state);
            (guard.record.id.clone(), guard.record.kind)
        };
        let workspace_path = lock_state(state).record.workspace_path.clone();
        crate::logging::info(
            "worktree",
            &format!(
                "worktree 任务已启动 creation={creation_id} kind={} session={session_id}",
                kind.as_str()
            ),
        );
        let state_for_retain = state.clone();
        self.settle(
            &state_for_retain,
            ManagedWorktreeCreationSettlement::SessionStarted {
                creation_id,
                workspace_path,
                session_id,
            },
        );
    }

    fn kernel(&self) -> Option<Arc<dyn WorktreeKernel>> {
        self.kernel_slot.get()
    }

    fn kernel_worktree_cwd(&self) -> Result<bool, String> {
        let kernel = self.kernel().ok_or_else(|| "Agent 不可用".to_owned())?;
        let capabilities = kernel.runtime_capabilities()?;
        Ok(capabilities["worktreeCwd"].as_bool() == Some(true))
    }

    pub fn supports_worktree_cwd(&self, workspace_identity: Option<&str>) -> bool {
        if !self.local_host
            || workspace_identity
                .map(str::trim)
                .is_some_and(|identity| !identity.is_empty())
        {
            return false;
        }
        self.kernel_worktree_cwd().unwrap_or(false)
    }

    fn require_project(
        &self,
        project_id: &str,
    ) -> Result<crate::project_storage::VirtualProject, String> {
        self.store
            .projects()?
            .into_iter()
            .find(|project| project.project_id == project_id && !project.deleted)
            .ok_or_else(|| "project.not-found".to_owned())
    }

    fn begin_creation(
        self: &Arc<Self>,
        state: CreationState,
    ) -> Result<String, ManagedWorktreeError> {
        let creation_id = state.record.id.clone();
        let state = Arc::new(Mutex::new(state));
        lock_state(&self.state).creations.push(state.clone());
        self.publish();
        let service = Arc::clone(self);
        let thread_state = state.clone();
        if let Err(error) = thread::Builder::new()
            .name("nibi-worktree-create".to_owned())
            .spawn(move || {
                run_creation_inner(&service, &thread_state);
            })
        {
            lock_state(&self.state)
                .creations
                .retain(|entry| lock_state(entry).record.id != creation_id);
            self.publish();
            return Err(ManagedWorktreeError::with_detail(
                "session-failed",
                format!("无法启动 worktree 创建线程：{error}"),
            ));
        }
        Ok(creation_id)
    }

    pub fn start_new_task(
        self: &Arc<Self>,
        request: StartNewTaskRequest,
    ) -> Result<String, ManagedWorktreeError> {
        if !self.local_host
            || request
                .workspace_identity
                .as_deref()
                .map(str::trim)
                .is_some_and(|identity| !identity.is_empty())
        {
            return Err(ManagedWorktreeError::new("local-only"));
        }
        let first_input = request.payload.get("firstInput");
        if !first_input.is_some_and(Value::is_object) {
            return Err(ManagedWorktreeError::new("worktree.invalid-command"));
        }
        let project = self
            .require_project(&request.project_id)
            .map_err(ManagedWorktreeError::new)?;
        let primary = project
            .roots
            .iter()
            .find(|root| root.is_primary)
            .map(|root| root.root_path.as_str());
        if !primary.is_some_and(|primary| {
            same_path_resolved(Path::new(primary), Path::new(&request.workspace_path))
        }) {
            return Err(ManagedWorktreeError::new("worktree.not-primary-root"));
        }
        if !self.supports_worktree_cwd(request.workspace_identity.as_deref()) {
            return Err(ManagedWorktreeError::new("unsupported-agent"));
        }
        let prompt_text = first_input
            .and_then(|input| input.get("text"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let session_id = request.payload["sessionId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(new_session_id);
        let command_id = new_uuid();
        let source_path = PathBuf::from(&request.workspace_path);
        let state = CreationState {
            record: ManagedWorktreeCreation {
                id: new_uuid(),
                kind: CreationKind::NewTask,
                project_id: request.project_id,
                workspace_path: request.workspace_path,
                phase: CreationPhase::Creating,
                ref_name: request.ref_name,
                worktree_path: None,
                output: String::new(),
                error: None,
                prompt_text: Some(prompt_text),
                parent_session_id: None,
                created_at: now_millis(),
            },
            command: WorktreeCommandKind::NewTask {
                payload: request.payload,
            },
            source_path,
            workspace_identity: request.workspace_identity,
            created: None,
            session_id,
            sent_command: None,
            command_id,
            local_mode: false,
            running: false,
        };
        self.begin_creation(state)
    }

    pub fn fork_to_worktree(
        self: &Arc<Self>,
        request: ForkToWorktreeRequest,
    ) -> Result<String, ManagedWorktreeError> {
        if !self.local_host
            || request
                .workspace_identity
                .as_deref()
                .map(str::trim)
                .is_some_and(|identity| !identity.is_empty())
        {
            return Err(ManagedWorktreeError::new("local-only"));
        }
        if !self.supports_worktree_cwd(request.workspace_identity.as_deref()) {
            return Err(ManagedWorktreeError::new("unsupported-agent"));
        }
        let parent_task = TaskRef {
            workspace_path: request.workspace_path.clone(),
            workspace_identity: request.workspace_identity.clone(),
            task_id: request.parent_session_id.clone(),
        };
        let parent = self
            .store
            .resolve_session_directories(&parent_task)
            .map_err(ManagedWorktreeError::new)?;
        let Some(project_id) = parent.project_id.clone() else {
            return Err(ManagedWorktreeError::new("worktree.requires-project"));
        };
        let source_path = PathBuf::from(parent.workspace_path);
        let command_id = new_uuid();
        let payload_base = json!({
            "target": {
                "rowId": request.target_row_id,
                "entityId": request.target_entity_id,
            }
        });
        let state = CreationState {
            record: ManagedWorktreeCreation {
                id: new_uuid(),
                kind: CreationKind::Fork,
                project_id,
                workspace_path: request.workspace_path,
                phase: CreationPhase::Creating,
                ref_name: None,
                worktree_path: None,
                output: String::new(),
                error: None,
                prompt_text: None,
                parent_session_id: Some(request.parent_session_id.clone()),
                created_at: now_millis(),
            },
            command: WorktreeCommandKind::Fork {
                parent_session_id: request.parent_session_id,
                payload_base,
                base_revision: request.base_revision,
                base_log_epoch: request.base_log_epoch,
            },
            source_path,
            workspace_identity: request.workspace_identity,
            created: None,
            session_id: new_session_id(),
            sent_command: None,
            command_id,
            local_mode: false,
            running: false,
        };
        self.begin_creation(state)
    }

    fn query_previous_command(
        kernel: Option<Arc<dyn WorktreeKernel>>,
        sent: &SentCommand,
    ) -> Result<CommandQueryResult, ManagedWorktreeError> {
        let Some(kernel) = kernel else {
            return Err(ManagedWorktreeError::new(COMMAND_UNCONFIRMED_ERROR));
        };
        kernel
            .query_command_result(sent.key_session_id.as_deref(), &sent.command_id)
            .map_err(|error| {
                crate::logging::warn("worktree", &format!("查询会话命令结果失败：{error}"));
                ManagedWorktreeError::new(COMMAND_UNCONFIRMED_ERROR)
            })
    }

    fn release_cli_sessions_under(
        &self,
        project_id: &str,
        workspaces_in_use: &[String],
        directory: &str,
    ) -> Result<ReleaseUnderDirectoryResult, String> {
        let project = self.require_project(project_id)?;
        let mut workspaces: Vec<String> = Vec::new();
        for workspace in workspaces_in_use {
            if !workspaces.iter().any(|existing| existing == workspace) {
                workspaces.push(workspace.clone());
            }
        }
        for root in &project.roots {
            if !workspaces
                .iter()
                .any(|existing| existing == &root.root_path)
            {
                workspaces.push(root.root_path.clone());
            }
        }
        let mut released: Vec<String> = Vec::new();
        let mut busy: Vec<String> = Vec::new();
        if workspaces.is_empty() {
            return Ok(ReleaseUnderDirectoryResult { released, busy });
        }
        let kernel = self.kernel().ok_or_else(|| "Agent 不可用".to_owned())?;
        // Rust 内核是单进程、按会话 cwd 扫描驻留会话；调用一次即可覆盖全部 workspace。
        let result = kernel.release_sessions_under_directory(directory)?;
        released.extend(result.released);
        busy.extend(result.busy);
        Ok(ReleaseUnderDirectoryResult { released, busy })
    }

    fn unload_failed_sessions_in(
        &self,
        state: &Arc<Mutex<CreationState>>,
        worktree_path: &str,
    ) -> Result<(), ManagedWorktreeError> {
        let (creation_id, project_id, workspace_path) = {
            let guard = lock_state(state);
            (
                guard.record.id.clone(),
                guard.record.project_id.clone(),
                guard.record.workspace_path.clone(),
            )
        };
        let result = self.release_cli_sessions_under(
            &project_id,
            std::slice::from_ref(&workspace_path),
            worktree_path,
        );
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                crate::logging::warn(
                    "worktree",
                    &format!("卸载残留 worktree 中的会话失败 creation={creation_id}：{error}"),
                );
                return Err(ManagedWorktreeError::new(SESSION_CLOSE_FAILED_ERROR));
            }
        };
        if !result.busy.is_empty() {
            return Err(ManagedWorktreeError::new(WORKTREE_IN_USE_ERROR));
        }
        Ok(())
    }

    fn discard_worktree(
        &self,
        state: &Arc<Mutex<CreationState>>,
    ) -> Result<bool, ManagedWorktreeError> {
        let (workspace_path, workspace_identity, session_id) = {
            let guard = lock_state(state);
            (
                guard.record.workspace_path.clone(),
                guard.workspace_identity.clone(),
                guard.session_id.clone(),
            )
        };
        let task = TaskRef {
            workspace_path,
            workspace_identity,
            task_id: session_id,
        };
        let release = self
            .store
            .release_reserved_task(&task)
            .map_err(|error| ManagedWorktreeError::with_detail("session-failed", error))?;
        if release == ReleaseReservedTaskOutcome::Kept {
            return Ok(false);
        }
        let (path, creation_id) = {
            let guard = lock_state(state);
            (
                guard
                    .created
                    .as_ref()
                    .map(|created| created.worktree.path.clone())
                    .or_else(|| guard.record.worktree_path.clone()),
                guard.record.id.clone(),
            )
        };
        let Some(path) = path else {
            return Ok(true);
        };
        self.unload_failed_sessions_in(state, &path)?;
        let result = self.git.remove(&RemoveManagedWorktreeRequest {
            path: PathBuf::from(&path),
            force: true,
        });
        if let RemoveManagedWorktreeResult::Err(error) = &result
            && error.code != "not-managed"
        {
            crate::logging::warn(
                "worktree",
                &format!(
                    "清理残留 worktree 失败 creation={creation_id} code={} detail={}",
                    error.code,
                    error.detail.as_deref().unwrap_or("")
                ),
            );
        }
        {
            let mut guard = lock_state(state);
            guard.created = None;
            guard.record.worktree_path = None;
        }
        Ok(true)
    }

    fn resolve_previous_attempt(
        &self,
        state: &Arc<Mutex<CreationState>>,
    ) -> Result<bool, ManagedWorktreeError> {
        let sent = lock_state(state).sent_command.clone();
        let Some(sent) = sent else {
            return Ok(false);
        };
        let kernel = self.kernel();
        let result = Self::query_previous_command(kernel, &sent)?;
        match result {
            CommandQueryResult::Unknown => {}
            CommandQueryResult::Ack(ack) => {
                if is_accepted(&ack) {
                    let session_id = started_session_id(&ack, &sent.expected_session_id);
                    self.settle_started(state, session_id);
                    return Ok(true);
                }
                if ack["reasonCode"].as_str() == Some(COMMAND_QUERY_UNAVAILABLE_REASON) {
                    return Err(ManagedWorktreeError::new(COMMAND_UNCONFIRMED_ERROR));
                }
            }
        }
        let (workspace_path, workspace_identity, session_id, local_mode, created_path) = {
            let guard = lock_state(state);
            (
                guard.record.workspace_path.clone(),
                guard.workspace_identity.clone(),
                guard.session_id.clone(),
                guard.local_mode,
                guard
                    .created
                    .as_ref()
                    .map(|created| created.worktree.path.clone()),
            )
        };
        let task = TaskRef {
            workspace_path,
            workspace_identity,
            task_id: session_id.clone(),
        };
        let release = self
            .store
            .release_reserved_task(&task)
            .map_err(|error| ManagedWorktreeError::with_detail("session-failed", error))?;
        if release == ReleaseReservedTaskOutcome::Kept {
            self.settle_started(state, session_id);
            return Ok(true);
        }
        if !local_mode && let Some(path) = created_path {
            self.unload_failed_sessions_in(state, &path)?;
        }
        {
            let mut guard = lock_state(state);
            guard.session_id = new_session_id();
            guard.command_id = new_uuid();
            guard.sent_command = None;
        }
        Ok(false)
    }

    fn send_local(&self, state: &Arc<Mutex<CreationState>>) -> Result<(), String> {
        let (command_id, session_id, payload) = {
            let mut guard = lock_state(state);
            guard.record.phase = CreationPhase::StartingSession;
            guard.record.error = None;
            let WorktreeCommandKind::NewTask { payload } = &guard.command else {
                return Err("worktree.invalid-command".to_owned());
            };
            let mut payload = payload.clone();
            payload["sessionId"] = json!(guard.session_id);
            let command_id = guard.command_id.clone();
            let session_id = guard.session_id.clone();
            guard.sent_command = Some(SentCommand {
                key_session_id: None,
                command_id: command_id.clone(),
                expected_session_id: session_id.clone(),
            });
            (command_id, session_id, payload)
        };
        self.publish();
        let Some(kernel) = self.kernel() else {
            return Err("Agent 不可用".to_owned());
        };
        let ack =
            kernel.send_v4_command_raw(&command_id, None, "createSession", payload, None, None)?;
        if !is_accepted(&ack) {
            self.fail(
                state,
                ManagedWorktreeError::with_detail("session-failed", failure_detail(&ack)),
            );
            return Ok(());
        }
        let started = started_session_id(&ack, &session_id);
        self.settle_started(state, started);
        Ok(())
    }

    fn run_creation_sync(self: &Arc<Self>, state: &Arc<Mutex<CreationState>>) {
        run_creation_inner(self, state);
    }

    pub fn retry_creation(self: &Arc<Self>, creation_id: &str) -> Result<(), ManagedWorktreeError> {
        let state = self.require_state(creation_id)?;
        Self::assert_failed(&state)?;
        {
            lock_state(&state).running = true;
        }
        let resolved = self.resolve_previous_attempt(&state);
        {
            lock_state(&state).running = false;
        }
        if resolved? {
            return Ok(());
        }
        let local_mode = lock_state(&state).local_mode;
        if !local_mode {
            self.run_creation_sync(&state);
            return Ok(());
        }
        {
            lock_state(&state).running = true;
        }
        let result = self.send_local(&state);
        {
            lock_state(&state).running = false;
        }
        if let Err(error) = result {
            self.fail(
                &state,
                ManagedWorktreeError::with_detail("session-failed", error),
            );
        }
        Ok(())
    }

    pub fn continue_without_worktree(
        self: &Arc<Self>,
        creation_id: &str,
    ) -> Result<(), ManagedWorktreeError> {
        let state = self.require_state(creation_id)?;
        Self::assert_failed(&state)?;
        {
            let guard = lock_state(&state);
            if guard.record.kind != CreationKind::NewTask {
                return Err(ManagedWorktreeError::new("worktree.invalid-command"));
            }
        }
        {
            lock_state(&state).running = true;
        }
        let mut failure: Option<ManagedWorktreeError> = None;
        let mut failed_state: Option<ManagedWorktreeError> = None;
        let mut settled_started = false;
        let mut send_error: Option<String> = None;
        let result = (|| -> Result<(), ManagedWorktreeError> {
            if self.resolve_previous_attempt(&state)? {
                settled_started = true;
                return Ok(());
            }
            if !self.discard_worktree(&state)? {
                let session_id = lock_state(&state).session_id.clone();
                self.settle_started(&state, session_id);
                settled_started = true;
                return Ok(());
            }
            let local_mode = lock_state(&state).local_mode;
            if !local_mode {
                let mut guard = lock_state(&state);
                guard.local_mode = true;
                guard.session_id = new_session_id();
                guard.command_id = new_uuid();
            }
            if let Err(error) = self.send_local(&state) {
                send_error = Some(error);
            }
            Ok(())
        })();
        match result {
            Ok(()) => {}
            Err(error) => {
                if is_rejected_action_error(&error) {
                    failure = Some(error);
                } else {
                    failed_state = Some(ManagedWorktreeError::with_detail(
                        "session-failed",
                        error.detail.clone().unwrap_or_else(|| error.code.clone()),
                    ));
                }
            }
        }
        {
            lock_state(&state).running = false;
        }
        let _ = (settled_started, &mut failed_state);
        if let Some(error) = send_error {
            self.fail(
                &state,
                ManagedWorktreeError::with_detail("session-failed", error),
            );
        }
        if let Some(error) = failed_state {
            self.fail(&state, error);
        }
        if let Some(error) = failure {
            return Err(error);
        }
        Ok(())
    }

    pub fn dismiss_creation(
        self: &Arc<Self>,
        creation_id: &str,
    ) -> Result<(), ManagedWorktreeError> {
        let state = self.require_state(creation_id)?;
        Self::assert_failed(&state)?;
        {
            lock_state(&state).running = true;
        }
        let result = (|| -> Result<bool, ManagedWorktreeError> {
            if self.resolve_previous_attempt(&state)? {
                return Ok(false);
            }
            if !self.discard_worktree(&state)? {
                let session_id = lock_state(&state).session_id.clone();
                self.settle_started(&state, session_id);
                return Ok(false);
            }
            Ok(true)
        })();
        {
            lock_state(&state).running = false;
        }
        let should_dismiss = result?;
        if should_dismiss {
            let (workspace_path, prompt_text) = {
                let guard = lock_state(&state);
                (
                    guard.record.workspace_path.clone(),
                    guard.record.prompt_text.clone(),
                )
            };
            self.settle(
                &state,
                ManagedWorktreeCreationSettlement::Dismissed {
                    creation_id: creation_id.to_owned(),
                    workspace_path,
                    prompt_text,
                },
            );
        }
        Ok(())
    }

    pub fn list_worktrees(&self, project_id: &str) -> Result<Vec<ManagedWorktreeGroup>, String> {
        let project = self.require_project(project_id)?;
        let owned: Vec<String> = self
            .snapshot()
            .into_iter()
            .filter_map(|record| record.worktree_path)
            .collect();
        let mut groups: Vec<ManagedWorktreeGroup> = Vec::new();
        for root in &project.roots {
            let listed = match self.git.list(Path::new(&root.root_path)) {
                Ok(listed) => listed,
                Err(_) => continue,
            };
            let Some(source_root) = listed.source_root else {
                continue;
            };
            if groups.iter().any(|group| group.source_root == source_root) {
                continue;
            }
            let mut worktrees = Vec::new();
            for worktree in listed.worktrees {
                let creating = owned
                    .iter()
                    .any(|path| same_path_resolved(Path::new(path), Path::new(&worktree.path)));
                let tasks = self.store.list_tasks_by_worktree(&worktree.path)?;
                worktrees.push(ManagedWorktreeEntry {
                    info: worktree,
                    creating,
                    tasks,
                });
            }
            groups.push(ManagedWorktreeGroup {
                source_root,
                worktrees,
            });
        }
        Ok(groups)
    }

    pub fn remove_worktree(
        &self,
        project_id: &str,
        path: &str,
        force: bool,
    ) -> Result<RemoveManagedWorktreeResult, String> {
        let project = self.require_project(project_id)?;
        let managed = self.git.resolve_managed_worktree(Path::new(path));
        let Some(managed) = managed else {
            return Ok(RemoveManagedWorktreeResult::Err(ManagedWorktreeError::new(
                "not-managed",
            )));
        };
        if !project.roots.iter().any(|root| {
            is_path_inside_resolved(Path::new(&managed.source_root), Path::new(&root.root_path))
        }) {
            return Ok(RemoveManagedWorktreeResult::Err(ManagedWorktreeError::new(
                "not-managed",
            )));
        }
        if self.is_creating_at(&managed.worktree_root) {
            return Ok(RemoveManagedWorktreeResult::Err(
                ManagedWorktreeError::with_detail("worktree-in-use", "creating"),
            ));
        }
        if !self.removal_gate.acquire(&managed.worktree_root) {
            return Ok(RemoveManagedWorktreeResult::Err(
                ManagedWorktreeError::with_detail("worktree-in-use", "removing"),
            ));
        }
        let _lease = RemovalLease {
            gate: &self.removal_gate,
            worktree_root: managed.worktree_root.clone(),
        };
        self.removal_gate.settle();
        let worktree_root_text = managed.worktree_root.to_string_lossy().into_owned();
        let tasks = self.store.list_tasks_by_worktree(&worktree_root_text)?;
        if force && !tasks.is_empty() {
            return Ok(RemoveManagedWorktreeResult::Err(
                ManagedWorktreeError::with_detail("worktree-in-use", "tasks"),
            ));
        }
        if self.has_terminals_under(&worktree_root_text) {
            return Ok(RemoveManagedWorktreeResult::Err(
                ManagedWorktreeError::with_detail("worktree-in-use", "terminal"),
            ));
        }
        if !force {
            match self.git.is_dirty(&managed.worktree_root) {
                None => {
                    return Ok(RemoveManagedWorktreeResult::Err(ManagedWorktreeError::new(
                        "git-failed",
                    )));
                }
                Some(true) => {
                    return Ok(RemoveManagedWorktreeResult::Err(ManagedWorktreeError::new(
                        "worktree-dirty",
                    )));
                }
                Some(false) => {}
            }
        }
        let workspaces: Vec<String> = tasks
            .iter()
            .map(|task| task.workspace_path.clone())
            .collect();
        let released = match self.release_cli_sessions_under(
            &project.project_id,
            &workspaces,
            &worktree_root_text,
        ) {
            Ok(result) => result,
            Err(error) => {
                crate::logging::warn(
                    "worktree",
                    &format!("删除 worktree 前卸载会话失败，保留 worktree：{error}"),
                );
                return Ok(RemoveManagedWorktreeResult::Err(
                    ManagedWorktreeError::with_detail("session-close-failed", error),
                ));
            }
        };
        if !released.busy.is_empty() {
            return Ok(RemoveManagedWorktreeResult::Err(
                ManagedWorktreeError::with_detail("worktree-in-use", "running"),
            ));
        }
        if force && !released.released.is_empty() {
            return Ok(RemoveManagedWorktreeResult::Err(
                ManagedWorktreeError::with_detail("worktree-in-use", "tasks"),
            ));
        }
        let result = self.git.remove(&RemoveManagedWorktreeRequest {
            path: managed.worktree_root,
            force,
        });
        Ok(result)
    }

    pub fn prune_worktrees(&self, project_id: &str, source_root: &str) -> Result<(), String> {
        let project = self.require_project(project_id)?;
        if !project
            .roots
            .iter()
            .any(|root| is_path_inside_resolved(Path::new(source_root), Path::new(&root.root_path)))
        {
            return Err("worktree.not-managed".to_owned());
        }
        self.git.prune(Path::new(source_root))
    }

    pub fn list_start_refs(
        &self,
        project_id: &str,
    ) -> Result<Option<ManagedWorktreeStartRefs>, String> {
        let project = self.require_project(project_id)?;
        let Some(primary) = project.roots.iter().find(|root| root.is_primary) else {
            return Ok(None);
        };
        Ok(self.git.list_start_refs(Path::new(&primary.root_path)))
    }

    pub fn is_worktree_available(&self, worktree_root: &Path) -> bool {
        self.git.resolve_managed_worktree(worktree_root).is_some()
    }

    pub fn reap_orphaned_worktrees(&self) -> crate::worktree::OrphanWorktreeReaperResult {
        let projects = self.store.projects().unwrap_or_default();
        let result = self.git.reap_orphaned_worktrees(
            &projects,
            |path| self.is_creating_at(Path::new(path)),
            |worktree_root| {
                self.store
                    .list_tasks_by_worktree(worktree_root)
                    .unwrap_or_default()
            },
        );
        if !result.removed.is_empty() || !result.pruned.is_empty() || !result.skipped.is_empty() {
            crate::logging::info(
                "worktree",
                &format!(
                    "worktree 孤儿回收完成 removed={} pruned={} skipped={}",
                    result.removed.len(),
                    result.pruned.len(),
                    result.skipped.len()
                ),
            );
        }
        result
    }
}

fn run_creation_inner(service: &Arc<WorktreeService>, state: &Arc<Mutex<CreationState>>) {
    let has_created = {
        let mut guard = lock_state(state);
        if guard.running {
            return;
        }
        guard.running = true;
        if guard.created.is_none() {
            guard.record.phase = CreationPhase::Creating;
            guard.record.error = None;
            false
        } else {
            true
        }
    };
    if !has_created {
        service.publish();
        match create_worktree(service, state) {
            Ok(true) => {}
            Ok(false) => {
                lock_state(state).running = false;
                return;
            }
            Err(error) => {
                service.fail(
                    state,
                    ManagedWorktreeError::with_detail("session-failed", error),
                );
                lock_state(state).running = false;
                return;
            }
        }
    }
    if let Err(error) = start_session(service, state) {
        service.fail(
            state,
            ManagedWorktreeError::with_detail("session-failed", error),
        );
    }
    lock_state(state).running = false;
}

fn create_worktree(
    service: &Arc<WorktreeService>,
    state: &Arc<Mutex<CreationState>>,
) -> Result<bool, String> {
    let (source_path, start_ref, carry_changes) = {
        let guard = lock_state(state);
        (
            guard.source_path.clone(),
            guard.record.ref_name.clone(),
            guard.record.kind == CreationKind::Fork,
        )
    };
    let request = CreateManagedWorktreeRequest {
        source_path,
        start_ref,
        carry_changes,
    };
    let output_service = Arc::clone(service);
    let output_state = Arc::clone(state);
    let path_service = Arc::clone(service);
    let path_state = Arc::clone(state);
    let result = service.git.create(
        &request,
        |text| {
            output_service.append_output(&output_state, text);
        },
        |path| {
            {
                let mut guard = lock_state(&path_state);
                guard.record.worktree_path = Some(path.to_string_lossy().into_owned());
            }
            path_service.publish();
        },
    )?;
    match result {
        CreateManagedWorktreeResult::Err(error) => {
            {
                let mut guard = lock_state(state);
                guard.record.worktree_path = None;
            }
            service.fail(state, error);
            Ok(false)
        }
        CreateManagedWorktreeResult::Ok { worktree, cwd } => {
            {
                let mut guard = lock_state(state);
                guard.created = Some(CreatedWorktree {
                    worktree: worktree.clone(),
                    cwd,
                });
                guard.record.worktree_path = Some(worktree.path);
            }
            Ok(true)
        }
    }
}

fn start_session(
    service: &Arc<WorktreeService>,
    state: &Arc<Mutex<CreationState>>,
) -> Result<(), String> {
    let (
        created,
        command_id,
        session_id,
        ref_name,
        output,
        workspace_path,
        project_id,
        kind,
        workspace_identity,
    ) = {
        let mut guard = lock_state(state);
        guard.record.phase = CreationPhase::StartingSession;
        guard.record.error = None;
        let created = guard
            .created
            .clone()
            .ok_or_else(|| "worktree 创建结果缺失".to_owned())?;
        (
            created,
            guard.command_id.clone(),
            guard.session_id.clone(),
            guard.record.ref_name.clone(),
            guard.record.output.clone(),
            guard.record.workspace_path.clone(),
            guard.record.project_id.clone(),
            guard.record.kind,
            guard.workspace_identity.clone(),
        )
    };
    service.publish();
    let project = service.require_project(&project_id)?;
    let roots: Vec<String> = project
        .roots
        .iter()
        .map(|root| root.root_path.clone())
        .collect();
    let candidates = map_project_roots_into_worktree(
        &roots,
        Path::new(&created.worktree.source_root),
        Path::new(&created.worktree.path),
        Path::new(&created.cwd),
    );
    let additional_directories: Vec<String> = candidates
        .into_iter()
        .filter(|path| std::fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()))
        .collect();
    let task = TaskRef {
        workspace_path: workspace_path.clone(),
        workspace_identity: workspace_identity.clone(),
        task_id: session_id.clone(),
    };
    service
        .store
        .reserve_created_task(&ReserveCreatedTaskInput {
            task: &task,
            project_id: Some(&project_id),
            additional_directories: Some(&additional_directories),
            managed_worktree: None,
            cwd: Some(&created.cwd),
            worktree_root: Some(&created.worktree.path),
            forked_from_task_id: None,
        })?;
    let ref_value = match ref_name.as_deref() {
        Some(reference) => json!(reference),
        None => Value::Null,
    };
    let worktree_creation = json!({
        "path": created.worktree.path,
        "sha": created.worktree.head.clone().unwrap_or_default(),
        "ref": ref_value,
        "output": output,
    });
    let (command_type, envelope_session_id, payload, base_revision, base_log_epoch) =
        match lock_state(state).command.clone() {
            WorktreeCommandKind::NewTask { payload } => {
                let mut payload = payload;
                payload["sessionId"] = json!(session_id);
                payload["cwd"] = json!(created.cwd);
                payload["worktreeCreation"] = worktree_creation;
                ("createSession", None, payload, None, None)
            }
            WorktreeCommandKind::Fork {
                parent_session_id,
                payload_base,
                base_revision,
                base_log_epoch,
            } => {
                let mut payload = payload_base;
                payload["targetCwd"] = json!({
                    "cwd": created.cwd,
                    "childSessionId": session_id,
                    "worktreeCreation": worktree_creation,
                });
                (
                    "forkAssistant",
                    Some(parent_session_id),
                    payload,
                    Some(base_revision),
                    Some(base_log_epoch),
                )
            }
        };
    {
        let mut guard = lock_state(state);
        guard.sent_command = Some(SentCommand {
            key_session_id: envelope_session_id.clone(),
            command_id: command_id.clone(),
            expected_session_id: session_id.clone(),
        });
    }
    let _ = kind;
    let Some(kernel) = service.kernel() else {
        return Err("Agent 不可用".to_owned());
    };
    let gate_cwd = if kind == CreationKind::Fork {
        lock_state(state).source_path.to_string_lossy().into_owned()
    } else {
        lock_state(state)
            .created
            .as_ref()
            .map(|created| created.cwd.clone())
            .unwrap_or_default()
    };
    let ack = service.removal_gate.run_session_operation(
        &session_id,
        || Some(gate_cwd.clone()),
        || {
            kernel.send_v4_command_raw(
                &command_id,
                envelope_session_id.as_deref(),
                command_type,
                payload,
                base_revision,
                base_log_epoch.as_deref(),
            )
        },
    )?;
    if !is_accepted(&ack) {
        service.fail(
            state,
            ManagedWorktreeError::with_detail("session-failed", failure_detail(&ack)),
        );
        return Ok(());
    }
    let started = started_session_id(&ack, &session_id);
    service.settle_started(state, started);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_storage::SaveProjectInput;
    use crate::task_index::load_task_index_at;
    use std::collections::HashMap;
    use std::fs;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    struct MockKernel {
        supports_worktree: AtomicBool,
        commands: Mutex<Vec<Value>>,
        queries: Mutex<HashMap<String, Value>>,
        query_error: AtomicBool,
        query_unavailable: AtomicBool,
        reject_status: Mutex<Option<String>>,
        release_result: Mutex<Result<ReleaseUnderDirectoryResult, String>>,
        next_session_id: Mutex<Option<String>>,
        release_calls: AtomicUsize,
    }

    impl MockKernel {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                supports_worktree: AtomicBool::new(true),
                commands: Mutex::new(Vec::new()),
                queries: Mutex::new(HashMap::new()),
                query_error: AtomicBool::new(false),
                query_unavailable: AtomicBool::new(false),
                reject_status: Mutex::new(None),
                release_result: Mutex::new(Ok(ReleaseUnderDirectoryResult {
                    released: Vec::new(),
                    busy: Vec::new(),
                })),
                next_session_id: Mutex::new(None),
                release_calls: AtomicUsize::new(0),
            })
        }

        fn last_command(&self) -> Option<Value> {
            lock_state(&self.commands).last().cloned()
        }
    }

    impl WorktreeKernel for MockKernel {
        fn runtime_capabilities(&self) -> Result<Value, String> {
            Ok(json!({"worktreeCwd": self.supports_worktree.load(Ordering::SeqCst)}))
        }

        fn send_v4_command_raw(
            &self,
            command_id: &str,
            session_id: Option<&str>,
            command_type: &str,
            payload: Value,
            base_revision: Option<u64>,
            base_log_epoch: Option<&str>,
        ) -> Result<Value, String> {
            let command = json!({
                "commandId": command_id,
                "sessionId": session_id,
                "type": command_type,
                "payload": payload,
                "baseRevision": base_revision,
                "baseLogEpoch": base_log_epoch,
            });
            lock_state(&self.commands).push(command);
            if let Some(status) = lock_state(&self.reject_status).clone() {
                return Ok(json!({"status": status, "reasonCode": "rejected.test"}));
            }
            let expected = payload["sessionId"]
                .as_str()
                .or_else(|| payload["targetCwd"]["childSessionId"].as_str());
            let result_session = lock_state(&self.next_session_id)
                .clone()
                .or_else(|| expected.map(str::to_owned));
            match command_type {
                "createSession" => Ok(json!({
                    "status": "accepted",
                    "result": {"type": "createSession", "sessionId": result_session},
                })),
                "forkAssistant" => Ok(json!({
                    "status": "accepted",
                    "result": {"type": "forkAssistant", "sessionId": result_session},
                })),
                _ => Ok(json!({"status": "accepted"})),
            }
        }

        fn query_command_result(
            &self,
            session_id: Option<&str>,
            command_id: &str,
        ) -> Result<CommandQueryResult, String> {
            if self.query_error.load(Ordering::SeqCst) {
                return Err("查询失败".to_owned());
            }
            if self.query_unavailable.load(Ordering::SeqCst) {
                return Ok(CommandQueryResult::Ack(json!({
                    "status": "failed",
                    "reasonCode": COMMAND_QUERY_UNAVAILABLE_REASON,
                })));
            }
            let key = format!("{}:{command_id}", session_id.unwrap_or("null"));
            match lock_state(&self.queries).get(&key).cloned() {
                Some(ack) => Ok(CommandQueryResult::Ack(ack)),
                None => Ok(CommandQueryResult::Unknown),
            }
        }

        fn release_sessions_under_directory(
            &self,
            _directory: &str,
        ) -> Result<ReleaseUnderDirectoryResult, String> {
            self.release_calls.fetch_add(1, Ordering::SeqCst);
            lock_state(&self.release_result).clone()
        }
    }

    struct Fixture {
        root: PathBuf,
        db_path: PathBuf,
        workspace: PathBuf,
        repo: PathBuf,
        project_id: String,
        kernel: Arc<MockKernel>,
        service: Arc<WorktreeService>,
        events: smol::channel::Receiver<WorktreeServiceEvent>,
    }

    fn temp_root(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "nibi-worktree-service-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("temp root");
        dir
    }

    fn git_ok(cwd: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .expect("spawn git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn git_available() -> bool {
        std::process::Command::new("git")
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success())
    }

    fn fixture(label: &str, with_repo: bool) -> Fixture {
        let root = temp_root(label);
        let workspace = root.join("workspace");
        fs::create_dir_all(&workspace).expect("workspace");
        let repo = if with_repo {
            git_ok(&workspace, &["init", "-q"]);
            git_ok(&workspace, &["config", "user.email", "test@example.com"]);
            git_ok(&workspace, &["config", "user.name", "Test"]);
            git_ok(&workspace, &["config", "core.autocrlf", "false"]);
            fs::write(workspace.join("README.md"), "hello\n").expect("readme");
            git_ok(&workspace, &["add", "README.md"]);
            git_ok(&workspace, &["commit", "-q", "-m", "init"]);
            workspace.clone()
        } else {
            workspace.clone()
        };
        let db_path = root.join("tasks-index.sqlite");
        let mut index = load_task_index_at(&db_path, &root.join("legacy.json"), &workspace);
        let project = index
            .save_project(&SaveProjectInput {
                name: Some("Workspace".to_owned()),
                roots: Some(vec![workspace.to_string_lossy().into_owned()]),
                primary_root: Some(workspace.to_string_lossy().into_owned()),
                ..Default::default()
            })
            .expect("save project");
        drop(index);
        let db_path_clone = db_path.clone();
        // TaskIndex 连接关闭后，独立连接（WAL）即可读写同一库。
        let kernel = MockKernel::new();
        let slot = KernelSlot::new();
        slot.set(Some(kernel.clone() as Arc<dyn WorktreeKernel>));
        let (tx, events) = smol::channel::unbounded();
        let service = WorktreeService::new(root.clone(), db_path_clone, slot.clone(), tx, true);
        Fixture {
            root,
            db_path,
            workspace,
            repo,
            project_id: project.project_id,
            kernel,
            service,
            events,
        }
    }

    fn wait_settled(
        receiver: &smol::channel::Receiver<WorktreeServiceEvent>,
        timeout: Duration,
    ) -> ManagedWorktreeCreationSettlement {
        let deadline = Instant::now() + timeout;
        loop {
            while let Ok(event) = receiver.try_recv() {
                if let WorktreeServiceEvent::Settled(settlement) = event {
                    return settlement;
                }
            }
            assert!(Instant::now() < deadline, "等待 settlement 超时");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_creations(
        receiver: &smol::channel::Receiver<WorktreeServiceEvent>,
        timeout: Duration,
        predicate: impl Fn(&[ManagedWorktreeCreation]) -> bool,
    ) -> Vec<ManagedWorktreeCreation> {
        let deadline = Instant::now() + timeout;
        let mut latest = Vec::new();
        loop {
            while let Ok(event) = receiver.try_recv() {
                if let WorktreeServiceEvent::Creations(list) = event {
                    latest = list;
                    if predicate(&latest) {
                        return latest;
                    }
                }
            }
            if predicate(&latest) {
                return latest;
            }
            assert!(
                Instant::now() < deadline,
                "等待 creation 列表超时：{latest:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn payload(prompt: &str) -> Value {
        json!({
            "workspaceId": "/ignored",
            "firstInput": {"text": prompt, "mode": "build", "planEnabled": false},
        })
    }

    #[test]
    fn gate_rejects_removing_paths_and_unknown_cwd() {
        let gate = WorktreeRemovalGate::new();
        assert!(gate.acquire(Path::new("/data/wt/0a1f/repo")));
        assert!(!gate.acquire(Path::new("/data/wt/0a1f/repo")));
        assert!(gate.is_removing(Path::new("/data/wt/0a1f/repo/sub")));
        assert!(!gate.is_removing(Path::new("/data/wt/0a1f/other")));
        let result = gate.run_session_operation("s1", || None, || Ok::<_, String>(()));
        assert_eq!(
            result.expect_err("unknown cwd rejected"),
            "worktree.removing"
        );
        let result = gate.run_session_operation(
            "s1",
            || Some("/data/wt/0a1f/repo/sub".to_owned()),
            || Ok::<_, String>(()),
        );
        assert_eq!(
            result.expect_err("removing cwd rejected"),
            "worktree.removing"
        );
        let result = gate.run_session_operation(
            "s1",
            || Some("/data/wt/ffff/repo".to_owned()),
            || Ok::<_, String>(()),
        );
        assert!(result.is_ok());
        gate.release(Path::new("/data/wt/0a1f/repo"));
        assert!(!gate.is_removing(Path::new("/data/wt/0a1f/repo")));
    }

    #[test]
    fn new_task_creates_worktree_reserves_row_and_sends_trusted_payload() {
        if !git_available() {
            return;
        }
        let fixture = fixture("new-task", true);
        let creation_id = fixture
            .service
            .start_new_task(StartNewTaskRequest {
                project_id: fixture.project_id.clone(),
                workspace_path: fixture.workspace.to_string_lossy().into_owned(),
                workspace_identity: None,
                ref_name: None,
                payload: payload("hello worktree"),
            })
            .expect("start");
        let settlement = wait_settled(&fixture.events, Duration::from_secs(20));
        let ManagedWorktreeCreationSettlement::SessionStarted {
            creation_id: settled_id,
            workspace_path,
            session_id,
        } = settlement
        else {
            panic!("expected session started");
        };
        assert_eq!(settled_id, creation_id);
        assert_eq!(workspace_path, fixture.workspace.to_string_lossy());
        assert!(session_id.starts_with("sess_"));
        let command = fixture.kernel.last_command().expect("command");
        assert_eq!(command["type"], json!("createSession"));
        let sent = &command["payload"];
        assert_eq!(sent["sessionId"], json!(session_id));
        assert_eq!(sent["firstInput"]["text"], json!("hello worktree"));
        let cwd = sent["cwd"].as_str().expect("cwd");
        assert!(Path::new(cwd).is_dir(), "cwd should exist: {cwd}");
        let worktree_root = sent["worktreeCreation"]["path"]
            .as_str()
            .expect("worktree path");
        assert!(is_same_path(Path::new(worktree_root), Path::new(cwd)));
        assert_eq!(sent["worktreeCreation"]["ref"], Value::Null);
        assert!(
            sent["worktreeCreation"]["output"]
                .as_str()
                .expect("output")
                .contains("Starting worktree creation")
        );
        assert_eq!(
            sent["worktreeCreation"]["sha"].as_str().map(str::len),
            Some(40)
        );
        // 任务行已预留：root_path=cwd、worktree_root、project_id、execution_directories=[]。
        let store = WorktreeStore::new(fixture.db_path.clone());
        let tasks = store
            .list_tasks_by_worktree(worktree_root)
            .expect("list tasks");
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].task_id, session_id);
        assert_eq!(tasks[0].workspace_path, fixture.workspace.to_string_lossy());
        let task_ref = TaskRef {
            workspace_path: fixture.workspace.to_string_lossy().into_owned(),
            workspace_identity: None,
            task_id: session_id.clone(),
        };
        assert_eq!(
            store.read_task_cwd(&task_ref).expect("cwd"),
            Some(cwd.to_owned())
        );
        let dirs = store.resolve_session_directories(&task_ref).expect("dirs");
        assert_eq!(
            dirs.project_id.as_deref(),
            Some(fixture.project_id.as_str())
        );
        assert_eq!(dirs.workspace_path, cwd);
        assert!(dirs.additional_directories.is_empty());
        // 清理 worktree。
        let groups = fixture
            .service
            .list_worktrees(&fixture.project_id)
            .expect("groups");
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].worktrees.len(), 1);
        let entry = &groups[0].worktrees[0];
        assert_eq!(entry.tasks.len(), 1);
        assert_eq!(entry.tasks[0].task_id, session_id);
        let terminal_root = worktree_root.to_owned();
        fixture.service.set_terminal_checker(Arc::new(move |path| {
            same_path_resolved(Path::new(path), Path::new(&terminal_root))
        }));
        let blocked_by_terminal = fixture
            .service
            .remove_worktree(&fixture.project_id, worktree_root, false)
            .expect("remove with terminal");
        assert!(matches!(
            blocked_by_terminal,
            RemoveManagedWorktreeResult::Err(ManagedWorktreeError { ref code, detail: Some(ref detail) })
                if code == "worktree-in-use" && detail == "terminal"
        ));
        assert!(Path::new(worktree_root).is_dir());
        fixture.service.set_terminal_checker(Arc::new(|_| false));
        let force_removed = fixture
            .service
            .remove_worktree(&fixture.project_id, worktree_root, true)
            .expect("remove force with tasks");
        // 预留行任务数 >0：force 被 tasks 占用拒绝；clean 的非 force 删除允许并先卸载会话。
        assert!(matches!(
            force_removed,
            RemoveManagedWorktreeResult::Err(ManagedWorktreeError { ref code, detail: Some(ref detail) }) if code == "worktree-in-use" && detail == "tasks"
        ));
        let removed = fixture
            .service
            .remove_worktree(&fixture.project_id, worktree_root, false)
            .expect("remove clean");
        assert_eq!(removed, RemoveManagedWorktreeResult::Ok);
        let _ = fs::remove_dir_all(fixture.root);
    }

    #[test]
    fn start_preflights_project_and_support_errors() {
        if !git_available() {
            return;
        }
        let fixture = fixture("preflight", true);
        let bad_project = fixture
            .service
            .start_new_task(StartNewTaskRequest {
                project_id: "missing".to_owned(),
                workspace_path: fixture.workspace.to_string_lossy().into_owned(),
                workspace_identity: None,
                ref_name: None,
                payload: payload("x"),
            })
            .expect_err("missing project");
        assert_eq!(bad_project.code, "project.not-found");
        let not_primary = fixture
            .service
            .start_new_task(StartNewTaskRequest {
                project_id: fixture.project_id.clone(),
                workspace_path: fixture.root.join("other").to_string_lossy().into_owned(),
                workspace_identity: None,
                ref_name: None,
                payload: payload("x"),
            })
            .expect_err("not primary");
        assert_eq!(not_primary.code, "worktree.not-primary-root");
        let bad_payload = fixture
            .service
            .start_new_task(StartNewTaskRequest {
                project_id: fixture.project_id.clone(),
                workspace_path: fixture.workspace.to_string_lossy().into_owned(),
                workspace_identity: None,
                ref_name: None,
                payload: json!({}),
            })
            .expect_err("missing firstInput");
        assert_eq!(bad_payload.code, "worktree.invalid-command");
        fixture
            .kernel
            .supports_worktree
            .store(false, Ordering::SeqCst);
        let unsupported = fixture
            .service
            .start_new_task(StartNewTaskRequest {
                project_id: fixture.project_id.clone(),
                workspace_path: fixture.workspace.to_string_lossy().into_owned(),
                workspace_identity: None,
                ref_name: None,
                payload: payload("x"),
            })
            .expect_err("unsupported");
        assert_eq!(unsupported.code, "unsupported-agent");
        assert!(!fixture.service.supports_worktree_cwd(None));
        let _ = fs::remove_dir_all(fixture.root);
    }

    #[test]
    fn failed_session_retry_continue_and_dismiss_flow() {
        if !git_available() {
            return;
        }
        let fixture = fixture("retry", true);
        *lock_state(&fixture.kernel.reject_status) = Some("rejected".to_owned());
        let creation_id = fixture
            .service
            .start_new_task(StartNewTaskRequest {
                project_id: fixture.project_id.clone(),
                workspace_path: fixture.workspace.to_string_lossy().into_owned(),
                workspace_identity: None,
                ref_name: None,
                payload: payload("retry me"),
            })
            .expect("start");
        let failed = wait_creations(&fixture.events, Duration::from_secs(20), |list| {
            list.iter().any(|record| {
                record.id == creation_id
                    && record.phase == CreationPhase::Failed
                    && record.worktree_path.is_some()
            })
        });
        let record = failed
            .into_iter()
            .find(|record| record.id == creation_id)
            .expect("record");
        assert_eq!(
            record.error.as_ref().map(|error| error.code.as_str()),
            Some("session-failed")
        );
        let worktree_path = record.worktree_path.clone().expect("worktree path");
        let first_command = fixture.kernel.last_command().expect("first command");
        let first_session = first_command["payload"]["sessionId"]
            .as_str()
            .expect("session")
            .to_owned();
        // 查询未记录 -> 撤销预留、卸载失败会话、换 sessionId/commandId；release 返回 busy 则拒绝。
        *lock_state(&fixture.kernel.release_result) = Ok(ReleaseUnderDirectoryResult {
            released: Vec::new(),
            busy: vec!["busy-session".to_owned()],
        });
        let err = fixture
            .service
            .retry_creation(&creation_id)
            .expect_err("busy blocks retry");
        assert_eq!(err.code, WORKTREE_IN_USE_ERROR);
        assert_eq!(fixture.service.list_creations().len(), 1);
        assert_eq!(
            fixture.service.list_creations()[0].phase,
            CreationPhase::Failed
        );
        assert!(fixture.service.list_creations()[0].worktree_path.is_some());
        // 查询不可用时不进行破坏性清理。
        fixture
            .kernel
            .query_unavailable
            .store(true, Ordering::SeqCst);
        let err = fixture
            .service
            .retry_creation(&creation_id)
            .expect_err("unavailable blocks");
        assert_eq!(err.code, COMMAND_UNCONFIRMED_ERROR);
        fixture
            .kernel
            .query_unavailable
            .store(false, Ordering::SeqCst);
        // 取消拒绝并重试：会换新 sessionId，并复用已建好的 worktree。
        *lock_state(&fixture.kernel.reject_status) = None;
        *lock_state(&fixture.kernel.release_result) = Ok(ReleaseUnderDirectoryResult {
            released: Vec::new(),
            busy: Vec::new(),
        });
        fixture
            .service
            .retry_creation(&creation_id)
            .expect("retry ok");
        let settlement = wait_settled(&fixture.events, Duration::from_secs(20));
        let ManagedWorktreeCreationSettlement::SessionStarted { session_id, .. } = settlement
        else {
            panic!("expected started");
        };
        assert_ne!(session_id, first_session);
        let retried_command = fixture.kernel.last_command().expect("retried");
        assert_eq!(retried_command["payload"]["sessionId"], json!(session_id));
        assert_eq!(
            retried_command["payload"]["worktreeCreation"]["path"],
            json!(worktree_path)
        );
        assert_eq!(fixture.kernel.release_calls.load(Ordering::SeqCst), 2);
        // 释放门禁。
        assert!(
            !fixture
                .service
                .run_guarded_session_operation(
                    "s",
                    Some(worktree_path.clone()),
                    || Ok::<_, String>(())
                )
                .is_err()
        );
        let _ = fs::remove_dir_all(fixture.root);
    }

    #[test]
    fn continue_without_worktree_and_dismiss_restore_and_cleanup() {
        if !git_available() {
            return;
        }
        let fixture_continue = fixture("continue", true);
        *lock_state(&fixture_continue.kernel.reject_status) = Some("rejected".to_owned());
        let creation_id = fixture_continue
            .service
            .start_new_task(StartNewTaskRequest {
                project_id: fixture_continue.project_id.clone(),
                workspace_path: fixture_continue.workspace.to_string_lossy().into_owned(),
                workspace_identity: None,
                ref_name: None,
                payload: payload("local instead"),
            })
            .expect("start");
        wait_creations(&fixture_continue.events, Duration::from_secs(20), |list| {
            list.iter()
                .any(|record| record.id == creation_id && record.phase == CreationPhase::Failed)
        });
        let worktree_path = fixture_continue.service.list_creations()[0]
            .worktree_path
            .clone()
            .expect("worktree");
        *lock_state(&fixture_continue.kernel.reject_status) = None;
        fixture_continue
            .service
            .continue_without_worktree(&creation_id)
            .expect("continue local");
        let settlement = wait_settled(&fixture_continue.events, Duration::from_secs(20));
        let ManagedWorktreeCreationSettlement::SessionStarted { session_id, .. } = settlement
        else {
            panic!("expected started");
        };
        let command = fixture_continue
            .kernel
            .last_command()
            .expect("local command");
        assert_eq!(command["type"], json!("createSession"));
        assert_eq!(command["payload"]["sessionId"], json!(session_id));
        assert!(command["payload"].get("cwd").is_none());
        assert!(command["payload"].get("worktreeCreation").is_none());
        assert!(
            !Path::new(&worktree_path).exists(),
            "residual worktree removed"
        );
        let _ = fs::remove_dir_all(fixture_continue.root);

        // dismiss：失败后放弃，结算为 Dismissed 并恢复草稿文本；残留目录清理。
        let fixture_dismiss = fixture("dismiss", true);
        *lock_state(&fixture_dismiss.kernel.reject_status) = Some("rejected".to_owned());
        let creation_id = fixture_dismiss
            .service
            .start_new_task(StartNewTaskRequest {
                project_id: fixture_dismiss.project_id.clone(),
                workspace_path: fixture_dismiss.workspace.to_string_lossy().into_owned(),
                workspace_identity: None,
                ref_name: None,
                payload: payload("dismiss me"),
            })
            .expect("start");
        wait_creations(&fixture_dismiss.events, Duration::from_secs(20), |list| {
            list.iter()
                .any(|record| record.id == creation_id && record.phase == CreationPhase::Failed)
        });
        let worktree_path = fixture_dismiss.service.list_creations()[0]
            .worktree_path
            .clone()
            .expect("worktree");
        fixture_dismiss
            .service
            .dismiss_creation(&creation_id)
            .expect("dismiss");
        let settlement = wait_settled(&fixture_dismiss.events, Duration::from_secs(20));
        match settlement {
            ManagedWorktreeCreationSettlement::Dismissed {
                creation_id: id,
                workspace_path,
                prompt_text,
            } => {
                assert_eq!(id, creation_id);
                assert_eq!(workspace_path, fixture_dismiss.workspace.to_string_lossy());
                assert_eq!(prompt_text.as_deref(), Some("dismiss me"));
            }
            other => panic!("expected dismissed, got {other:?}"),
        }
        assert!(!Path::new(&worktree_path).exists());
        let _ = fs::remove_dir_all(fixture_dismiss.root);
    }

    #[test]
    fn fork_uses_parent_cwd_and_carries_uncommitted_changes() {
        if !git_available() {
            return;
        }
        let fixture = fixture("fork", true);
        // 先创建一个真实父任务行（普通任务主目录），并修改父目录的未提交改动。
        let parent_task = TaskRef {
            workspace_path: fixture.workspace.to_string_lossy().into_owned(),
            workspace_identity: None,
            task_id: "parent-session".to_owned(),
        };
        let store = WorktreeStore::new(fixture.db_path.clone());
        // 用 TaskIndex 预订父任务行：通过独立连接直接写。先让 TaskIndex 重新打开以包含 changes。
        // 这里改用一个最小的项目任务预留（不带 placement，workspace 在项目 roots 内）。
        let _ = store
            .reserve_created_task(&ReserveCreatedTaskInput {
                task: &parent_task,
                project_id: Some(&fixture.project_id),
                additional_directories: None,
                managed_worktree: None,
                cwd: None,
                worktree_root: None,
                forked_from_task_id: None,
            })
            .expect("reserve parent");
        // 父任务行需要 project_id，reserve 已写入 project_id。
        let _ = fixture.repo;
        fs::write(fixture.workspace.join("README.md"), "uncommitted\n").expect("edit");
        fs::write(fixture.workspace.join("untracked.txt"), "new\n").expect("untracked");
        let creation_id = fixture
            .service
            .fork_to_worktree(ForkToWorktreeRequest {
                workspace_path: fixture.workspace.to_string_lossy().into_owned(),
                workspace_identity: None,
                parent_session_id: "parent-session".to_owned(),
                target_row_id: 3,
                target_entity_id: "entity-1".to_owned(),
                base_revision: 7,
                base_log_epoch: "epoch-1".to_owned(),
            })
            .expect("fork start");
        let settlement = wait_settled(&fixture.events, Duration::from_secs(20));
        let ManagedWorktreeCreationSettlement::SessionStarted {
            creation_id: id,
            session_id,
            ..
        } = settlement
        else {
            panic!("expected fork started");
        };
        assert_eq!(id, creation_id);
        let command = fixture.kernel.last_command().expect("fork command");
        assert_eq!(command["type"], json!("forkAssistant"));
        assert_eq!(command["sessionId"], json!("parent-session"));
        assert_eq!(command["baseRevision"], json!(7));
        assert_eq!(command["baseLogEpoch"], json!("epoch-1"));
        assert_eq!(command["payload"]["target"]["rowId"], json!(3));
        assert_eq!(
            command["payload"]["targetCwd"]["childSessionId"],
            json!(session_id)
        );
        let cwd = command["payload"]["targetCwd"]["cwd"]
            .as_str()
            .expect("cwd");
        assert_eq!(
            fs::read_to_string(Path::new(cwd).join("README.md")).expect("read"),
            "uncommitted\n"
        );
        assert_eq!(
            fs::read_to_string(Path::new(cwd).join("untracked.txt")).expect("read"),
            "new\n"
        );
        assert!(command["payload"]["targetCwd"]["worktreeCreation"]["ref"].is_null());
        let _ = fs::remove_dir_all(fixture.root);
    }

    #[test]
    fn fork_without_project_is_rejected_and_remove_honors_dirty_and_busy() {
        if !git_available() {
            return;
        }
        let fixture = fixture("remove", true);
        // 无项目归属的父任务 → requires-project。
        let err = fixture
            .service
            .fork_to_worktree(ForkToWorktreeRequest {
                workspace_path: fixture.workspace.to_string_lossy().into_owned(),
                workspace_identity: None,
                parent_session_id: "ghost".to_owned(),
                target_row_id: 1,
                target_entity_id: "e".to_owned(),
                base_revision: 0,
                base_log_epoch: "epoch".to_owned(),
            })
            .expect_err("requires project");
        assert_eq!(err.code, "worktree.requires-project");

        // 建一个没有任务引用的 worktree；dirty 时拒绝、清理后成功。
        let git = ManagedWorktreeGit::new(fixture.root.clone());
        let mut output = String::new();
        let created = git
            .create(
                &CreateManagedWorktreeRequest {
                    source_path: fixture.workspace.clone(),
                    start_ref: None,
                    carry_changes: false,
                },
                |text| output.push_str(text),
                |_| {},
            )
            .expect("create");
        let CreateManagedWorktreeResult::Ok { worktree, .. } = created else {
            panic!("create failed: {created:?}");
        };
        let worktree_root = worktree.path.clone();
        // 删除门禁：CLI 报告会话仍忙时拒绝删除，不触碰 worktree。
        *lock_state(&fixture.kernel.release_result) = Ok(ReleaseUnderDirectoryResult {
            released: Vec::new(),
            busy: vec!["s1".to_owned()],
        });
        let busy = fixture
            .service
            .remove_worktree(&fixture.project_id, &worktree_root, false)
            .expect("remove busy");
        assert!(matches!(
            busy,
            RemoveManagedWorktreeResult::Err(ManagedWorktreeError {
                ref code,
                detail: Some(ref detail),
            }) if code == "worktree-in-use" && detail == "running"
        ));
        assert!(Path::new(&worktree_root).exists());
        *lock_state(&fixture.kernel.release_result) = Ok(ReleaseUnderDirectoryResult {
            released: Vec::new(),
            busy: Vec::new(),
        });
        assert!(
            fixture
                .service
                .prune_worktrees(&fixture.project_id, &fixture.workspace.to_string_lossy())
                .is_ok()
        );
        assert_eq!(
            fixture
                .service
                .prune_worktrees(&fixture.project_id, "/definitely/not/a/project/root")
                .expect_err("outside root"),
            "worktree.not-managed"
        );
        fs::write(Path::new(&worktree_root).join("README.md"), "dirty\n").expect("dirty");
        let dirty = fixture
            .service
            .remove_worktree(&fixture.project_id, &worktree_root, false)
            .expect("remove dirty");
        assert!(matches!(
            dirty,
            RemoveManagedWorktreeResult::Err(ManagedWorktreeError { ref code, .. }) if code == "worktree-dirty"
        ));
        // force 无任务使用可删。
        let force = fixture
            .service
            .remove_worktree(&fixture.project_id, &worktree_root, true)
            .expect("remove force");
        assert_eq!(force, RemoveManagedWorktreeResult::Ok);
        let _ = fs::remove_dir_all(fixture.root);
    }
}
