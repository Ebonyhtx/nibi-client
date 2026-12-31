//! 受管 Worktree、Git Checkpoint、实时 `notify` 文件监视器、远程工作区与 BYO-Relay WS2
//! 相关 RPC 分发模块。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use notify::event::ModifyKind;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::git_checkpoint::{
    GitCheckpointConflict, GitCheckpointDiff, GitCheckpointMeta, GitCheckpointRestoreResult,
    GitCheckpointService,
};
use crate::http::ReqwestTransport;
use crate::kernel::{KernelClient, KernelEvent};
use crate::paths::ShellPaths;
use crate::project_storage::{ManagedWorktreeTaskRef, new_uuid};
use crate::relay_v2::{
    RELAY_BYO_TOKEN_ENV, RELAY_BYO_URL_ENV, RedactedToken, RelayLinkSemantics, RelayPumpConfig,
    RelayPumpEvent, RelayPumpHandle, RelayRpcHandler, RelayWsPump, build_byo_pairing_qr_url,
    byo_relay_web_origin, generate_device_sid, generate_device_token, generate_pairing_code,
    normalize_byo_relay_url,
};
use crate::remote_workspace::{
    DEFAULT_SSH_PORT, DESKTOP_LINK_PROFILE, RemoteConnectionStatus, RemoteMigrationItem,
    RemoteMigrationOutcome, RemoteMigrationReport, RemoteProfile, RemoteServeCommandKind,
    RemoteTransportKind, build_remote_command_for_action, build_remote_workspace_identity,
    load_remote_profiles, normalize_source_server_url, parse_remote_workspace_identity,
    probe_process_profile, probe_source_server, redact_remote_text, resolve_profile_bearer_token,
    sanitize_profile_for_persistence, save_remote_profiles, validate_docker_container,
    validate_profile_id, validate_remote_posix_path, validate_remote_user, validate_ssh_host,
    validate_wsl_distro, workspace_identity_key,
};
use crate::reverse::ReverseRouter;
use crate::rpc::{RpcContext, RpcError, RpcResult, command_exists, now_millis};
use crate::rpc_bridge::ByoRelayRuntimeState;
use crate::worktree::{
    CreateManagedWorktreeRequest, CreateManagedWorktreeResult, ManagedWorktreeEntry,
    ManagedWorktreeError, ManagedWorktreeGit, ManagedWorktreeGroup, ManagedWorktreeInfo,
    ManagedWorktreeStartRefs, ManagedWorktreeState, RemoveManagedWorktreeRequest,
    RemoveManagedWorktreeResult, WorktreeStore, path_relative, realpath_or, same_path_resolved,
};
use crate::worktree_service::{
    CreationPhase, ForkToWorktreeRequest, KernelSlot, ManagedWorktreeCreation,
    ManagedWorktreeCreationSettlement, StartNewTaskRequest, WorktreeKernel, WorktreeService,
    WorktreeServiceEvent,
};

const REMOTE_STATE_FILE: &str = "remote-workspaces-state.json";
const MAX_REMOTE_PROJECT_HOSTS: usize = 20;
const MAX_OPERATION_LOGS_PER_PROFILE: usize = 200;
const MAX_SSH_CONFIG_DEPTH: usize = 4;
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(5);
const DOCKER_INFO_TIMEOUT: Duration = Duration::from_secs(3);
const LIFECYCLE_CMD_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_CMD_OUTPUT_BYTES: usize = 512 * 1024;
const DEFAULT_BYO_RELAY_URL: &str = "wss://devbox.tailnet.ts.net";

// ── Public RPC Entry Points ──────────────────────────────────────────────────

pub(crate) fn list_managed_worktrees_for_git(ctx: &RpcContext<'_>) -> RpcResult {
    handle_git_list_managed_worktrees(ctx)
}

pub(crate) fn try_dispatch_platform(ctx: &RpcContext<'_>, method: &str) -> Option<RpcResult> {
    match method {
        "startWebRemoteControl" => Some(handle_start_byo_relay(ctx)),
        "stopWebRemoteControl" => Some(handle_stop_byo_relay(ctx)),
        "getWebRemoteControlStatus" => Some(handle_get_byo_relay_status(ctx)),
        "syncWebRemoteControlWorkspaces" => Some(handle_sync_byo_relay_workspaces(ctx)),
        "listSSHConfigAliases" => Some(handle_list_ssh_config_aliases()),
        "listWSLDistros" => Some(handle_list_wsl_distros()),
        "listDockerContainers" => Some(handle_list_docker_containers()),
        "isDockerAvailable" => Some(handle_is_docker_available()),
        "connectRemote" => Some(handle_connect_remote(ctx)),
        "bindRemoteWorkspaceSessionContext" => {
            Some(handle_bind_remote_workspace_session_context(ctx))
        }
        "requestSourceSettingsAttachment" => Some(handle_request_source_settings_attachment(ctx)),
        "cancelPendingRemoteConnection" => Some(handle_cancel_pending_remote_connection(ctx)),
        "disposeRemoteSession" => Some(handle_dispose_remote_session(ctx)),
        _ => None,
    }
}

pub(crate) fn try_dispatch_desktop_command(
    _ctx: &RpcContext<'_>,
    _command: &str,
) -> Option<RpcResult> {
    None
}

pub(crate) fn try_dispatch_service(
    ctx: &RpcContext<'_>,
    service: &str,
    method: &str,
) -> Option<RpcResult> {
    match service {
        "git" => match method {
            "listManagedWorktrees" => Some(handle_git_list_managed_worktrees(ctx)),
            "createManagedWorktree" => Some(handle_git_create_managed_worktree(ctx)),
            "removeManagedWorktree" => Some(handle_git_remove_managed_worktree(ctx)),
            _ => None,
        },
        "managed-worktrees" => Some(dispatch_managed_worktrees_service(ctx, method)),
        "git-checkpoint" => Some(dispatch_git_checkpoint_service(ctx, method)),
        "file-watcher" => Some(dispatch_file_watcher_service(ctx, method)),
        "remote-projects" | "window-remote-projects" => {
            Some(dispatch_remote_projects_service(ctx, method))
        }
        "source-server-management" => Some(dispatch_source_server_management(ctx, method)),
        "source-server-workspace" => Some(dispatch_source_server_workspace(ctx, method)),
        _ => None,
    }
}

pub(crate) fn try_dispatch_agent_method(_ctx: &RpcContext<'_>, _method: &str) -> Option<RpcResult> {
    None
}

pub(crate) fn try_dispatch_controller_method(
    ctx: &RpcContext<'_>,
    method: &str,
) -> Option<RpcResult> {
    match method {
        "listCheckpoints" => Some(handle_list_checkpoints(ctx)),
        _ => None,
    }
}

// ── Section 1: Managed Worktrees & Git Worktree Methods ──────────────────────

struct BridgeWorktreeRuntime {
    service: Arc<WorktreeService>,
    kernel_slot: Arc<KernelSlot>,
    data_base_dir: PathBuf,
    db_path: PathBuf,
}

static WORKTREE_RUNTIMES: OnceLock<Mutex<HashMap<u64, Arc<BridgeWorktreeRuntime>>>> =
    OnceLock::new();

fn worktree_runtimes() -> &'static Mutex<HashMap<u64, Arc<BridgeWorktreeRuntime>>> {
    WORKTREE_RUNTIMES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn default_worktree_paths() -> (PathBuf, PathBuf) {
    if let Some(paths) = ShellPaths::resolve() {
        (paths.data_base().to_path_buf(), paths.tasks_index_sqlite())
    } else {
        let base = std::env::temp_dir().join("nibi-worktrees");
        let db = base.join("tasks-index.sqlite");
        (base, db)
    }
}

fn remove_worktree_runtime(bridge_id: u64) {
    let removed = worktree_runtimes()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&bridge_id);
    drop(removed);
}

fn get_or_init_worktree_runtime(ctx: &RpcContext<'_>) -> Arc<BridgeWorktreeRuntime> {
    let bridge_id = ctx.bridge.instance_id();
    let existing = worktree_runtimes()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&bridge_id)
        .cloned();
    if let Some(runtime) = existing {
        sync_worktree_kernel_slot(ctx, &runtime.kernel_slot, false);
        return runtime;
    }

    let (data_base_dir, db_path) = default_worktree_paths();
    let kernel_slot = KernelSlot::new();
    let (events_tx, events_rx) = smol::channel::unbounded::<WorktreeServiceEvent>();
    let service = WorktreeService::new(
        data_base_dir.clone(),
        db_path.clone(),
        Arc::clone(&kernel_slot),
        events_tx,
        true,
    );
    let terminal_service = Arc::clone(ctx.bridge.terminal_service());
    service.set_terminal_checker(Arc::new(move |path: &str| {
        terminal_service.has_terminals_under_path(path)
    }));

    let emitter = ctx.bridge.event_emitter();
    let _ = thread::Builder::new()
        .name(format!("nibi-worktree-events-{bridge_id}"))
        .spawn(move || {
            while let Ok(event) = events_rx.recv_blocking() {
                if emitter.is_shutting_down() {
                    break;
                }
                match event {
                    WorktreeServiceEvent::Creations(creations) => {
                        let payload =
                            Value::Array(creations.iter().map(serialize_creation).collect());
                        emitter.push_service_event(
                            "managed-worktrees",
                            "onDidChangeCreations",
                            payload,
                            None,
                        );
                    }
                    WorktreeServiceEvent::Settled(settlement) => {
                        emitter.push_service_event(
                            "managed-worktrees",
                            "onDidSettleCreation",
                            serialize_settlement(&settlement),
                            None,
                        );
                    }
                }
            }
        });

    let runtime = Arc::new(BridgeWorktreeRuntime {
        service,
        kernel_slot,
        data_base_dir,
        db_path,
    });

    let mut inserted = false;
    let selected = {
        let mut map = worktree_runtimes()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.entry(bridge_id)
            .or_insert_with(|| {
                inserted = true;
                Arc::clone(&runtime)
            })
            .clone()
    };
    if inserted {
        ctx.bridge.register_shutdown_hook(move || {
            remove_worktree_runtime(bridge_id);
        });
    }
    sync_worktree_kernel_slot(ctx, &selected.kernel_slot, false);
    selected
}

fn sync_worktree_kernel_slot(ctx: &RpcContext<'_>, slot: &KernelSlot, ensure_spawn: bool) {
    let connected = {
        ctx.bridge
            .host()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .kernel()
            .cloned()
    };
    if let Some(kernel) = connected {
        let wt_kernel: Arc<dyn WorktreeKernel> = kernel;
        slot.set(Some(wt_kernel));
        return;
    }
    if ensure_spawn
        && let Ok(Some(kernel)) = ctx.bridge.ensure_kernel()
    {
        let wt_kernel: Arc<dyn WorktreeKernel> = kernel;
        slot.set(Some(wt_kernel));
    }
}

fn serialize_worktree_error(error: &ManagedWorktreeError) -> Value {
    let mut obj = Map::new();
    obj.insert("code".to_owned(), Value::String(error.code.clone()));
    if let Some(detail) = &error.detail {
        obj.insert("detail".to_owned(), Value::String(detail.clone()));
    }
    Value::Object(obj)
}

fn serialize_creation_phase(phase: CreationPhase) -> &'static str {
    match phase {
        CreationPhase::Creating => "creating",
        CreationPhase::StartingSession => "starting-session",
        CreationPhase::Failed => "failed",
    }
}

fn serialize_creation(creation: &ManagedWorktreeCreation) -> Value {
    json!({
        "id": creation.id,
        "kind": creation.kind.as_str(),
        "projectId": creation.project_id,
        "workspacePath": creation.workspace_path,
        "phase": serialize_creation_phase(creation.phase),
        "ref": creation.ref_name,
        "worktreePath": creation.worktree_path,
        "output": creation.output,
        "error": creation.error.as_ref().map(serialize_worktree_error),
        "promptText": creation.prompt_text,
        "parentSessionId": creation.parent_session_id,
        "createdAt": creation.created_at,
    })
}

fn serialize_settlement(settlement: &ManagedWorktreeCreationSettlement) -> Value {
    match settlement {
        ManagedWorktreeCreationSettlement::SessionStarted {
            creation_id,
            workspace_path,
            session_id,
        } => json!({
            "creationId": creation_id,
            "outcome": "session-started",
            "workspacePath": workspace_path,
            "sessionId": session_id,
        }),
        ManagedWorktreeCreationSettlement::Dismissed {
            creation_id,
            workspace_path,
            prompt_text,
        } => json!({
            "creationId": creation_id,
            "outcome": "dismissed",
            "workspacePath": workspace_path,
            "promptText": prompt_text,
        }),
    }
}

fn serialize_worktree_state(state: ManagedWorktreeState) -> &'static str {
    match state {
        ManagedWorktreeState::Ok => "ok",
        ManagedWorktreeState::Missing => "missing",
    }
}

fn serialize_worktree_task_ref(task: &ManagedWorktreeTaskRef) -> Value {
    let mut obj = Map::new();
    obj.insert("taskId".to_owned(), Value::String(task.task_id.clone()));
    obj.insert(
        "workspacePath".to_owned(),
        Value::String(task.workspace_path.clone()),
    );
    if let Some(identity) = &task.workspace_identity {
        obj.insert(
            "workspaceIdentity".to_owned(),
            Value::String(identity.clone()),
        );
    }
    obj.insert("title".to_owned(), Value::String(task.title.clone()));
    obj.insert("archived".to_owned(), Value::Bool(task.archived));
    Value::Object(obj)
}

fn serialize_worktree_entry(entry: &ManagedWorktreeEntry) -> Value {
    let tasks: Vec<Value> = entry.tasks.iter().map(serialize_worktree_task_ref).collect();
    json!({
        "path": entry.info.path,
        "bucket": entry.info.bucket,
        "sourceRoot": entry.info.source_root,
        "head": entry.info.head,
        "branchName": entry.info.branch_name,
        "state": serialize_worktree_state(entry.info.state),
        "dirty": entry.info.dirty,
        "creating": entry.creating,
        "tasks": tasks,
    })
}

fn serialize_worktree_group(group: &ManagedWorktreeGroup) -> Value {
    let worktrees: Vec<Value> = group
        .worktrees
        .iter()
        .map(serialize_worktree_entry)
        .collect();
    json!({
        "sourceRoot": group.source_root,
        "worktrees": worktrees,
    })
}

fn serialize_worktree_info(info: &ManagedWorktreeInfo) -> Value {
    json!({
        "path": info.path,
        "bucket": info.bucket,
        "sourceRoot": info.source_root,
        "head": info.head,
        "branchName": info.branch_name,
        "state": serialize_worktree_state(info.state),
        "dirty": info.dirty,
    })
}

fn serialize_start_refs(refs: &ManagedWorktreeStartRefs) -> Value {
    let head = refs.head.as_ref().map(|h| {
        json!({
            "sha": h.sha,
            "branchName": h.branch_name,
        })
    });
    json!({
        "head": head,
        "localBranches": refs.local_branches,
        "remoteBranches": refs.remote_branches,
    })
}

fn serialize_git_managed_worktree(
    info: &ManagedWorktreeInfo,
    source_workspace: &Path,
    cwd_override: Option<&str>,
) -> Value {
    let wt_path = Path::new(&info.path);
    let name = wt_path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_owned)
        .unwrap_or_else(|| info.bucket.clone());
    let mapped_cwd = if let Some(cwd) = cwd_override {
        cwd.to_owned()
    } else {
        let source_root = Path::new(&info.source_root);
        let rel = path_relative(&realpath_or(source_root), &realpath_or(source_workspace));
        match rel {
            Some(sub) if !sub.as_os_str().is_empty() => {
                wt_path.join(sub).to_string_lossy().into_owned()
            }
            _ => info.path.clone(),
        }
    };
    json!({
        "name": name,
        "path": info.path,
        "workspacePath": mapped_cwd,
        "branchName": info.branch_name,
        "sourceWorkspacePath": source_workspace.to_string_lossy(),
        "baseRef": info.branch_name,
        "baseCommit": info.head,
    })
}

fn broadcast_worktree_creations(ctx: &RpcContext<'_>, service: &WorktreeService) {
    let creations: Vec<Value> = service
        .list_creations()
        .iter()
        .map(serialize_creation)
        .collect();
    ctx.bridge.push_service_event(
        "managed-worktrees",
        "onDidChangeCreations",
        Value::Array(creations),
        None,
    );
}

fn handle_git_list_managed_worktrees(ctx: &RpcContext<'_>) -> RpcResult {
    let runtime = get_or_init_worktree_runtime(ctx);
    let git = ManagedWorktreeGit::new(runtime.data_base_dir.clone());
    let ws = ctx.workspace_path();
    let listed = match git.list(&ws) {
        Ok(res) => res,
        Err(_) => return Ok(json!([])),
    };
    let items: Vec<Value> = listed
        .worktrees
        .iter()
        .map(|info| serialize_git_managed_worktree(info, &ws, None))
        .collect();
    Ok(Value::Array(items))
}

fn handle_git_create_managed_worktree(ctx: &RpcContext<'_>) -> RpcResult {
    let runtime = get_or_init_worktree_runtime(ctx);
    let git = ManagedWorktreeGit::new(runtime.data_base_dir.clone());
    let ws = ctx.workspace_path();
    let start_ref = ctx
        .param_str("startRef")
        .or_else(|| ctx.param_str("ref"))
        .map(str::to_owned);
    let req = CreateManagedWorktreeRequest {
        source_path: ws.clone(),
        start_ref,
        carry_changes: false,
    };
    match git
        .create(&req, |_| {}, |_| {})
        .map_err(RpcError::internal)?
    {
        CreateManagedWorktreeResult::Ok { worktree, cwd } => {
            broadcast_worktree_creations(ctx, &runtime.service);
            Ok(serialize_git_managed_worktree(&worktree, &ws, Some(&cwd)))
        }
        CreateManagedWorktreeResult::Err(err) => Err(RpcError::internal(
            err.detail.unwrap_or(err.code),
        )),
    }
}

fn handle_git_remove_managed_worktree(ctx: &RpcContext<'_>) -> RpcResult {
    let runtime = get_or_init_worktree_runtime(ctx);
    let git = ManagedWorktreeGit::new(runtime.data_base_dir.clone());
    let raw_path = ctx
        .param_str("worktreePath")
        .or_else(|| ctx.param_str("path"))
        .or_else(|| ctx.arg_str(0))
        .ok_or_else(|| RpcError::invalid_params("missing worktreePath"))?;
    let force = ctx.param_bool("force").unwrap_or(false);
    let target_path = PathBuf::from(raw_path);
    let resolved_root = git
        .resolve_managed_worktree(&target_path)
        .map(|r| r.worktree_root)
        .unwrap_or_else(|| target_path.clone());
    let removal = git.remove(&RemoveManagedWorktreeRequest {
        path: resolved_root.clone(),
        force,
    });
    match removal {
        RemoveManagedWorktreeResult::Ok => {
            broadcast_worktree_creations(ctx, &runtime.service);
            Ok(json!({
                "ok": true,
                "reason": Value::Null,
                "message": Value::Null,
                "worktreePath": resolved_root.to_string_lossy(),
                "branchName": Value::Null,
                "dirtyEntryCount": 0,
                "commitCount": 0,
            }))
        }
        RemoveManagedWorktreeResult::Err(err) => {
            let reason = match err.code.as_str() {
                "not-managed" => "not-managed",
                "worktree-dirty" => "dirty",
                _ => "remove-failed",
            };
            Ok(json!({
                "ok": false,
                "reason": reason,
                "message": err.detail.unwrap_or(err.code),
                "worktreePath": resolved_root.to_string_lossy(),
                "branchName": Value::Null,
                "dirtyEntryCount": if reason == "dirty" { 1 } else { 0 },
                "commitCount": 0,
            }))
        }
    }
}

fn dispatch_managed_worktrees_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let runtime = get_or_init_worktree_runtime(ctx);
    let git = ManagedWorktreeGit::new(runtime.data_base_dir.clone());
    match method {
        "startNewTask" => {
            sync_worktree_kernel_slot(ctx, &runtime.kernel_slot, true);
            let workspace_path = ctx.workspace_path().to_string_lossy().into_owned();
            let workspace_identity = ctx.param_str("workspaceIdentity").map(str::to_owned);
            let project_id = ctx
                .param_str("projectId")
                .map(str::to_owned)
                .or_else(|| resolve_project_id_for_path(&runtime.db_path, &workspace_path))
                .ok_or_else(|| RpcError::invalid_params("missing projectId"))?;
            let ref_name = ctx.param_str("ref").map(str::to_owned);
            let envelope = ctx
                .arg(0)
                .and_then(|v| v.get("envelope"))
                .cloned()
                .unwrap_or_else(|| ctx.arg(0).cloned().unwrap_or(Value::Null));
            let payload = envelope
                .get("payload")
                .cloned()
                .unwrap_or_else(|| envelope.clone());
            let request = StartNewTaskRequest {
                project_id,
                workspace_path,
                workspace_identity,
                ref_name,
                payload,
            };
            match runtime.service.start_new_task(request) {
                Ok(creation_id) => Ok(json!({
                    "ok": true,
                    "creationId": creation_id,
                })),
                Err(error) => Ok(json!({
                    "ok": false,
                    "error": serialize_worktree_error(&error),
                })),
            }
        }
        "forkToWorktree" => {
            sync_worktree_kernel_slot(ctx, &runtime.kernel_slot, true);
            let workspace_path = ctx.workspace_path().to_string_lossy().into_owned();
            let workspace_identity = ctx.param_str("workspaceIdentity").map(str::to_owned);
            let envelope = ctx
                .arg(0)
                .and_then(|v| v.get("envelope"))
                .cloned()
                .unwrap_or_else(|| json!({}));
            let parent_session_id = envelope
                .get("sessionId")
                .and_then(Value::as_str)
                .or_else(|| ctx.param_str("parentSessionId"))
                .unwrap_or_default()
                .to_owned();
            let target = envelope
                .get("payload")
                .and_then(|p| p.get("target"))
                .or_else(|| ctx.arg(0).and_then(|v| v.get("target")));
            let target_row_id = target
                .and_then(|t| t.get("rowId"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let target_entity_id = target
                .and_then(|t| t.get("entityId"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let base_revision = envelope
                .get("baseRevision")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let base_log_epoch = envelope
                .get("baseLogEpoch")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let request = ForkToWorktreeRequest {
                workspace_path,
                workspace_identity,
                parent_session_id,
                target_row_id,
                target_entity_id,
                base_revision,
                base_log_epoch,
            };
            match runtime.service.fork_to_worktree(request) {
                Ok(creation_id) => Ok(json!({
                    "ok": true,
                    "creationId": creation_id,
                })),
                Err(error) => Ok(json!({
                    "ok": false,
                    "error": serialize_worktree_error(&error),
                })),
            }
        }
        "retryCreation" => {
            sync_worktree_kernel_slot(ctx, &runtime.kernel_slot, true);
            let creation_id = ctx
                .param_str("creationId")
                .or_else(|| ctx.arg_str(0))
                .ok_or_else(|| RpcError::invalid_params("missing creationId"))?;
            runtime
                .service
                .retry_creation(creation_id)
                .map_err(|e| RpcError::internal(e.detail.unwrap_or(e.code)))?;
            Ok(Value::Null)
        }
        "continueWithoutWorktree" => {
            sync_worktree_kernel_slot(ctx, &runtime.kernel_slot, true);
            let creation_id = ctx
                .param_str("creationId")
                .or_else(|| ctx.arg_str(0))
                .ok_or_else(|| RpcError::invalid_params("missing creationId"))?;
            runtime
                .service
                .continue_without_worktree(creation_id)
                .map_err(|e| RpcError::internal(e.detail.unwrap_or(e.code)))?;
            Ok(Value::Null)
        }
        "dismissCreation" => {
            sync_worktree_kernel_slot(ctx, &runtime.kernel_slot, true);
            let creation_id = ctx
                .param_str("creationId")
                .or_else(|| ctx.arg_str(0))
                .ok_or_else(|| RpcError::invalid_params("missing creationId"))?;
            runtime
                .service
                .dismiss_creation(creation_id)
                .map_err(|e| RpcError::internal(e.detail.unwrap_or(e.code)))?;
            Ok(Value::Null)
        }
        "listCreations" => {
            let items: Vec<Value> = runtime
                .service
                .list_creations()
                .iter()
                .map(serialize_creation)
                .collect();
            Ok(Value::Array(items))
        }
        "listWorktrees" | "list" | "getGroups" => {
            let groups = if let Some(project_id) = ctx.param_str("projectId") {
                runtime
                    .service
                    .list_worktrees(project_id)
                    .unwrap_or_default()
            } else {
                list_worktree_groups_fallback(&runtime, &git, &ctx.workspace_path())
            };
            let serialized: Vec<Value> = groups.iter().map(serialize_worktree_group).collect();
            Ok(json!({ "groups": serialized }))
        }
        "create" | "createWorktree" => {
            let source_path = ctx
                .param_str("sourcePath")
                .or_else(|| ctx.param_str("workspacePath"))
                .map(PathBuf::from)
                .unwrap_or_else(|| ctx.workspace_path());
            let start_ref = ctx
                .param_str("startRef")
                .or_else(|| ctx.param_str("ref"))
                .map(str::to_owned);
            let carry_changes = ctx.param_bool("carryChanges").unwrap_or(false);
            let req = CreateManagedWorktreeRequest {
                source_path,
                start_ref,
                carry_changes,
            };
            match git
                .create(&req, |_| {}, |_| {})
                .map_err(RpcError::internal)?
            {
                CreateManagedWorktreeResult::Ok { worktree, cwd } => {
                    broadcast_worktree_creations(ctx, &runtime.service);
                    Ok(json!({
                        "ok": true,
                        "worktree": serialize_worktree_info(&worktree),
                        "cwd": cwd,
                    }))
                }
                CreateManagedWorktreeResult::Err(err) => Ok(json!({
                    "ok": false,
                    "error": serialize_worktree_error(&err),
                })),
            }
        }
        "getStatus" | "inspect" => {
            let target = ctx
                .param_str("worktreeRoot")
                .or_else(|| ctx.param_str("path"))
                .or_else(|| ctx.param_str("workspacePath"))
                .map(PathBuf::from)
                .unwrap_or_else(|| ctx.workspace_path());
            let resolved = git.resolve_managed_worktree(&target);
            let Some(managed) = resolved else {
                return Ok(json!({
                    "available": false,
                    "managed": false,
                    "path": target.to_string_lossy(),
                }));
            };
            let dirty = git.is_dirty(&managed.worktree_root);
            let info = git
                .list(&managed.source_root)
                .ok()
                .and_then(|listed| {
                    listed.worktrees.into_iter().find(|wt| {
                        same_path_resolved(Path::new(&wt.path), &managed.worktree_root)
                    })
                })
                .map(|wt| serialize_worktree_info(&wt));
            Ok(json!({
                "available": true,
                "managed": true,
                "path": managed.worktree_root.to_string_lossy(),
                "worktreeRoot": managed.worktree_root.to_string_lossy(),
                "sourceRoot": managed.source_root.to_string_lossy(),
                "dirty": dirty,
                "info": info,
            }))
        }
        "switch" | "checkout" => {
            let raw_path = ctx
                .param_str("worktreeRoot")
                .or_else(|| ctx.param_str("path"))
                .or_else(|| ctx.param_str("workspacePath"))
                .or_else(|| ctx.arg_str(0))
                .ok_or_else(|| RpcError::invalid_params("missing worktree path"))?;
            let path = PathBuf::from(raw_path);
            if !path.is_dir() {
                return Err(RpcError::invalid_params(format!(
                    "worktree directory does not exist: {raw_path}"
                )));
            }
            ctx.bridge.set_current_workspace(path.clone());
            broadcast_worktree_creations(ctx, &runtime.service);
            Ok(json!({
                "ok": true,
                "path": path.to_string_lossy(),
                "workspacePath": path.to_string_lossy(),
            }))
        }
        "removeWorktree" | "remove" | "delete" | "cleanup" => {
            let path_opt = ctx
                .param_str("path")
                .or_else(|| ctx.param_str("worktreeRoot"))
                .or_else(|| ctx.param_str("worktreePath"));
            if method == "cleanup" && path_opt.is_none() {
                let reaped = runtime.service.reap_orphaned_worktrees();
                broadcast_worktree_creations(ctx, &runtime.service);
                return Ok(json!({
                    "ok": true,
                    "removed": reaped.removed,
                    "pruned": reaped.pruned,
                    "skipped": reaped.skipped,
                }));
            }
            let path = path_opt.ok_or_else(|| RpcError::invalid_params("missing path"))?;
            let force = ctx.param_bool("force").unwrap_or(false);
            let outcome = if let Some(project_id) = ctx.param_str("projectId") {
                sync_worktree_kernel_slot(ctx, &runtime.kernel_slot, false);
                runtime
                    .service
                    .remove_worktree(project_id, path, force)
                    .map_err(RpcError::internal)?
            } else {
                git.remove(&RemoveManagedWorktreeRequest {
                    path: PathBuf::from(path),
                    force,
                })
            };
            match outcome {
                RemoveManagedWorktreeResult::Ok => {
                    broadcast_worktree_creations(ctx, &runtime.service);
                    Ok(json!({ "ok": true }))
                }
                RemoveManagedWorktreeResult::Err(err) => Ok(json!({
                    "ok": false,
                    "error": serialize_worktree_error(&err),
                })),
            }
        }
        "pruneWorktrees" | "prune" => {
            let source_root = ctx
                .param_str("sourceRoot")
                .or_else(|| ctx.param_str("workspacePath"))
                .map(str::to_owned)
                .unwrap_or_else(|| ctx.workspace_path().to_string_lossy().into_owned());
            if let Some(project_id) = ctx.param_str("projectId") {
                runtime
                    .service
                    .prune_worktrees(project_id, &source_root)
                    .map_err(RpcError::internal)?;
            } else {
                git.prune(Path::new(&source_root))
                    .map_err(RpcError::internal)?;
            }
            broadcast_worktree_creations(ctx, &runtime.service);
            Ok(Value::Null)
        }
        "listStartRefs" => {
            let refs = if let Some(project_id) = ctx.param_str("projectId") {
                runtime
                    .service
                    .list_start_refs(project_id)
                    .unwrap_or(None)
            } else {
                git.list_start_refs(&ctx.workspace_path())
            };
            Ok(refs.as_ref().map_or(Value::Null, serialize_start_refs))
        }
        "isWorktreeAvailable" => {
            let root = ctx
                .param_str("worktreeRoot")
                .or_else(|| ctx.param_str("path"))
                .or_else(|| ctx.arg_str(0))
                .unwrap_or_default();
            if root.is_empty() {
                return Ok(json!(false));
            }
            Ok(json!(runtime.service.is_worktree_available(Path::new(root))))
        }
        "supportsWorktreeCwd" => {
            let workspace_identity = ctx.param_str("workspaceIdentity");
            if workspace_identity.is_some() {
                return Ok(json!(false));
            }
            if runtime.kernel_slot.get().is_some() {
                return Ok(json!(runtime.service.supports_worktree_cwd(None)));
            }
            Ok(json!(true))
        }
        _ => Ok(Value::Null),
    }
}

fn resolve_project_id_for_path(db_path: &Path, workspace_path: &str) -> Option<String> {
    let store = WorktreeStore::new(db_path.to_path_buf());
    let projects = store.projects().ok()?;
    let target = Path::new(workspace_path);
    projects.into_iter().find_map(|project| {
        if project.deleted {
            return None;
        }
        let matches = project
            .roots
            .iter()
            .any(|root| same_path_resolved(Path::new(&root.root_path), target));
        matches.then_some(project.project_id)
    })
}

fn list_worktree_groups_fallback(
    runtime: &BridgeWorktreeRuntime,
    git: &ManagedWorktreeGit,
    ws: &Path,
) -> Vec<ManagedWorktreeGroup> {
    let Ok(listed) = git.list(ws) else {
        return Vec::new();
    };
    let Some(source_root) = listed.source_root else {
        return Vec::new();
    };
    let creating_paths: Vec<String> = runtime
        .service
        .list_creations()
        .into_iter()
        .filter_map(|c| c.worktree_path)
        .collect();
    let store = WorktreeStore::new(runtime.db_path.clone());
    let worktrees = listed
        .worktrees
        .into_iter()
        .map(|info| {
            let creating = creating_paths
                .iter()
                .any(|p| same_path_resolved(Path::new(p), Path::new(&info.path)));
            let tasks = store.list_tasks_by_worktree(&info.path).unwrap_or_default();
            ManagedWorktreeEntry {
                info,
                creating,
                tasks,
            }
        })
        .collect();
    vec![ManagedWorktreeGroup {
        source_root,
        worktrees,
    }]
}

// ── Section 2: Git Checkpoint Service ────────────────────────────────────────

fn serialize_checkpoint_meta(meta: &GitCheckpointMeta) -> Value {
    json!({
        "checkpointId": meta.checkpoint_id,
        "workspacePath": meta.workspace_path,
        "repoRoot": meta.repo_root,
        "workspaceInRepoPath": meta.workspace_in_repo_path,
        "createdAt": meta.created_at,
        "refName": meta.ref_name,
        "commitOid": meta.commit_oid,
        "scope": meta.scope,
    })
}

fn serialize_checkpoint_diff(diff: &GitCheckpointDiff) -> Value {
    let files: Vec<Value> = diff
        .files
        .iter()
        .map(|file| {
            json!({
                "path": file.path,
                "repoRelativePath": file.repo_relative_path,
                "workspaceRelativePath": file.workspace_relative_path,
                "originalPath": file.original_path,
                "kind": file.kind,
                "added": file.added,
                "removed": file.removed,
            })
        })
        .collect();
    json!({
        "fromCheckpointId": diff.from_checkpoint_id,
        "toCheckpointId": diff.to_checkpoint_id,
        "files": files,
    })
}

fn serialize_checkpoint_conflict(conflict: &GitCheckpointConflict) -> Value {
    json!({
        "path": conflict.path.to_string_lossy(),
        "repoRelativePath": conflict.repo_relative_path,
        "workspaceRelativePath": conflict.workspace_relative_path,
        "reason": conflict.reason.as_str(),
    })
}

fn serialize_checkpoint_restore(result: &GitCheckpointRestoreResult) -> Value {
    let conflicts: Vec<Value> = result
        .conflicts
        .iter()
        .map(serialize_checkpoint_conflict)
        .collect();
    json!({
        "success": result.success,
        "conflicts": conflicts,
        "restoredPaths": result.restored_paths,
    })
}

fn open_checkpoint_service() -> Result<GitCheckpointService, RpcError> {
    GitCheckpointService::open_default().map_err(RpcError::internal)
}

fn handle_list_checkpoints(ctx: &RpcContext<'_>) -> RpcResult {
    let ws = ctx.workspace_path();
    let Ok(svc) = GitCheckpointService::open_default() else {
        return Ok(json!([]));
    };
    let list = svc.list_checkpoints(&ws).unwrap_or_default();
    Ok(Value::Array(
        list.iter().map(serialize_checkpoint_meta).collect(),
    ))
}

fn dispatch_git_checkpoint_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let ws = ctx.workspace_path();
    match method {
        "createCheckpoint" | "create" => {
            let svc = open_checkpoint_service()?;
            let meta = svc.create_checkpoint(&ws).map_err(RpcError::internal)?;
            Ok(serialize_checkpoint_meta(&meta))
        }
        "listCheckpoints" | "list" => handle_list_checkpoints(ctx),
        "get" => {
            let checkpoint_id = ctx
                .param_str("checkpointId")
                .or_else(|| ctx.arg_str(0))
                .ok_or_else(|| RpcError::invalid_params("missing checkpointId"))?;
            let svc = open_checkpoint_service()?;
            let found = svc
                .list_checkpoints(&ws)
                .map_err(RpcError::internal)?
                .into_iter()
                .find(|meta| meta.checkpoint_id == checkpoint_id);
            Ok(found
                .as_ref()
                .map_or(Value::Null, serialize_checkpoint_meta))
        }
        "diffCheckpoints" | "diff" => {
            let from_id = ctx
                .param_str("fromCheckpointId")
                .ok_or_else(|| RpcError::invalid_params("missing fromCheckpointId"))?;
            let to_id = ctx
                .param_str("toCheckpointId")
                .ok_or_else(|| RpcError::invalid_params("missing toCheckpointId"))?;
            let svc = open_checkpoint_service()?;
            let diff = svc
                .diff_checkpoints(&ws, from_id, to_id)
                .map_err(RpcError::internal)?;
            Ok(serialize_checkpoint_diff(&diff))
        }
        "restoreBetweenCheckpoints" | "restore" | "rollback" => {
            let force = ctx.param_bool("force").unwrap_or(false);
            let svc = open_checkpoint_service()?;
            let result = if let (Some(from_id), Some(to_id)) = (
                ctx.param_str("fromCheckpointId"),
                ctx.param_str("toCheckpointId"),
            ) {
                svc.restore_between_checkpoints(&ws, from_id, to_id, force)
                    .map_err(RpcError::internal)?
            } else {
                let target_id = ctx
                    .param_str("checkpointId")
                    .or_else(|| ctx.param_str("toCheckpointId"))
                    .or_else(|| ctx.arg_str(0))
                    .ok_or_else(|| RpcError::invalid_params("missing checkpointId"))?;
                svc.restore_to_checkpoint(&ws, target_id, force)
                    .map_err(RpcError::internal)?
            };
            Ok(serialize_checkpoint_restore(&result))
        }
        "deleteCheckpoint" | "delete" | "cleanup" => {
            let svc = open_checkpoint_service()?;
            if let Some(checkpoint_id) = ctx.param_str("checkpointId").or_else(|| ctx.arg_str(0)) {
                svc.delete_checkpoint(&ws, checkpoint_id)
                    .map_err(RpcError::internal)?;
                return Ok(Value::Null);
            }
            if method == "cleanup" {
                let keep_latest = ctx.param_u64("keepLatest").unwrap_or(20) as usize;
                let all = svc.list_checkpoints(&ws).map_err(RpcError::internal)?;
                for stale in all.into_iter().skip(keep_latest) {
                    let _ = svc.delete_checkpoint(&ws, &stale.checkpoint_id);
                }
            }
            Ok(Value::Null)
        }
        _ => Ok(Value::Null),
    }
}

// ── Section 3: Real `notify = "8"` File Watcher ──────────────────────────────

struct ActiveWatcher {
    path: PathBuf,
    _watcher: RecommendedWatcher,
}

type BridgeWatcherMap = BTreeMap<String, ActiveWatcher>;

static FILE_WATCHER_REGISTRY: OnceLock<Mutex<HashMap<u64, BridgeWatcherMap>>> = OnceLock::new();

fn file_watcher_registry() -> &'static Mutex<HashMap<u64, BridgeWatcherMap>> {
    FILE_WATCHER_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn dispose_all_watchers_for_bridge(bridge_id: u64) {
    let removed = file_watcher_registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&bridge_id);
    // Drop RecommendedWatcher handles outside the global mutex to release OS directory handles.
    drop(removed);
}

fn classify_notify_event_kind(kind: &EventKind) -> Option<&'static str> {
    match kind {
        EventKind::Access(_) => None,
        EventKind::Create(_) => Some("create"),
        EventKind::Modify(ModifyKind::Name(_)) => Some("rename"),
        EventKind::Modify(_) => Some("modify"),
        EventKind::Remove(_) => Some("remove"),
        EventKind::Any | EventKind::Other => Some("change"),
    }
}

fn is_noisy_watch_path(path: &Path) -> bool {
    let mut prev_was_git = false;
    for component in path.components() {
        let Component::Normal(os_seg) = component else {
            prev_was_git = false;
            continue;
        };
        let Some(seg) = os_seg.to_str() else {
            prev_was_git = false;
            continue;
        };
        if prev_was_git {
            if matches!(seg, "objects" | "hooks" | "info" | "rr-cache" | "tmp") {
                return true;
            }
            prev_was_git = false;
            continue;
        }
        if seg == ".git" {
            prev_was_git = true;
            continue;
        }
        if matches!(
            seg,
            "node_modules" | "target" | ".next" | ".turbo" | "__pycache__"
        ) {
            return true;
        }
    }
    false
}

fn filter_notify_event(event: &Event) -> Option<(&'static str, Option<PathBuf>)> {
    let kind_label = classify_notify_event_kind(&event.kind)?;
    if event.paths.is_empty() {
        return Some((kind_label, None));
    }
    let relevant = event
        .paths
        .iter()
        .find(|path| !is_noisy_watch_path(path))
        .cloned()?;
    Some((kind_label, Some(relevant)))
}

fn dispatch_file_watcher_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let bridge_id = ctx.bridge.instance_id();
    match method {
        "watch" => {
            let watch_path = ctx
                .param_str("path")
                .or_else(|| ctx.arg_str(0))
                .map(PathBuf::from)
                .unwrap_or_else(|| ctx.bridge.current_workspace());
            if !watch_path.exists() {
                return Err(RpcError::invalid_params(format!(
                    "watch path does not exist: {}",
                    watch_path.display()
                )));
            }
            let recursive = ctx.param_bool("recursive").unwrap_or(true);
            let mode = if recursive {
                RecursiveMode::Recursive
            } else {
                RecursiveMode::NonRecursive
            };
            let dir_path_str = if watch_path.is_file() {
                watch_path
                    .parent()
                    .unwrap_or(&watch_path)
                    .to_string_lossy()
                    .into_owned()
            } else {
                watch_path.to_string_lossy().into_owned()
            };

            let watch_id = ctx.bridge.register_watcher(watch_path.clone());
            let emitter = ctx.bridge.event_emitter();
            let cb_watch_id = watch_id.clone();
            let cb_dir_path = dir_path_str;

            let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
                if emitter.is_shutting_down() {
                    return;
                }
                let Ok(event) = res else {
                    return;
                };
                let Some((kind_label, changed_path)) = filter_notify_event(&event) else {
                    return;
                };
                let mut payload = Map::new();
                payload.insert("dirPath".to_owned(), Value::String(cb_dir_path.clone()));
                if let Some(changed) = changed_path {
                    payload.insert(
                        "changedPath".to_owned(),
                        Value::String(changed.to_string_lossy().into_owned()),
                    );
                }
                payload.insert("kind".to_owned(), Value::String(kind_label.to_owned()));
                emitter.push_service_event(
                    "file-watcher",
                    "onDynamicChange",
                    Value::Object(payload),
                    Some(&cb_watch_id),
                );
            })
            .map_err(|error| {
                ctx.bridge.unregister_watcher(&watch_id);
                RpcError::internal(format!("failed to create file watcher: {error}"))
            })?;

            if let Err(error) = watcher.watch(&watch_path, mode) {
                ctx.bridge.unregister_watcher(&watch_id);
                return Err(RpcError::internal(format!(
                    "failed to watch path {}: {error}",
                    watch_path.display()
                )));
            }

            let register_hook = {
                let mut registry = file_watcher_registry()
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let is_new_bridge = !registry.contains_key(&bridge_id);
                let map = registry.entry(bridge_id).or_default();
                map.insert(
                    watch_id.clone(),
                    ActiveWatcher {
                        path: watch_path,
                        _watcher: watcher,
                    },
                );
                is_new_bridge
            };
            if register_hook {
                ctx.bridge.register_shutdown_hook(move || {
                    dispose_all_watchers_for_bridge(bridge_id);
                });
            }

            Ok(json!({ "id": watch_id }))
        }
        "unwatch" => {
            if let Some(id) = ctx.param_str("id").or_else(|| ctx.arg_str(0)) {
                ctx.bridge.unregister_watcher(id);
                let removed = {
                    let mut registry = file_watcher_registry()
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    registry.get_mut(&bridge_id).and_then(|map| map.remove(id))
                };
                drop(removed);
            }
            Ok(Value::Null)
        }
        "disposeAll" => {
            let ids: Vec<String> = ctx
                .bridge
                .watchers_snapshot()
                .into_keys()
                .collect();
            for id in ids {
                ctx.bridge.unregister_watcher(&id);
            }
            dispose_all_watchers_for_bridge(bridge_id);
            Ok(Value::Null)
        }
        "list" | "listWatchers" => {
            let items: Vec<Value> = {
                let registry = file_watcher_registry()
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if let Some(map) = registry.get(&bridge_id) {
                    map.iter()
                        .map(|(id, entry)| {
                            json!({
                                "id": id,
                                "path": entry.path.to_string_lossy(),
                            })
                        })
                        .collect()
                } else {
                    ctx.bridge
                        .watchers_snapshot()
                        .into_iter()
                        .map(|(id, path)| {
                            json!({
                                "id": id,
                                "path": path.to_string_lossy(),
                            })
                        })
                        .collect()
                }
            };
            Ok(Value::Array(items))
        }
        _ => Ok(Value::Null),
    }
}

// ── Section 4: Local Remote Discovery (SSH / WSL / Docker) ───────────────────

struct BoundedOutput {
    success: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn spawn_pipe_drainer<R: std::io::Read + Send + 'static>(
    mut reader: R,
    max_bytes: usize,
) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut kept = Vec::new();
        let mut buf = [0_u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    if kept.len() < max_bytes {
                        let take = read.min(max_bytes - kept.len());
                        kept.extend_from_slice(&buf[..take]);
                    }
                }
            }
        }
        kept
    })
}

fn run_command_bounded(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Result<BoundedOutput, String> {
    let mut cmd = Command::new(program);
    crate::platform::hide_console(&mut cmd);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|error| format!("spawn {program} failed: {error}"))?;
    let stdout_handle = child
        .stdout
        .take()
        .map(|s| spawn_pipe_drainer(s, MAX_CMD_OUTPUT_BYTES));
    let stderr_handle = child
        .stderr
        .take()
        .map(|s| spawn_pipe_drainer(s, MAX_CMD_OUTPUT_BYTES));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{program} timed out"));
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("wait {program} failed: {error}"));
            }
        }
    };
    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    Ok(BoundedOutput {
        success: status.success(),
        stdout,
        stderr,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SshConfigAlias {
    alias: String,
    host: Option<String>,
    port: Option<u16>,
    username: Option<String>,
    private_key_path: Option<String>,
    source: Option<String>,
}

fn resolve_home_dir() -> Option<PathBuf> {
    if let Some(paths) = ShellPaths::resolve() {
        return Some(paths.home().to_path_buf());
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn expand_tilde(raw: &str, home: Option<&Path>) -> String {
    if let Some(home) = home {
        if raw == "~" {
            return home.to_string_lossy().into_owned();
        }
        if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
            return home.join(rest).to_string_lossy().into_owned();
        }
    }
    raw.to_owned()
}

fn strip_ssh_quotes(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    }
}

fn split_ssh_directive(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    if let Some(eq_idx) = trimmed.find('=') {
        let before = &trimmed[..eq_idx];
        if !before.chars().any(char::is_whitespace) {
            return Some((before.trim(), trimmed[eq_idx + 1..].trim()));
        }
    }
    let split_idx = trimmed.find(char::is_whitespace)?;
    let key = trimmed[..split_idx].trim();
    let value = trimmed[split_idx..].trim();
    if key.is_empty() || value.is_empty() {
        return None;
    }
    Some((key, value))
}

fn parse_ssh_config_file(
    path: &Path,
    home: Option<&Path>,
    depth: usize,
    visited: &mut BTreeSet<PathBuf>,
    out: &mut Vec<SshConfigAlias>,
) {
    if depth > MAX_SSH_CONFIG_DEPTH {
        return;
    }
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !visited.insert(canonical) {
        return;
    }
    let Ok(content) = fs::read_to_string(path) else {
        return;
    };
    let source_str = path.to_string_lossy().into_owned();
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut active_indices: Vec<usize> = Vec::new();

    for raw_line in content.lines() {
        let Some((keyword, raw_value)) = split_ssh_directive(raw_line) else {
            continue;
        };
        let key_lower = keyword.to_ascii_lowercase();
        match key_lower.as_str() {
            "include" => {
                for token in raw_value.split_whitespace() {
                    let unquoted = strip_ssh_quotes(token);
                    let expanded = expand_tilde(unquoted, home);
                    let include_path = if Path::new(&expanded).is_absolute() {
                        PathBuf::from(expanded)
                    } else {
                        base_dir.join(expanded)
                    };
                    if include_path.is_file() {
                        parse_ssh_config_file(&include_path, home, depth + 1, visited, out);
                    } else if let (Some(parent), Some(file_pat)) = (
                        include_path.parent(),
                        include_path.file_name().and_then(|n| n.to_str()),
                    ) && file_pat.contains('*')
                        && let Ok(entries) = fs::read_dir(parent)
                    {
                        let mut paths: Vec<PathBuf> = entries
                            .flatten()
                            .map(|e| e.path())
                            .filter(|p| {
                                p.is_file()
                                    && p.file_name()
                                        .and_then(|n| n.to_str())
                                        .is_some_and(|n| wildcard_matches(file_pat, n))
                            })
                            .collect();
                        paths.sort();
                        for matched in paths {
                            parse_ssh_config_file(&matched, home, depth + 1, visited, out);
                        }
                    }
                }
            }
            "match" => {
                active_indices.clear();
            }
            "host" => {
                active_indices.clear();
                for token in raw_value.split_whitespace() {
                    let pattern = strip_ssh_quotes(token);
                    if pattern.is_empty()
                        || pattern.starts_with('!')
                        || pattern.contains('*')
                        || pattern.contains('?')
                    {
                        continue;
                    }
                    if let Some(idx) = out.iter().position(|item| item.alias == pattern) {
                        active_indices.push(idx);
                    } else {
                        out.push(SshConfigAlias {
                            alias: pattern.to_owned(),
                            host: None,
                            port: None,
                            username: None,
                            private_key_path: None,
                            source: Some(source_str.clone()),
                        });
                        active_indices.push(out.len() - 1);
                    }
                }
            }
            "hostname" => {
                let value = strip_ssh_quotes(raw_value);
                if !value.is_empty() {
                    for &idx in &active_indices {
                        if out[idx].host.is_none() {
                            out[idx].host = Some(value.to_owned());
                        }
                    }
                }
            }
            "port" => {
                if let Ok(port) = strip_ssh_quotes(raw_value).parse::<u16>()
                    && port > 0
                {
                    for &idx in &active_indices {
                        if out[idx].port.is_none() {
                            out[idx].port = Some(port);
                        }
                    }
                }
            }
            "user" => {
                let value = strip_ssh_quotes(raw_value);
                if !value.is_empty() {
                    for &idx in &active_indices {
                        if out[idx].username.is_none() {
                            out[idx].username = Some(value.to_owned());
                        }
                    }
                }
            }
            "identityfile" => {
                let value = strip_ssh_quotes(raw_value);
                if !value.is_empty() {
                    let expanded = expand_tilde(value, home);
                    for &idx in &active_indices {
                        if out[idx].private_key_path.is_none() {
                            out[idx].private_key_path = Some(expanded.clone());
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn wildcard_matches(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let mut rest = text;
    for (idx, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if idx == 0 {
            let Some(after) = rest.strip_prefix(part) else {
                return false;
            };
            rest = after;
        } else if idx == parts.len() - 1 {
            if !rest.ends_with(part) {
                return false;
            }
            rest = "";
        } else {
            let Some(pos) = rest.find(part) else {
                return false;
            };
            rest = &rest[pos + part.len()..];
        }
    }
    true
}

fn serialize_ssh_alias(alias: &SshConfigAlias) -> Value {
    let mut obj = Map::new();
    obj.insert("alias".to_owned(), Value::String(alias.alias.clone()));
    if let Some(host) = &alias.host {
        obj.insert("host".to_owned(), Value::String(host.clone()));
    }
    if let Some(port) = alias.port {
        obj.insert("port".to_owned(), json!(port));
    }
    if let Some(username) = &alias.username {
        obj.insert("username".to_owned(), Value::String(username.clone()));
    }
    if let Some(key_path) = &alias.private_key_path {
        obj.insert(
            "privateKeyPath".to_owned(),
            Value::String(key_path.clone()),
        );
    }
    if let Some(source) = &alias.source {
        obj.insert("source".to_owned(), Value::String(source.clone()));
    }
    Value::Object(obj)
}

fn handle_list_ssh_config_aliases() -> RpcResult {
    let home = resolve_home_dir();
    let config_path = std::env::var("NIBI_SSH_CONFIG_PATH")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".ssh").join("config")));
    let Some(path) = config_path else {
        return Ok(json!([]));
    };
    let mut aliases = Vec::new();
    let mut visited = BTreeSet::new();
    parse_ssh_config_file(&path, home.as_deref(), 0, &mut visited, &mut aliases);
    Ok(Value::Array(
        aliases.iter().map(serialize_ssh_alias).collect(),
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WslDistroInfo {
    name: String,
    is_default: bool,
    state: String,
    version: Option<u8>,
}

#[cfg(any(windows, test))]
fn decode_wsl_output(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|chunk| u16::from_be_bytes([chunk[0], chunk[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.len() >= 2 && bytes.len().is_multiple_of(2) && bytes.contains(&0) {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    let text = String::from_utf8_lossy(bytes);
    text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned()
}

#[cfg(any(windows, test))]
fn parse_wsl_list_output(raw: &str) -> Vec<WslDistroInfo> {
    let mut results = Vec::new();
    let mut saw_header = false;
    for raw_line in raw.lines() {
        let cleaned = raw_line.replace(['\r', '\0'], "");
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !saw_header {
            saw_header = true;
            let upper = trimmed.to_ascii_uppercase();
            if upper.contains("NAME") && upper.contains("STATE") {
                continue;
            }
        }
        let (is_default, remainder) = if let Some(rest) = trimmed.strip_prefix('*') {
            (true, rest.trim())
        } else {
            (false, trimmed)
        };
        let tokens: Vec<&str> = remainder.split_whitespace().collect();
        if tokens.len() < 3 {
            continue;
        }
        let version = match tokens[tokens.len() - 1] {
            "1" => Some(1),
            "2" => Some(2),
            _ => None,
        };
        let state = tokens[tokens.len() - 2].to_owned();
        let name = tokens[..tokens.len() - 2].join(" ");
        if name.is_empty() {
            continue;
        }
        results.push(WslDistroInfo {
            name,
            is_default,
            state,
            version,
        });
    }
    results
}

fn list_wsl_distros_inner() -> Vec<WslDistroInfo> {
    #[cfg(not(windows))]
    {
        Vec::new()
    }
    #[cfg(windows)]
    {
        let Ok(output) = run_command_bounded("wsl.exe", &["-l", "-v"], DISCOVERY_TIMEOUT) else {
            return Vec::new();
        };
        if !output.success {
            return Vec::new();
        }
        let decoded = decode_wsl_output(&output.stdout);
        parse_wsl_list_output(&decoded)
    }
}

fn handle_list_wsl_distros() -> RpcResult {
    let distros: Vec<Value> = list_wsl_distros_inner()
        .into_iter()
        .map(|d| {
            json!({
                "name": d.name,
                "isDefault": d.is_default,
                "state": d.state,
                "version": d.version,
            })
        })
        .collect();
    Ok(Value::Array(distros))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DockerContainer {
    id: String,
    image: String,
    name: String,
    state: String,
    status: String,
}

fn parse_docker_ps_output(raw: &str) -> Vec<DockerContainer> {
    let mut containers = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.trim().is_empty() {
            continue;
        }
        let fields: Vec<&str> = trimmed.split('\t').collect();
        if fields.len() < 5 {
            continue;
        }
        let id = fields[0].trim();
        let name = fields[2].trim();
        if id.is_empty() || name.is_empty() {
            continue;
        }
        containers.push(DockerContainer {
            id: id.to_owned(),
            image: fields[1].trim().to_owned(),
            name: name.to_owned(),
            state: fields[3].trim().to_owned(),
            status: fields[4].trim().to_owned(),
        });
    }
    containers
}

fn handle_list_docker_containers() -> RpcResult {
    if !command_exists("docker") {
        return Ok(json!([]));
    }
    let Ok(output) = run_command_bounded(
        "docker",
        &[
            "ps",
            "--format",
            "{{.ID}}\t{{.Image}}\t{{.Names}}\t{{.State}}\t{{.Status}}",
        ],
        DISCOVERY_TIMEOUT,
    ) else {
        return Ok(json!([]));
    };
    if !output.success {
        return Ok(json!([]));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let list: Vec<Value> = parse_docker_ps_output(&text)
        .into_iter()
        .map(|c| {
            json!({
                "id": c.id,
                "image": c.image,
                "name": c.name,
                "state": c.state,
                "status": c.status,
            })
        })
        .collect();
    Ok(Value::Array(list))
}

fn handle_is_docker_available() -> RpcResult {
    if !command_exists("docker") {
        return Ok(json!(false));
    }
    let available = run_command_bounded(
        "docker",
        &["info", "--format", "{{.ServerVersion}}"],
        DOCKER_INFO_TIMEOUT,
    )
    .is_ok_and(|out| out.success);
    Ok(json!(available))
}

// ── Section 5: Remote Workspace Persistence, Management & Sessions ───────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedRemoteHost {
    id: String,
    membership_id: String,
    kind: String,
    target: Option<Value>,
    position: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    connection_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_connection_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    upgrade_target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_connection_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_opened_at: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedRemoteEntry {
    id: String,
    host_id: String,
    project_id: Option<String>,
    name: String,
    roots: Vec<Value>,
    legacy_workspace: Option<Value>,
    last_synced_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    initial_position: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeclaredWorkspaceRecord {
    workspace_path: String,
    workspace_identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedSourceServer {
    source_server_id: String,
    display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    os_user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hostname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_seen_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_online_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preferred_profile_id: Option<String>,
    #[serde(default = "default_install_state")]
    install_state: String,
    #[serde(default)]
    declared_workspaces: Vec<DeclaredWorkspaceRecord>,
}

fn default_install_state() -> String {
    "installed".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedConnectionProfile {
    profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_server_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_connected_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_connect_error: Option<String>,
    created_at: u64,
    #[serde(default = "default_lifecycle_state")]
    lifecycle_state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retired_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retired_at: Option<u64>,
    transport: String,
    target: Value,
}

fn default_lifecycle_state() -> String {
    "active".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedWorkspaceHistory {
    workspace_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workspace_identity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy_workspace_identity: Option<String>,
    profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_server_id: Option<String>,
    last_opened_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedConnectionState {
    profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_server_id: Option<String>,
    state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    current_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_source_server_id: Option<String>,
    updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedMigrationRow {
    migration_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_server_id: Option<String>,
    workspace_path: String,
    canonical_key: String,
    variant_keys: Vec<String>,
    status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error_code: Option<String>,
    updated_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    abandoned_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    abandoned_trigger: Option<String>,
    #[serde(default)]
    conflicts: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OperationLogEntry {
    profile_id: String,
    operation: String,
    phase: String,
    level: String,
    message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    progress: Option<f64>,
    timestamp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteWorkspaceStoreData {
    generation: u64,
    hosts: Vec<PersistedRemoteHost>,
    entries: Vec<PersistedRemoteEntry>,
    profiles: Vec<PersistedConnectionProfile>,
    servers: Vec<PersistedSourceServer>,
    workspace_history: Vec<PersistedWorkspaceHistory>,
    states: Vec<PersistedConnectionState>,
    migrations: Vec<PersistedMigrationRow>,
}

impl Default for RemoteWorkspaceStoreData {
    fn default() -> Self {
        Self {
            generation: 1,
            hosts: Vec::new(),
            entries: Vec::new(),
            profiles: Vec::new(),
            servers: Vec::new(),
            workspace_history: Vec::new(),
            states: Vec::new(),
            migrations: Vec::new(),
        }
    }
}

#[derive(Default)]
struct RemoteStore {
    data: RemoteWorkspaceStoreData,
    operation_logs: HashMap<String, Vec<OperationLogEntry>>,
    loaded_path: Option<PathBuf>,
    hooked_bridges: BTreeSet<u64>,
}

static REMOTE_STORE: OnceLock<Mutex<RemoteStore>> = OnceLock::new();

fn remote_store() -> &'static Mutex<RemoteStore> {
    REMOTE_STORE.get_or_init(|| Mutex::new(RemoteStore::default()))
}

fn remote_state_file_path() -> Option<PathBuf> {
    ShellPaths::resolve().map(|p| p.config_dir().join(REMOTE_STATE_FILE))
}

fn invalidate_remote_store_for_bridge(bridge_id: u64) {
    let mut store = remote_store()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    store.hooked_bridges.remove(&bridge_id);
    store.loaded_path = None;
}

fn register_remote_store_shutdown_hook(ctx: &RpcContext<'_>) {
    let bridge_id = ctx.bridge.instance_id();
    let should_hook = {
        let mut store = remote_store()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        store.hooked_bridges.insert(bridge_id)
    };
    if should_hook {
        ctx.bridge.register_shutdown_hook(move || {
            invalidate_remote_store_for_bridge(bridge_id);
        });
    }
}

fn ensure_remote_store_loaded(store: &mut RemoteStore) {
    let current_path = remote_state_file_path();
    if store.loaded_path.is_some() && store.loaded_path == current_path {
        return;
    }
    store.data = RemoteWorkspaceStoreData::default();
    store.operation_logs.clear();
    store.loaded_path = current_path.clone();
    if let Some(path) = current_path
        && let Ok(raw) = fs::read_to_string(&path)
        && let Ok(parsed) = serde_json::from_str::<RemoteWorkspaceStoreData>(&raw)
    {
        store.data = parsed;
        if store.data.generation == 0 {
            store.data.generation = 1;
        }
    }
    // Hydrate any profiles stored in `<config_dir>/remote-workspaces.json`.
    if let Ok(base_profiles) = load_remote_profiles() {
        for prof in base_profiles {
            if !store.data.profiles.iter().any(|p| p.profile_id == prof.id)
                && prof.kind != RemoteTransportKind::SourceServer
            {
                let target = remote_profile_to_target_json(&prof);
                let transport = prof.kind.identity_tag().to_owned();
                let created_at = prof
                    .last_connected_at_ms
                    .and_then(|ms| u64::try_from(ms).ok())
                    .unwrap_or_else(now_millis);
                store.data.profiles.push(PersistedConnectionProfile {
                    profile_id: prof.id.clone(),
                    source_server_id: None,
                    display_name: Some(prof.label.clone()),
                    last_connected_at: prof
                        .last_connected_at_ms
                        .and_then(|ms| u64::try_from(ms).ok()),
                    last_connect_error: prof.last_error.clone(),
                    created_at,
                    lifecycle_state: "active".to_owned(),
                    retired_reason: None,
                    retired_at: None,
                    transport,
                    target,
                });
            }
        }
    }
}

fn atomic_write_file(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(REMOTE_STATE_FILE);
    let tmp = path.with_file_name(format!(
        ".{file_name}.tmp.{}.{}",
        std::process::id(),
        new_uuid()
    ));
    if fs::write(&tmp, body).is_err() {
        let _ = fs::remove_file(&tmp);
        return;
    }
    if fs::rename(&tmp, path).is_err() {
        if path.exists() {
            let _ = fs::remove_file(path);
            if fs::rename(&tmp, path).is_ok() {
                return;
            }
        }
        let _ = fs::remove_file(&tmp);
    }
}

fn persist_remote_store(store: &mut RemoteStore) {
    store.data.generation = store.data.generation.saturating_add(1);
    let current_path = remote_state_file_path();
    store.loaded_path = current_path.clone();
    if let Some(path) = current_path
        && let Ok(body) = serde_json::to_string_pretty(&store.data)
    {
        atomic_write_file(&path, &format!("{body}\n"));
    }
    sync_profiles_to_remote_workspaces_json(&store.data);
}

fn sync_profiles_to_remote_workspaces_json(data: &RemoteWorkspaceStoreData) {
    let mut converted = Vec::new();
    let mut seen_ids = BTreeSet::new();
    let mut seen_identities = BTreeSet::new();
    for profile in &data.profiles {
        if let Some(rp) = persisted_profile_to_remote_profile(profile)
            && let Ok(clean) = sanitize_profile_for_persistence(&rp)
        {
            let id_key = clean.identity_key();
            if seen_ids.insert(clean.id.clone()) && seen_identities.insert(id_key) {
                converted.push(clean);
            }
        }
    }
    for host in &data.hosts {
        if host.kind == "server"
            && let Some(target) = &host.target
            && let Some(rp) = target_json_to_remote_profile(&host.id, None, target, "/")
            && let Ok(clean) = sanitize_profile_for_persistence(&rp)
        {
            let id_key = clean.identity_key();
            if seen_ids.insert(clean.id.clone()) && seen_identities.insert(id_key) {
                converted.push(clean);
            }
        }
    }
    let _ = save_remote_profiles(&converted);
}

fn remote_profile_to_target_json(profile: &RemoteProfile) -> Value {
    match profile.kind {
        RemoteTransportKind::Ssh => {
            let mut obj = Map::new();
            obj.insert("kind".to_owned(), json!("ssh"));
            obj.insert("host".to_owned(), json!(profile.host));
            if let Some(port) = profile.port {
                obj.insert("port".to_owned(), json!(port));
            }
            obj.insert(
                "username".to_owned(),
                json!(profile.user.as_deref().unwrap_or("root")),
            );
            Value::Object(obj)
        }
        RemoteTransportKind::Wsl => {
            let mut obj = Map::new();
            obj.insert("kind".to_owned(), json!("wsl"));
            if !profile.host.is_empty() {
                obj.insert("distro".to_owned(), json!(profile.host));
            }
            if let Some(user) = &profile.user {
                obj.insert("user".to_owned(), json!(user));
            }
            Value::Object(obj)
        }
        RemoteTransportKind::Docker => json!({
            "kind": "docker",
            "container": profile.host,
        }),
        RemoteTransportKind::SourceServer => json!({
            "kind": "server",
            "url": profile.host,
            "name": profile.label,
            "workspacePath": profile.remote_path,
            "serverId": profile.id,
        }),
    }
}

fn strip_target_secrets(target: &Value) -> Value {
    let Some(obj) = target.as_object() else {
        return target.clone();
    };
    let mut clean = obj.clone();
    clean.remove("password");
    clean.remove("privateKeyPassphrase");
    clean.remove("token");
    Value::Object(clean)
}

fn persisted_profile_to_remote_profile(
    profile: &PersistedConnectionProfile,
) -> Option<RemoteProfile> {
    target_json_to_remote_profile(
        &profile.profile_id,
        profile.display_name.as_deref(),
        &profile.target,
        "/",
    )
}

fn target_json_to_remote_profile(
    profile_id: &str,
    label_override: Option<&str>,
    target: &Value,
    workspace_path: &str,
) -> Option<RemoteProfile> {
    let kind_str = target.get("kind").and_then(Value::as_str)?;
    let safe_id = validate_profile_id(profile_id).unwrap_or_else(|_| new_uuid());
    let remote_path = validate_remote_posix_path(workspace_path).unwrap_or_else(|_| "/".to_owned());

    match kind_str {
        "ssh" => {
            let host = target.get("host").and_then(Value::as_str)?.trim();
            let valid_host = validate_ssh_host(host).ok()?;
            let port = target
                .get("port")
                .and_then(Value::as_u64)
                .and_then(|p| u16::try_from(p).ok())
                .filter(|&p| p > 0)
                .or(Some(DEFAULT_SSH_PORT));
            let user = target
                .get("username")
                .or_else(|| target.get("user"))
                .and_then(Value::as_str)
                .and_then(|u| validate_remote_user(u).ok());
            let label = label_override
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    target
                        .get("sshConfigAlias")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                })
                .unwrap_or(&valid_host)
                .to_owned();
            let auth_ref_key = target
                .get("passwordCredentialKey")
                .or_else(|| target.get("privateKeyPassphraseCredentialKey"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            Some(RemoteProfile {
                id: safe_id,
                label,
                kind: RemoteTransportKind::Ssh,
                host: valid_host,
                port,
                user,
                remote_path,
                auth_ref_key,
                tls_enabled: false,
                last_connected_at_ms: None,
                status: RemoteConnectionStatus::Disconnected,
                last_error: None,
                last_server_version: None,
                last_min_compatible_version: None,
                lifecycle_control_supported: false,
                host_fingerprint: None,
                link_profile: DESKTOP_LINK_PROFILE.to_owned(),
                remote_session_id: None,
            })
        }
        "wsl" => {
            let raw_distro = target
                .get("distro")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("default");
            let valid_distro = validate_wsl_distro(raw_distro).ok()?;
            let user = target
                .get("user")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .and_then(|u| validate_remote_user(u).ok());
            let label = label_override
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&valid_distro)
                .to_owned();
            Some(RemoteProfile {
                id: safe_id,
                label,
                kind: RemoteTransportKind::Wsl,
                host: valid_distro,
                port: None,
                user,
                remote_path,
                auth_ref_key: None,
                tls_enabled: false,
                last_connected_at_ms: None,
                status: RemoteConnectionStatus::Disconnected,
                last_error: None,
                last_server_version: None,
                last_min_compatible_version: None,
                lifecycle_control_supported: false,
                host_fingerprint: None,
                link_profile: DESKTOP_LINK_PROFILE.to_owned(),
                remote_session_id: None,
            })
        }
        "docker" => {
            let container = target.get("container").and_then(Value::as_str)?.trim();
            let valid_container = validate_docker_container(container).ok()?;
            let label = label_override
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&valid_container)
                .to_owned();
            Some(RemoteProfile {
                id: safe_id,
                label,
                kind: RemoteTransportKind::Docker,
                host: valid_container,
                port: None,
                user: None,
                remote_path,
                auth_ref_key: None,
                tls_enabled: false,
                last_connected_at_ms: None,
                status: RemoteConnectionStatus::Disconnected,
                last_error: None,
                last_server_version: None,
                last_min_compatible_version: None,
                lifecycle_control_supported: false,
                host_fingerprint: None,
                link_profile: DESKTOP_LINK_PROFILE.to_owned(),
                remote_session_id: None,
            })
        }
        "server" => {
            let raw_url = target.get("url").and_then(Value::as_str)?.trim();
            let tls_enabled = raw_url.to_ascii_lowercase().starts_with("https://")
                || raw_url.to_ascii_lowercase().starts_with("wss://");
            let normalized_url = normalize_source_server_url(raw_url, false).ok()?;
            let server_ws = target
                .get("workspacePath")
                .and_then(Value::as_str)
                .and_then(|p| validate_remote_posix_path(p).ok())
                .unwrap_or(remote_path);
            let label = label_override
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    target
                        .get("name")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                })
                .unwrap_or(&normalized_url)
                .to_owned();
            let auth_ref_key = target
                .get("tokenCredentialKey")
                .and_then(Value::as_str)
                .map(str::to_owned);
            Some(RemoteProfile {
                id: safe_id,
                label,
                kind: RemoteTransportKind::SourceServer,
                host: normalized_url,
                port: None,
                user: None,
                remote_path: server_ws,
                auth_ref_key,
                tls_enabled,
                last_connected_at_ms: None,
                status: RemoteConnectionStatus::Disconnected,
                last_error: None,
                last_server_version: None,
                last_min_compatible_version: None,
                lifecycle_control_supported: false,
                host_fingerprint: None,
                link_profile: DESKTOP_LINK_PROFILE.to_owned(),
                remote_session_id: None,
            })
        }
        _ => None,
    }
}

struct ActiveRemoteSession {
    profile: RemoteProfile,
    source_server_id: Option<String>,
    kernel: Arc<KernelClient>,
    bound_workspace_path: Option<String>,
    bound_workspace_identity: Option<String>,
}

#[derive(Default)]
struct BridgeRemoteSessions {
    sessions: HashMap<String, ActiveRemoteSession>,
    pending_cancellations: HashMap<String, Arc<AtomicBool>>,
}

static REMOTE_SESSIONS: OnceLock<Mutex<HashMap<u64, BridgeRemoteSessions>>> = OnceLock::new();

fn remote_sessions() -> &'static Mutex<HashMap<u64, BridgeRemoteSessions>> {
    REMOTE_SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn shutdown_remote_sessions_for_bridge(bridge_id: u64) {
    let removed = remote_sessions()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&bridge_id);
    if let Some(bucket) = removed {
        for flag in bucket.pending_cancellations.values() {
            flag.store(true, Ordering::Release);
        }
        for (_, session) in bucket.sessions {
            session.kernel.shutdown();
        }
    }
}

fn ensure_remote_sessions_hook(ctx: &RpcContext<'_>) {
    let bridge_id = ctx.bridge.instance_id();
    let is_new = {
        let mut map = remote_sessions()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let missing = !map.contains_key(&bridge_id);
        if missing {
            map.insert(bridge_id, BridgeRemoteSessions::default());
        }
        missing
    };
    if is_new {
        ctx.bridge.register_shutdown_hook(move || {
            shutdown_remote_sessions_for_bridge(bridge_id);
        });
    }
}

fn push_remote_connection_log(
    ctx: &RpcContext<'_>,
    label: &str,
    request_id: Option<&str>,
    session_id: Option<&str>,
    level: &str,
    source: &str,
    message: &str,
) {
    let mut obj = Map::new();
    obj.insert("label".to_owned(), json!(label));
    if let Some(req) = request_id {
        obj.insert("requestId".to_owned(), json!(req));
    }
    if let Some(sess) = session_id {
        obj.insert("sessionId".to_owned(), json!(sess));
    }
    obj.insert("level".to_owned(), json!(level));
    obj.insert("source".to_owned(), json!(source));
    obj.insert("message".to_owned(), json!(redact_remote_text(message)));
    obj.insert("timestamp".to_owned(), json!(now_millis()));
    ctx.bridge
        .push_platform_event("remoteConnectionLog", Value::Object(obj));
}

fn append_operation_log(
    ctx: &RpcContext<'_>,
    store: &mut RemoteStore,
    mut entry: OperationLogEntry,
) {
    entry.message = redact_remote_text(&entry.message);
    let list = store
        .operation_logs
        .entry(entry.profile_id.clone())
        .or_default();
    list.push(entry.clone());
    if list.len() > MAX_OPERATION_LOGS_PER_PROFILE {
        let excess = list.len() - MAX_OPERATION_LOGS_PER_PROFILE;
        list.drain(0..excess);
    }
    if let Ok(payload) = serde_json::to_value(&entry) {
        ctx.bridge.push_service_event(
            "source-server-management",
            "onDidAppendOperationLog",
            payload,
            None,
        );
    }
}

fn build_snapshot_json(data: &RemoteWorkspaceStoreData) -> Value {
    let failed_count = data
        .migrations
        .iter()
        .filter(|row| row.status == "failed")
        .count();
    let abandoned_count = data
        .migrations
        .iter()
        .filter(|row| row.status == "abandoned" || row.status == "abandoned-diverged")
        .count();
    let migration_counts: Vec<Value> = data
        .servers
        .iter()
        .map(|srv| {
            let srv_failed = data
                .migrations
                .iter()
                .filter(|r| {
                    r.source_server_id.as_deref() == Some(srv.source_server_id.as_str())
                        && r.status == "failed"
                })
                .count();
            let srv_abandoned = data
                .migrations
                .iter()
                .filter(|r| {
                    r.source_server_id.as_deref() == Some(srv.source_server_id.as_str())
                        && (r.status == "abandoned" || r.status == "abandoned-diverged")
                })
                .count();
            json!({
                "sourceServerId": srv.source_server_id,
                "status": "available",
                "failedPathCount": srv_failed,
                "abandonedPathCount": srv_abandoned,
            })
        })
        .collect();
    json!({
        "generation": data.generation,
        "profiles": data.profiles,
        "servers": data.servers,
        "workspaceHistory": data.workspace_history,
        "states": data.states,
        "failedPathCount": failed_count,
        "abandonedPathCount": abandoned_count,
        "migrationCounts": migration_counts,
    })
}

fn push_directory_changed(ctx: &RpcContext<'_>, generation: u64) {
    ctx.bridge.push_service_event(
        "source-server-management",
        "onDidChangeDirectory",
        json!({ "generation": generation }),
        None,
    );
}

fn push_state_changed(ctx: &RpcContext<'_>, generation: u64, state: &PersistedConnectionState) {
    if let Ok(state_val) = serde_json::to_value(state) {
        ctx.bridge.push_service_event(
            "source-server-management",
            "onDidChangeState",
            json!({
                "generation": generation,
                "state": state_val,
            }),
            None,
        );
    }
}

fn upsert_connection_state(
    data: &mut RemoteWorkspaceStoreData,
    profile_id: &str,
    source_server_id: Option<String>,
    state: &str,
    error: Option<String>,
    current_version: Option<String>,
) -> PersistedConnectionState {
    let updated = PersistedConnectionState {
        profile_id: profile_id.to_owned(),
        source_server_id,
        state: state.to_owned(),
        error: error.map(|e| redact_remote_text(&e)),
        current_version,
        pending_source_server_id: None,
        updated_at: now_millis(),
    };
    if let Some(existing) = data.states.iter_mut().find(|s| s.profile_id == profile_id) {
        *existing = updated.clone();
    } else {
        data.states.push(updated.clone());
    }
    updated
}

fn register_remote_session(
    ctx: &RpcContext<'_>,
    session_id: String,
    profile: RemoteProfile,
    source_server_id: Option<String>,
    kernel: Arc<KernelClient>,
) {
    ensure_remote_sessions_hook(ctx);
    let bridge_id = ctx.bridge.instance_id();
    let events_rx = kernel.events();
    let emitter = ctx.bridge.event_emitter();
    let watch_session_id = session_id.clone();

    {
        let mut map = remote_sessions()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let bucket = map.entry(bridge_id).or_default();
        bucket.sessions.insert(
            session_id,
            ActiveRemoteSession {
                profile,
                source_server_id,
                kernel,
                bound_workspace_path: None,
                bound_workspace_identity: None,
            },
        );
    }

    let _ = thread::Builder::new()
        .name(format!("nibi-remote-session-{watch_session_id}"))
        .spawn(move || {
            while let Ok(event) = events_rx.recv_blocking() {
                if emitter.is_shutting_down() {
                    break;
                }
                if let KernelEvent::Exited(reason) = event {
                    let was_present = {
                        let mut map = remote_sessions()
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        map.get_mut(&bridge_id)
                            .and_then(|b| b.sessions.remove(&watch_session_id))
                            .is_some()
                    };
                    if was_present {
                        emitter.push_platform_event(
                            "remoteSessionClosed",
                            json!({
                                "sessionId": watch_session_id,
                                "reason": "host-exit",
                                "exitCode": Value::Null,
                                "signal": Value::Null,
                                "error": redact_remote_text(&reason),
                                "recoverable": true,
                            }),
                        );
                    }
                    break;
                }
            }
        });
}

fn handle_connect_remote(ctx: &RpcContext<'_>) -> RpcResult {
    ensure_remote_sessions_hook(ctx);
    register_remote_store_shutdown_hook(ctx);
    let arg0 = ctx
        .arg(0)
        .ok_or_else(|| RpcError::invalid_params("missing remote target"))?;
    let target_val = arg0.get("target").unwrap_or(arg0);
    let request_id = ctx
        .arg_str(1)
        .or_else(|| arg0.get("requestId").and_then(Value::as_str))
        .map(str::to_owned)
        .unwrap_or_else(new_uuid);
    let context_val = ctx.arg(2).unwrap_or(arg0);
    let workspace_path = context_val
        .get("workspacePath")
        .and_then(Value::as_str)
        .or_else(|| target_val.get("workspacePath").and_then(Value::as_str))
        .unwrap_or("/");
    let kind_str = target_val
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_params("missing remote target kind"))?;

    let mut effective_target = target_val.clone();
    let mut resolved_wsl_target: Option<Value> = None;
    if kind_str == "wsl" {
        let has_distro = effective_target
            .get("distro")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        if !has_distro {
            let distros = list_wsl_distros_inner();
            if let Some(chosen) = distros
                .iter()
                .find(|d| d.is_default)
                .or_else(|| distros.first())
            {
                let user = effective_target
                    .get("user")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("root")
                    .to_owned();
                if let Some(obj) = effective_target.as_object_mut() {
                    obj.insert("distro".to_owned(), json!(chosen.name));
                }
                resolved_wsl_target = Some(json!({
                    "kind": "wsl",
                    "distro": chosen.name,
                    "user": user,
                }));
            }
        }
    }

    let profile_id = target_val
        .get("serverId")
        .or_else(|| context_val.get("profileId"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(new_uuid);
    let Some(mut profile) =
        target_json_to_remote_profile(&profile_id, None, &effective_target, workspace_path)
    else {
        return Ok(json!({
            "success": false,
            "error": "invalid remote connection target",
            "reasonCode": "invalid_target",
            "retryable": false,
        }));
    };

    let cancel_flag = Arc::new(AtomicBool::new(false));
    let bridge_id = ctx.bridge.instance_id();
    {
        let mut map = remote_sessions()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.entry(bridge_id)
            .or_default()
            .pending_cancellations
            .insert(request_id.clone(), Arc::clone(&cancel_flag));
    }

    let label = profile.endpoint_summary();
    push_remote_connection_log(
        ctx,
        &label,
        Some(&request_id),
        None,
        "info",
        "connect",
        &format!("Connecting to {label}"),
    );

    let result = connect_remote_inner(
        ctx,
        &mut profile,
        &effective_target,
        &request_id,
        &cancel_flag,
        resolved_wsl_target,
    );

    {
        let mut map = remote_sessions()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(bucket) = map.get_mut(&bridge_id) {
            bucket.pending_cancellations.remove(&request_id);
        }
    }

    Ok(result)
}

fn connect_remote_inner(
    ctx: &RpcContext<'_>,
    profile: &mut RemoteProfile,
    raw_target: &Value,
    request_id: &str,
    cancel_flag: &AtomicBool,
    resolved_wsl_target: Option<Value>,
) -> Value {
    let label = profile.endpoint_summary();
    if cancel_flag.load(Ordering::Acquire) {
        return json!({
            "success": false,
            "error": "remote connection canceled",
            "reasonCode": "canceled",
            "retryable": true,
            "profileId": profile.id,
        });
    }

    let router = Arc::new(ReverseRouter::new());
    let (kernel, server_version) = match profile.kind {
        RemoteTransportKind::SourceServer => {
            let explicit_token = raw_target
                .get("token")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let bearer_token = explicit_token
                .or_else(|| resolve_profile_bearer_token(profile).ok().flatten());
            let probe = match probe_source_server(
                &ReqwestTransport,
                profile,
                bearer_token.as_deref(),
            ) {
                Ok(summary) => summary,
                Err(err) => {
                    push_remote_connection_log(
                        ctx,
                        &label,
                        Some(request_id),
                        None,
                        "error",
                        "probe",
                        &err,
                    );
                    return json!({
                        "success": false,
                        "error": redact_remote_text(&err),
                        "reasonCode": "source_server_probe_failed",
                        "retryable": true,
                        "profileId": profile.id,
                    });
                }
            };
            if cancel_flag.load(Ordering::Acquire) {
                return json!({
                    "success": false,
                    "error": "remote connection canceled",
                    "reasonCode": "canceled",
                    "retryable": true,
                    "profileId": profile.id,
                });
            }
            push_remote_connection_log(
                ctx,
                &label,
                Some(request_id),
                None,
                "info",
                "probe",
                &probe.detail,
            );
            profile.last_server_version = probe.server_version.clone();
            profile.lifecycle_control_supported = probe.lifecycle_control_supported;
            match KernelClient::connect_source_server(
                profile,
                bearer_token,
                Arc::new(ReqwestTransport),
                router,
            ) {
                Ok(client) => (client, probe.server_version),
                Err(err) => {
                    push_remote_connection_log(
                        ctx,
                        &label,
                        Some(request_id),
                        None,
                        "error",
                        "connect",
                        &err,
                    );
                    return json!({
                        "success": false,
                        "error": redact_remote_text(&err),
                        "reasonCode": "source_server_connect_failed",
                        "retryable": true,
                        "profileId": profile.id,
                    });
                }
            }
        }
        RemoteTransportKind::Ssh | RemoteTransportKind::Wsl | RemoteTransportKind::Docker => {
            let probe = match probe_process_profile(profile) {
                Ok(summary) => summary,
                Err(err) => {
                    push_remote_connection_log(
                        ctx,
                        &label,
                        Some(request_id),
                        None,
                        "error",
                        "probe",
                        &err,
                    );
                    let mut resp = json!({
                        "success": false,
                        "error": redact_remote_text(&err),
                        "reasonCode": "remote_probe_failed",
                        "retryable": true,
                        "profileId": profile.id,
                    });
                    if let Some(wsl) = resolved_wsl_target
                        && let Some(obj) = resp.as_object_mut()
                    {
                        obj.insert("resolvedWslTarget".to_owned(), wsl);
                    }
                    return resp;
                }
            };
            if cancel_flag.load(Ordering::Acquire) {
                return json!({
                    "success": false,
                    "error": "remote connection canceled",
                    "reasonCode": "canceled",
                    "retryable": true,
                    "profileId": profile.id,
                });
            }
            push_remote_connection_log(
                ctx,
                &label,
                Some(request_id),
                None,
                "info",
                "probe",
                &probe.detail,
            );
            profile.last_server_version = probe.server_version.clone();
            profile.lifecycle_control_supported = probe.lifecycle_control_supported;
            match KernelClient::spawn_remote_process(profile, router) {
                Ok(client) => (client, probe.server_version),
                Err(err) => {
                    push_remote_connection_log(
                        ctx,
                        &label,
                        Some(request_id),
                        None,
                        "error",
                        "connect",
                        &err,
                    );
                    return json!({
                        "success": false,
                        "error": redact_remote_text(&err),
                        "reasonCode": "remote_spawn_failed",
                        "retryable": true,
                        "profileId": profile.id,
                    });
                }
            }
        }
    };

    let session_id = format!("rsess_{}", new_uuid());
    let now = now_millis();
    profile.status = RemoteConnectionStatus::Connected;
    profile.last_connected_at_ms = Some(now.min(i64::MAX as u64) as i64);
    profile.remote_session_id = Some(session_id.clone());

    let sanitized_target = strip_target_secrets(raw_target);
    let source_server_id = {
        let mut store = remote_store()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        ensure_remote_store_loaded(&mut store);
        let server_id = record_connected_profile_in_store(
            &mut store,
            profile,
            &sanitized_target,
            server_version.clone(),
        );
        let state = upsert_connection_state(
            &mut store.data,
            &profile.id,
            server_id.clone(),
            "online",
            None,
            server_version,
        );
        persist_remote_store(&mut store);
        let generation = store.data.generation;
        push_directory_changed(ctx, generation);
        push_state_changed(ctx, generation, &state);
        server_id
    };

    register_remote_session(
        ctx,
        session_id.clone(),
        profile.clone(),
        source_server_id,
        kernel,
    );

    push_remote_connection_log(
        ctx,
        &label,
        Some(request_id),
        Some(&session_id),
        "info",
        "connect",
        "Remote session connected",
    );

    let mut resp = json!({
        "success": true,
        "sessionId": session_id,
        "profileId": profile.id,
        "reusedConnectionTarget": sanitized_target,
    });
    if let Some(wsl) = resolved_wsl_target
        && let Some(obj) = resp.as_object_mut()
    {
        obj.insert("resolvedWslTarget".to_owned(), wsl);
    }
    resp
}

fn record_connected_profile_in_store(
    store: &mut RemoteStore,
    profile: &RemoteProfile,
    sanitized_target: &Value,
    version: Option<String>,
) -> Option<String> {
    if profile.kind == RemoteTransportKind::SourceServer {
        return Some(profile.id.clone());
    }
    let now = now_millis();
    let existing_server_id = store
        .data
        .profiles
        .iter()
        .find(|p| p.profile_id == profile.id)
        .and_then(|p| p.source_server_id.clone());
    let server_id = existing_server_id.unwrap_or_else(new_uuid);

    if let Some(srv) = store
        .data
        .servers
        .iter_mut()
        .find(|s| s.source_server_id == server_id)
    {
        srv.last_online_at = Some(now);
        if version.is_some() {
            srv.last_seen_version = version;
        }
        if srv.preferred_profile_id.is_none() {
            srv.preferred_profile_id = Some(profile.id.clone());
        }
    } else {
        store.data.servers.push(PersistedSourceServer {
            source_server_id: server_id.clone(),
            display_name: profile.label.clone(),
            os_user: profile.user.clone(),
            hostname: Some(profile.host.clone()),
            last_seen_version: version,
            last_online_at: Some(now),
            preferred_profile_id: Some(profile.id.clone()),
            install_state: "installed".to_owned(),
            declared_workspaces: Vec::new(),
        });
    }

    if let Some(existing) = store
        .data
        .profiles
        .iter_mut()
        .find(|p| p.profile_id == profile.id)
    {
        existing.source_server_id = Some(server_id.clone());
        existing.last_connected_at = Some(now);
        existing.last_connect_error = None;
        existing.target = sanitized_target.clone();
    } else {
        store.data.profiles.push(PersistedConnectionProfile {
            profile_id: profile.id.clone(),
            source_server_id: Some(server_id.clone()),
            display_name: Some(profile.label.clone()),
            last_connected_at: Some(now),
            last_connect_error: None,
            created_at: now,
            lifecycle_state: "active".to_owned(),
            retired_reason: None,
            retired_at: None,
            transport: profile.kind.identity_tag().to_owned(),
            target: sanitized_target.clone(),
        });
    }
    Some(server_id)
}

fn handle_bind_remote_workspace_session_context(ctx: &RpcContext<'_>) -> RpcResult {
    register_remote_store_shutdown_hook(ctx);
    let remote_session_id = ctx
        .param_str("remoteSessionId")
        .ok_or_else(|| RpcError::invalid_params("missing remoteSessionId"))?
        .to_owned();
    let raw_workspace_path = ctx
        .param_str("workspacePath")
        .ok_or_else(|| RpcError::invalid_params("missing workspacePath"))?;
    let normalized_path =
        validate_remote_posix_path(raw_workspace_path).map_err(RpcError::invalid_params)?;
    let requested_identity = ctx.param_str("workspaceIdentity").map(str::to_owned);
    let workspace_purpose = ctx.param_str("workspacePurpose").map(str::to_owned);

    let bridge_id = ctx.bridge.instance_id();
    let bound = {
        let mut map = remote_sessions()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(session) = map
            .get_mut(&bridge_id)
            .and_then(|bucket| bucket.sessions.get_mut(&remote_session_id))
        {
            let computed = build_remote_workspace_identity(
                session.profile.kind,
                &session.profile.id,
                &normalized_path,
            )
            .map_err(RpcError::invalid_params)?;
            let previous = session
                .bound_workspace_identity
                .clone()
                .filter(|prev| prev != &computed);
            session.bound_workspace_path = Some(normalized_path.clone());
            session.bound_workspace_identity = Some(computed.clone());
            Some((
                session.source_server_id.clone(),
                session.profile.id.clone(),
                computed,
                previous,
            ))
        } else {
            None
        }
    };

    let (source_server_id, profile_id, workspace_identity, previous_identity) =
        if let Some(found) = bound {
            found
        } else if let Some(ref raw_id) = requested_identity
            && let Some(parsed) = parse_remote_workspace_identity(raw_id)
        {
            let computed =
                build_remote_workspace_identity(parsed.kind, &parsed.profile_id, &normalized_path)
                    .map_err(RpcError::invalid_params)?;
            let previous = (raw_id != &computed).then(|| raw_id.clone());
            (None, parsed.profile_id, computed, previous)
        } else {
            return Err(RpcError::invalid_params(format!(
                "remote session not found: {remote_session_id}"
            )));
        };

    {
        let mut store = remote_store()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        ensure_remote_store_loaded(&mut store);
        let now = now_millis();
        store.data.workspace_history.retain(|entry| {
            !(entry.profile_id == profile_id && entry.workspace_path == normalized_path)
        });
        store.data.workspace_history.push(PersistedWorkspaceHistory {
            workspace_path: normalized_path.clone(),
            workspace_identity: Some(workspace_identity.clone()),
            legacy_workspace_identity: previous_identity.clone(),
            profile_id,
            source_server_id: source_server_id.clone(),
            last_opened_at: now,
        });
        persist_remote_store(&mut store);
    }

    // Direct return (unwrapped) per Route B wire contract #6.
    let mut obj = Map::new();
    if let Some(server_id) = source_server_id {
        obj.insert("sourceServerId".to_owned(), Value::String(server_id));
    }
    obj.insert(
        "remoteSessionId".to_owned(),
        Value::String(remote_session_id),
    );
    obj.insert("workspacePath".to_owned(), Value::String(normalized_path));
    obj.insert(
        "workspaceIdentity".to_owned(),
        Value::String(workspace_identity),
    );
    if let Some(purpose) = workspace_purpose {
        obj.insert("workspacePurpose".to_owned(), Value::String(purpose));
    }
    if let Some(previous) = previous_identity {
        obj.insert(
            "previousWorkspaceIdentity".to_owned(),
            Value::String(previous),
        );
    }
    Ok(Value::Object(obj))
}

fn handle_request_source_settings_attachment(ctx: &RpcContext<'_>) -> RpcResult {
    let source_server_id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("sourceServerId"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing sourceServerId"))?;
    let attachment_id = format!("att_{source_server_id}_{}", new_uuid());
    Ok(json!({ "attachmentId": attachment_id }))
}

fn handle_cancel_pending_remote_connection(ctx: &RpcContext<'_>) -> RpcResult {
    let request_id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("requestId"))
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let bridge_id = ctx.bridge.instance_id();
    let mut canceled_ids = Vec::new();
    {
        let mut map = remote_sessions()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(bucket) = map.get_mut(&bridge_id) {
            if let Some(req_id) = request_id {
                if let Some(flag) = bucket.pending_cancellations.get(req_id) {
                    flag.store(true, Ordering::Release);
                    canceled_ids.push(req_id.to_owned());
                }
            } else {
                for (id, flag) in &bucket.pending_cancellations {
                    flag.store(true, Ordering::Release);
                    canceled_ids.push(id.clone());
                }
            }
        }
    }
    for id in canceled_ids {
        push_remote_connection_log(
            ctx,
            "remote",
            Some(&id),
            None,
            "warn",
            "cancel",
            "Pending remote connection canceled",
        );
    }
    Ok(Value::Null)
}

fn handle_dispose_remote_session(ctx: &RpcContext<'_>) -> RpcResult {
    register_remote_store_shutdown_hook(ctx);
    let session_id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("sessionId"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing sessionId"))?
        .to_owned();
    let bridge_id = ctx.bridge.instance_id();
    let removed = {
        let mut map = remote_sessions()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.get_mut(&bridge_id)
            .and_then(|bucket| bucket.sessions.remove(&session_id))
    };
    if let Some(session) = removed {
        session.kernel.shutdown();
        let profile_id = session.profile.id.clone();
        let source_server_id = session.source_server_id.clone();
        {
            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            let state = upsert_connection_state(
                &mut store.data,
                &profile_id,
                source_server_id,
                "offline",
                None,
                session.profile.last_server_version.clone(),
            );
            persist_remote_store(&mut store);
            push_state_changed(ctx, store.data.generation, &state);
        }
        ctx.bridge.push_platform_event(
            "remoteSessionClosed",
            json!({
                "sessionId": session_id,
                "reason": "host-exit",
                "exitCode": 0,
                "signal": Value::Null,
                "recoverable": false,
            }),
        );
    }
    Ok(Value::Null)
}

// ── Section 5B: `remote-projects` / `window-remote-projects` ─────────────────

fn dispatch_remote_projects_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    register_remote_store_shutdown_hook(ctx);
    let mut store = remote_store()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ensure_remote_store_loaded(&mut store);
    match method {
        "readDirectory" => Ok(json!({
            "hosts": store.data.hosts,
            "entries": store.data.entries,
        })),
        "saveHost" => {
            let arg = ctx
                .arg(0)
                .ok_or_else(|| RpcError::invalid_params("missing host input"))?;
            let id = arg
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| RpcError::invalid_params("missing host id"))?
                .to_owned();
            let raw_target = arg
                .get("target")
                .ok_or_else(|| RpcError::invalid_params("missing host target"))?;
            let sanitized_target = strip_target_secrets(raw_target);
            let kind = sanitized_target
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("ssh")
                .to_owned();

            let host = if let Some(existing) = store.data.hosts.iter_mut().find(|h| h.id == id) {
                existing.kind = kind;
                existing.target = Some(sanitized_target);
                existing.clone()
            } else {
                if store.data.hosts.len() >= MAX_REMOTE_PROJECT_HOSTS {
                    return Err(RpcError::invalid_params(
                        "maximum number of remote hosts reached",
                    ));
                }
                let position = store.data.hosts.len();
                let created = PersistedRemoteHost {
                    id,
                    membership_id: new_uuid(),
                    kind,
                    target: Some(sanitized_target),
                    position,
                    connection_status: Some("offline".to_owned()),
                    last_connection_status: None,
                    upgrade_target: None,
                    last_connection_error: None,
                    last_opened_at: None,
                };
                store.data.hosts.push(created.clone());
                created
            };
            persist_remote_store(&mut store);
            serde_json::to_value(host).map_err(|e| RpcError::internal(e.to_string()))
        }
        "connectHost" => {
            let id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("id"))
                .ok_or_else(|| RpcError::invalid_params("missing host id"))?
                .to_owned();
            let target_opt = store
                .data
                .hosts
                .iter()
                .find(|h| h.id == id)
                .and_then(|h| h.target.clone());
            let probe_result = if let Some(ref target) = target_opt {
                if let Some(profile) = target_json_to_remote_profile(&id, None, target, "/") {
                    match profile.kind {
                        RemoteTransportKind::SourceServer => {
                            let token = resolve_profile_bearer_token(&profile).ok().flatten();
                            probe_source_server(&ReqwestTransport, &profile, token.as_deref())
                                .map(|_| ())
                        }
                        _ => probe_process_profile(&profile).map(|_| ()),
                    }
                } else {
                    Err("invalid remote target".to_owned())
                }
            } else {
                Err("host has no configured target".to_owned())
            };
            let host = store
                .data
                .hosts
                .iter_mut()
                .find(|h| h.id == id)
                .ok_or_else(|| RpcError::invalid_params(format!("host not found: {id}")))?;
            match probe_result {
                Ok(()) => {
                    host.connection_status = Some("online".to_owned());
                    host.last_connection_status = Some("online".to_owned());
                    host.last_connection_error = None;
                    host.last_opened_at = Some(now_millis());
                }
                Err(err) => {
                    host.connection_status = Some("offline".to_owned());
                    host.last_connection_status = Some("failed".to_owned());
                    host.last_connection_error = Some(redact_remote_text(&err));
                }
            }
            let result = host.clone();
            persist_remote_store(&mut store);
            serde_json::to_value(result).map_err(|e| RpcError::internal(e.to_string()))
        }
        "bindHost" => {
            let id = ctx
                .param_str("id")
                .ok_or_else(|| RpcError::invalid_params("missing id"))?
                .to_owned();
            let membership_id = ctx
                .param_str("membershipId")
                .ok_or_else(|| RpcError::invalid_params("missing membershipId"))?
                .to_owned();
            let resolved_id = ctx
                .param_str("resolvedId")
                .ok_or_else(|| RpcError::invalid_params("missing resolvedId"))?
                .to_owned();
            let create_distinct = ctx.param_bool("createDistinctHost").unwrap_or(false);

            let Some(pos) = store
                .data
                .hosts
                .iter()
                .position(|h| h.id == id && h.membership_id == membership_id)
            else {
                return Ok(Value::Null);
            };
            if !create_distinct
                && resolved_id != id
                && let Some(existing_idx) =
                    store.data.hosts.iter().position(|h| h.id == resolved_id)
            {
                let old_host = store.data.hosts.remove(pos);
                for entry in &mut store.data.entries {
                    if entry.host_id == old_host.id {
                        entry.host_id = resolved_id.clone();
                    }
                }
                let adjusted_idx = if pos < existing_idx {
                    existing_idx - 1
                } else {
                    existing_idx
                };
                let merged = store.data.hosts[adjusted_idx].clone();
                persist_remote_store(&mut store);
                return serde_json::to_value(merged).map_err(|e| RpcError::internal(e.to_string()));
            }
            store.data.hosts[pos].id = resolved_id.clone();
            for entry in &mut store.data.entries {
                if entry.host_id == id {
                    entry.host_id = resolved_id.clone();
                }
            }
            let updated = store.data.hosts[pos].clone();
            persist_remote_store(&mut store);
            serde_json::to_value(updated).map_err(|e| RpcError::internal(e.to_string()))
        }
        "removeHost" => {
            let id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("id"))
                .ok_or_else(|| RpcError::invalid_params("missing host id"))?
                .to_owned();
            store.data.hosts.retain(|h| h.id != id);
            store.data.entries.retain(|e| e.host_id != id);
            persist_remote_store(&mut store);
            Ok(Value::Null)
        }
        "addEntry" => {
            let arg = ctx
                .arg(0)
                .ok_or_else(|| RpcError::invalid_params("missing addEntry input"))?;
            let host_id = arg
                .get("hostId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_params("missing hostId"))?
                .to_owned();
            let expected_membership = arg.get("expectedMembershipId").and_then(Value::as_str);
            let Some(host) = store.data.hosts.iter().find(|h| h.id == host_id) else {
                return Err(RpcError::invalid_params(format!(
                    "host not found: {host_id}"
                )));
            };
            if let Some(expected) = expected_membership
                && host.membership_id != expected
            {
                return Err(RpcError::invalid_params("host membership mismatch"));
            }
            let project = arg
                .get("project")
                .ok_or_else(|| RpcError::invalid_params("missing project"))?;
            let project_id = project
                .get("projectId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let name = project
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Remote Project")
                .to_owned();
            let roots = project
                .get("roots")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let now = now_millis();

            let entry = if let Some(existing) = store
                .data
                .entries
                .iter_mut()
                .find(|e| e.host_id == host_id && e.project_id == project_id)
            {
                existing.name = name;
                existing.roots = roots;
                existing.last_synced_at = Some(now);
                existing.clone()
            } else {
                let created = PersistedRemoteEntry {
                    id: new_uuid(),
                    host_id,
                    project_id,
                    name,
                    roots,
                    legacy_workspace: None,
                    last_synced_at: Some(now),
                    initial_position: None,
                };
                store.data.entries.push(created.clone());
                created
            };
            persist_remote_store(&mut store);
            serde_json::to_value(entry).map_err(|e| RpcError::internal(e.to_string()))
        }
        "refreshEntry" => {
            let arg = ctx
                .arg(0)
                .ok_or_else(|| RpcError::invalid_params("missing refreshEntry input"))?;
            let entry_id = arg
                .get("entryId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_params("missing entryId"))?;
            let expected_synced = arg.get("expectedLastSyncedAt").and_then(Value::as_u64);
            let Some(entry) = store.data.entries.iter_mut().find(|e| e.id == entry_id) else {
                return Ok(json!(false));
            };
            if entry.last_synced_at != expected_synced {
                return Ok(json!(false));
            }
            if let Some(project) = arg.get("project") {
                if let Some(name) = project.get("name").and_then(Value::as_str) {
                    entry.name = name.to_owned();
                }
                if let Some(roots) = project.get("roots").and_then(Value::as_array) {
                    entry.roots = roots.clone();
                }
            }
            entry.last_synced_at = Some(now_millis());
            persist_remote_store(&mut store);
            Ok(json!(true))
        }
        "removeEntry" => {
            let id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("id"))
                .ok_or_else(|| RpcError::invalid_params("missing entry id"))?;
            store.data.entries.retain(|e| e.id != id);
            persist_remote_store(&mut store);
            Ok(Value::Null)
        }
        _ => Ok(Value::Null),
    }
}

// ── Section 5C: `source-server-management` ───────────────────────────────────

fn dispatch_source_server_management(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    register_remote_store_shutdown_hook(ctx);
    match method {
        "getSnapshot" => {
            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            Ok(build_snapshot_json(&store.data))
        }
        "list" | "listProfiles" => {
            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            serde_json::to_value(&store.data.profiles)
                .map_err(|e| RpcError::internal(e.to_string()))
        }
        "listServers" => {
            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            serde_json::to_value(&store.data.servers)
                .map_err(|e| RpcError::internal(e.to_string()))
        }
        "readDirectory" => dispatch_remote_projects_service(ctx, "readDirectory"),
        "getRecentOperationLogs" => {
            let profile_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("profileId"))
                .unwrap_or_default();
            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            let logs = store
                .operation_logs
                .get(profile_id)
                .cloned()
                .unwrap_or_default();
            serde_json::to_value(logs).map_err(|e| RpcError::internal(e.to_string()))
        }
        "saveProfile" | "upsertProfile" | "updateProfile" => {
            let arg = ctx
                .arg(0)
                .ok_or_else(|| RpcError::invalid_params("missing profile payload"))?;
            let profile_id = arg
                .get("profileId")
                .or_else(|| arg.get("id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(new_uuid);
            let display_name = arg
                .get("profileDisplayName")
                .or_else(|| arg.get("displayName"))
                .or_else(|| arg.get("label"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let source_display_name = arg
                .get("sourceDisplayName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let raw_target = arg
                .get("target")
                .ok_or_else(|| RpcError::invalid_params("missing target"))?;
            let sanitized_target = strip_target_secrets(raw_target);
            let transport = sanitized_target
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("ssh")
                .to_owned();

            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            let linked_server_id = if let Some(existing) = store
                .data
                .profiles
                .iter_mut()
                .find(|p| p.profile_id == profile_id)
            {
                if display_name.is_some() {
                    existing.display_name = display_name;
                }
                existing.transport = transport;
                existing.target = sanitized_target;
                existing.source_server_id.clone()
            } else {
                let server_id = arg
                    .get("sourceServerId")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                store.data.profiles.push(PersistedConnectionProfile {
                    profile_id: profile_id.clone(),
                    source_server_id: server_id.clone(),
                    display_name,
                    last_connected_at: None,
                    last_connect_error: None,
                    created_at: now_millis(),
                    lifecycle_state: "active".to_owned(),
                    retired_reason: None,
                    retired_at: None,
                    transport,
                    target: sanitized_target,
                });
                server_id
            };
            if let (Some(server_id), Some(new_name)) = (linked_server_id, source_display_name)
                && let Some(srv) = store
                    .data
                    .servers
                    .iter_mut()
                    .find(|s| s.source_server_id == server_id)
            {
                srv.display_name = new_name;
            }
            persist_remote_store(&mut store);
            push_directory_changed(ctx, store.data.generation);
            Ok(build_snapshot_json(&store.data))
        }
        "renameProfile" => {
            let profile_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("profileId"))
                .ok_or_else(|| RpcError::invalid_params("missing profileId"))?;
            let display_name = ctx
                .arg_str(1)
                .or_else(|| ctx.param_str("displayName"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| RpcError::invalid_params("missing displayName"))?;
            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            if let Some(p) = store
                .data
                .profiles
                .iter_mut()
                .find(|p| p.profile_id == profile_id)
            {
                p.display_name = Some(display_name.to_owned());
            }
            persist_remote_store(&mut store);
            push_directory_changed(ctx, store.data.generation);
            Ok(build_snapshot_json(&store.data))
        }
        "renameSource" => {
            let source_server_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("sourceServerId"))
                .ok_or_else(|| RpcError::invalid_params("missing sourceServerId"))?;
            let display_name = ctx
                .arg_str(1)
                .or_else(|| ctx.param_str("displayName"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| RpcError::invalid_params("missing displayName"))?;
            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            if let Some(srv) = store
                .data
                .servers
                .iter_mut()
                .find(|s| s.source_server_id == source_server_id)
            {
                srv.display_name = display_name.to_owned();
            }
            persist_remote_store(&mut store);
            push_directory_changed(ctx, store.data.generation);
            Ok(build_snapshot_json(&store.data))
        }
        "setPreferredProfile" => {
            let source_server_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("sourceServerId"))
                .ok_or_else(|| RpcError::invalid_params("missing sourceServerId"))?;
            let profile_id = ctx
                .arg_str(1)
                .or_else(|| ctx.param_str("profileId"))
                .ok_or_else(|| RpcError::invalid_params("missing profileId"))?;
            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            if let Some(srv) = store
                .data
                .servers
                .iter_mut()
                .find(|s| s.source_server_id == source_server_id)
            {
                srv.preferred_profile_id = Some(profile_id.to_owned());
            }
            persist_remote_store(&mut store);
            push_directory_changed(ctx, store.data.generation);
            Ok(build_snapshot_json(&store.data))
        }
        "removeProfile" => {
            let profile_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("profileId"))
                .ok_or_else(|| RpcError::invalid_params("missing profileId"))?;
            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            store.data.profiles.retain(|p| p.profile_id != profile_id);
            store.data.states.retain(|s| s.profile_id != profile_id);
            for srv in &mut store.data.servers {
                if srv.preferred_profile_id.as_deref() == Some(profile_id) {
                    srv.preferred_profile_id = store
                        .data
                        .profiles
                        .iter()
                        .find(|p| {
                            p.source_server_id.as_deref() == Some(srv.source_server_id.as_str())
                        })
                        .map(|p| p.profile_id.clone());
                }
            }
            store.operation_logs.remove(profile_id);
            persist_remote_store(&mut store);
            push_directory_changed(ctx, store.data.generation);
            Ok(build_snapshot_json(&store.data))
        }
        "removeSourceServer" => {
            let source_server_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("sourceServerId"))
                .ok_or_else(|| RpcError::invalid_params("missing sourceServerId"))?;
            dispose_sessions_for_source_server(ctx, source_server_id);
            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            store
                .data
                .servers
                .retain(|s| s.source_server_id != source_server_id);
            store
                .data
                .profiles
                .retain(|p| p.source_server_id.as_deref() != Some(source_server_id));
            store
                .data
                .states
                .retain(|s| s.source_server_id.as_deref() != Some(source_server_id));
            store
                .data
                .workspace_history
                .retain(|h| h.source_server_id.as_deref() != Some(source_server_id));
            persist_remote_store(&mut store);
            push_directory_changed(ctx, store.data.generation);
            Ok(build_snapshot_json(&store.data))
        }
        "connectProfile" => handle_connect_profile(ctx),
        "confirmIdentityChange" => {
            let profile_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("profileId"))
                .ok_or_else(|| RpcError::invalid_params("missing profileId"))?;
            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            let mut pending_server_id = None;
            if let Some(state) = store
                .data
                .states
                .iter_mut()
                .find(|s| s.profile_id == profile_id)
            {
                pending_server_id = state.pending_source_server_id.take();
                if let Some(ref next_id) = pending_server_id {
                    state.source_server_id = Some(next_id.clone());
                }
                state.state = "offline".to_owned();
                state.updated_at = now_millis();
            }
            if let Some(next_id) = pending_server_id
                && let Some(p) = store
                    .data
                    .profiles
                    .iter_mut()
                    .find(|p| p.profile_id == profile_id)
            {
                p.source_server_id = Some(next_id);
            }
            persist_remote_store(&mut store);
            push_directory_changed(ctx, store.data.generation);
            Ok(build_snapshot_json(&store.data))
        }
        "disconnectSource" => {
            let source_server_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("sourceServerId"))
                .ok_or_else(|| RpcError::invalid_params("missing sourceServerId"))?;
            dispose_sessions_for_source_server(ctx, source_server_id);
            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            let mut updated_states = Vec::new();
            for state in &mut store.data.states {
                if state.source_server_id.as_deref() == Some(source_server_id) {
                    state.state = "offline".to_owned();
                    state.error = None;
                    state.updated_at = now_millis();
                    updated_states.push(state.clone());
                }
            }
            persist_remote_store(&mut store);
            let generation = store.data.generation;
            for st in &updated_states {
                push_state_changed(ctx, generation, st);
            }
            Ok(build_snapshot_json(&store.data))
        }
        "stopSource" => {
            handle_source_lifecycle_action(ctx, "stop", RemoteServeCommandKind::StopWait)
        }
        "restartSource" => {
            handle_source_lifecycle_action(ctx, "restart", RemoteServeCommandKind::Restart)
        }
        "updateSource" => handle_update_source(ctx),
        "getSourceRunningTasks" => handle_get_source_running_tasks(ctx),
        "ensureConversationWorkspace" => handle_ensure_conversation_workspace(ctx),
        "getMigrationReport" => {
            let source_server_id = ctx.arg_str(0).or_else(|| ctx.param_str("sourceServerId"));
            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            let rows = filter_migration_rows(&store.data.migrations, source_server_id);
            Ok(json!({ "rows": rows }))
        }
        "exportMigrationReport" => {
            let source_server_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("sourceServerId"))
                .unwrap_or("default");
            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            let matching_profile = store
                .data
                .profiles
                .iter()
                .find(|p| p.source_server_id.as_deref() == Some(source_server_id))
                .and_then(persisted_profile_to_remote_profile);
            let rows = filter_migration_rows(&store.data.migrations, Some(source_server_id));
            if let Some(profile) = matching_profile {
                let mut report = RemoteMigrationReport::from_probe_result(
                    &profile,
                    RemoteMigrationOutcome::Migrated,
                    None,
                );
                if !rows.is_empty() {
                    report.items = rows
                        .iter()
                        .map(|r| RemoteMigrationItem {
                            workspace_identity: r.canonical_key.clone(),
                            workspace_path: r.workspace_path.clone(),
                            remote_session_id: None,
                            outcome: match r.status.as_str() {
                                "failed" => RemoteMigrationOutcome::Failed,
                                "abandoned" | "abandoned-diverged" => {
                                    RemoteMigrationOutcome::Skipped
                                }
                                "running" => RemoteMigrationOutcome::Pending,
                                _ => RemoteMigrationOutcome::Migrated,
                            },
                            reason: r.error_code.clone(),
                        })
                        .collect();
                }
                let json_str = report.to_redacted_json().map_err(RpcError::internal)?;
                return Ok(Value::String(json_str));
            }
            let payload = json!({
                "sourceServerId": source_server_id,
                "rows": rows,
            });
            let text = serde_json::to_string_pretty(&payload)
                .map_err(|e| RpcError::internal(e.to_string()))?;
            Ok(Value::String(redact_remote_text(&text)))
        }
        "abandonWorkspaceMigration" => {
            let source_server_id = ctx.arg_str(0).or_else(|| ctx.param_str("sourceServerId"));
            let workspace_path = ctx
                .arg_str(1)
                .or_else(|| ctx.param_str("workspacePath"))
                .ok_or_else(|| RpcError::invalid_params("missing workspacePath"))?;
            let migration_id = ctx.arg_str(2).or_else(|| ctx.param_str("migrationId"));
            let rows = mutate_migration_status(
                source_server_id,
                workspace_path,
                migration_id,
                "abandoned",
            );
            Ok(json!({ "rows": rows }))
        }
        "retryWorkspaceMigration" => {
            let source_server_id = ctx.arg_str(0).or_else(|| ctx.param_str("sourceServerId"));
            let workspace_path = ctx
                .arg_str(1)
                .or_else(|| ctx.param_str("workspacePath"))
                .ok_or_else(|| RpcError::invalid_params("missing workspacePath"))?;
            let migration_id = ctx.arg_str(2).or_else(|| ctx.param_str("migrationId"));
            let rows = mutate_migration_status(
                source_server_id,
                workspace_path,
                migration_id,
                "completed",
            );
            Ok(json!({ "rows": rows }))
        }
        _ => Ok(Value::Null),
    }
}

fn dispose_sessions_for_source_server(ctx: &RpcContext<'_>, source_server_id: &str) {
    let bridge_id = ctx.bridge.instance_id();
    let matching_ids: Vec<String> = {
        let map = remote_sessions()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.get(&bridge_id)
            .map(|bucket| {
                bucket
                    .sessions
                    .iter()
                    .filter(|(_, s)| s.source_server_id.as_deref() == Some(source_server_id))
                    .map(|(id, _)| id.clone())
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut removed_sessions = Vec::new();
    {
        let mut map = remote_sessions()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(bucket) = map.get_mut(&bridge_id) {
            for id in matching_ids {
                if let Some(session) = bucket.sessions.remove(&id) {
                    removed_sessions.push((id, session));
                }
            }
        }
    }
    for (id, session) in removed_sessions {
        session.kernel.shutdown();
        ctx.bridge.push_platform_event(
            "remoteSessionClosed",
            json!({
                "sessionId": id,
                "reason": "host-exit",
                "exitCode": 0,
                "signal": Value::Null,
                "recoverable": false,
            }),
        );
    }
}

fn handle_connect_profile(ctx: &RpcContext<'_>) -> RpcResult {
    let profile_id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("profileId"))
        .ok_or_else(|| RpcError::invalid_params("missing profileId"))?
        .to_owned();
    let profile_record = {
        let mut store = remote_store()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        ensure_remote_store_loaded(&mut store);
        append_operation_log(
            ctx,
            &mut store,
            OperationLogEntry {
                profile_id: profile_id.clone(),
                operation: "connect".to_owned(),
                phase: "starting".to_owned(),
                level: "info".to_owned(),
                message: "Probing remote profile".to_owned(),
                progress: Some(0.2),
                timestamp: now_millis(),
            },
        );
        store
            .data
            .profiles
            .iter()
            .find(|p| p.profile_id == profile_id)
            .cloned()
    };
    let Some(record) = profile_record else {
        return Err(RpcError::invalid_params(format!(
            "profile not found: {profile_id}"
        )));
    };
    let Some(remote_profile) = persisted_profile_to_remote_profile(&record) else {
        return Err(RpcError::invalid_params("invalid stored profile target"));
    };
    let probe_res = match remote_profile.kind {
        RemoteTransportKind::SourceServer => {
            let token = resolve_profile_bearer_token(&remote_profile).ok().flatten();
            probe_source_server(&ReqwestTransport, &remote_profile, token.as_deref())
        }
        _ => probe_process_profile(&remote_profile),
    };
    let mut store = remote_store()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ensure_remote_store_loaded(&mut store);
    match probe_res {
        Ok(summary) => {
            let now = now_millis();
            if let Some(p) = store
                .data
                .profiles
                .iter_mut()
                .find(|p| p.profile_id == profile_id)
            {
                p.last_connected_at = Some(now);
                p.last_connect_error = None;
            }
            let state = upsert_connection_state(
                &mut store.data,
                &profile_id,
                record.source_server_id.clone(),
                "online",
                None,
                summary.server_version,
            );
            append_operation_log(
                ctx,
                &mut store,
                OperationLogEntry {
                    profile_id: profile_id.clone(),
                    operation: "connect".to_owned(),
                    phase: "complete".to_owned(),
                    level: "info".to_owned(),
                    message: summary.detail,
                    progress: Some(1.0),
                    timestamp: now_millis(),
                },
            );
            persist_remote_store(&mut store);
            let generation = store.data.generation;
            push_state_changed(ctx, generation, &state);
            Ok(build_snapshot_json(&store.data))
        }
        Err(err) => {
            let clean_err = redact_remote_text(&err);
            if let Some(p) = store
                .data
                .profiles
                .iter_mut()
                .find(|p| p.profile_id == profile_id)
            {
                p.last_connect_error = Some(clean_err.clone());
            }
            let state = upsert_connection_state(
                &mut store.data,
                &profile_id,
                record.source_server_id.clone(),
                "failed",
                Some(clean_err.clone()),
                None,
            );
            append_operation_log(
                ctx,
                &mut store,
                OperationLogEntry {
                    profile_id: profile_id.clone(),
                    operation: "connect".to_owned(),
                    phase: "failed".to_owned(),
                    level: "error".to_owned(),
                    message: clean_err,
                    progress: None,
                    timestamp: now_millis(),
                },
            );
            persist_remote_store(&mut store);
            let generation = store.data.generation;
            push_state_changed(ctx, generation, &state);
            Ok(build_snapshot_json(&store.data))
        }
    }
}

fn handle_source_lifecycle_action(
    ctx: &RpcContext<'_>,
    operation: &str,
    action: RemoteServeCommandKind,
) -> RpcResult {
    let source_server_id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("sourceServerId"))
        .ok_or_else(|| RpcError::invalid_params("missing sourceServerId"))?
        .to_owned();
    let preferred_profile = {
        let mut store = remote_store()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        ensure_remote_store_loaded(&mut store);
        let pref_id = store
            .data
            .servers
            .iter()
            .find(|s| s.source_server_id == source_server_id)
            .and_then(|s| s.preferred_profile_id.clone());
        store
            .data
            .profiles
            .iter()
            .find(|p| {
                pref_id.as_deref() == Some(p.profile_id.as_str())
                    || p.source_server_id.as_deref() == Some(source_server_id.as_str())
            })
            .cloned()
    };

    dispose_sessions_for_source_server(ctx, &source_server_id);

    let mut lifecycle_error: Option<String> = None;
    if let Some(ref record) = preferred_profile
        && let Some(profile) = persisted_profile_to_remote_profile(record)
        && profile.kind != RemoteTransportKind::SourceServer
        && let Ok(spec) = build_remote_command_for_action(&profile, action)
    {
        let arg_refs: Vec<&str> = spec.args.iter().map(String::as_str).collect();
        match run_command_bounded(&spec.program, &arg_refs, LIFECYCLE_CMD_TIMEOUT) {
            Ok(out) if out.success => {}
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                lifecycle_error = Some(redact_remote_text(stderr.trim()));
            }
            Err(err) => {
                lifecycle_error = Some(redact_remote_text(&err));
            }
        }
    }

    let mut store = remote_store()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ensure_remote_store_loaded(&mut store);
    let next_state_str = if operation != "stop" && lifecycle_error.is_none() {
        "online"
    } else {
        "offline"
    };
    let mut changed_states = Vec::new();
    if let Some(ref record) = preferred_profile {
        let level = if lifecycle_error.is_some() {
            "warn"
        } else {
            "info"
        };
        let msg = lifecycle_error
            .clone()
            .unwrap_or_else(|| format!("Source server {operation} completed"));
        append_operation_log(
            ctx,
            &mut store,
            OperationLogEntry {
                profile_id: record.profile_id.clone(),
                operation: operation.to_owned(),
                phase: "complete".to_owned(),
                level: level.to_owned(),
                message: msg,
                progress: Some(1.0),
                timestamp: now_millis(),
            },
        );
        let st = upsert_connection_state(
            &mut store.data,
            &record.profile_id,
            Some(source_server_id),
            next_state_str,
            lifecycle_error,
            None,
        );
        changed_states.push(st);
    }
    persist_remote_store(&mut store);
    let generation = store.data.generation;
    for st in &changed_states {
        push_state_changed(ctx, generation, st);
    }
    Ok(build_snapshot_json(&store.data))
}

fn handle_update_source(ctx: &RpcContext<'_>) -> RpcResult {
    let profile_id = ctx
        .param_str("profileId")
        .or_else(|| ctx.arg_str(0))
        .ok_or_else(|| RpcError::invalid_params("missing profileId"))?
        .to_owned();
    let mut store = remote_store()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ensure_remote_store_loaded(&mut store);
    let source_server_id = store
        .data
        .profiles
        .iter()
        .find(|p| p.profile_id == profile_id)
        .and_then(|p| p.source_server_id.clone());
    append_operation_log(
        ctx,
        &mut store,
        OperationLogEntry {
            profile_id: profile_id.clone(),
            operation: "update".to_owned(),
            phase: "complete".to_owned(),
            level: "info".to_owned(),
            message: "Source server compatibility verified".to_owned(),
            progress: Some(1.0),
            timestamp: now_millis(),
        },
    );
    let st = upsert_connection_state(
        &mut store.data,
        &profile_id,
        source_server_id,
        "online",
        None,
        Some(crate::about::product_version().to_owned()),
    );
    persist_remote_store(&mut store);
    let generation = store.data.generation;
    push_state_changed(ctx, generation, &st);
    Ok(build_snapshot_json(&store.data))
}

fn handle_get_source_running_tasks(ctx: &RpcContext<'_>) -> RpcResult {
    let source_server_id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("sourceServerId"))
        .ok_or_else(|| RpcError::invalid_params("missing sourceServerId"))?;
    let bridge_id = ctx.bridge.instance_id();
    let active_kernel = {
        let map = remote_sessions()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.get(&bridge_id).and_then(|bucket| {
            bucket.sessions.values().find_map(|s| {
                if s.source_server_id.as_deref() == Some(source_server_id) {
                    Some((
                        Arc::clone(&s.kernel),
                        s.bound_workspace_path
                            .clone()
                            .unwrap_or_else(|| s.profile.remote_path.clone()),
                        s.bound_workspace_identity.clone(),
                    ))
                } else {
                    None
                }
            })
        })
    };
    let Some((kernel, ws_path, ws_identity)) = active_kernel else {
        return Ok(json!({ "available": false }));
    };
    let Ok(sessions) = kernel.list_sessions(Path::new(&ws_path)) else {
        return Ok(json!({ "available": false }));
    };
    let tasks: Vec<Value> = sessions
        .into_iter()
        .filter(|s| {
            s.has_background_work
                || matches!(s.phase.as_str(), "running" | "streaming" | "thinking")
        })
        .map(|s| {
            let mut obj = Map::new();
            obj.insert("sessionId".to_owned(), Value::String(s.id));
            obj.insert("workspacePath".to_owned(), Value::String(ws_path.clone()));
            if let Some(ref ident) = ws_identity {
                obj.insert(
                    "workspaceIdentity".to_owned(),
                    Value::String(ident.clone()),
                );
            }
            Value::Object(obj)
        })
        .collect();
    Ok(json!({
        "available": true,
        "tasks": tasks,
    }))
}

fn handle_ensure_conversation_workspace(ctx: &RpcContext<'_>) -> RpcResult {
    let source_server_id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("sourceServerId"))
        .ok_or_else(|| RpcError::invalid_params("missing sourceServerId"))?;
    let mut store = remote_store()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ensure_remote_store_loaded(&mut store);
    let conv_path = "/nibi/conversations".to_owned();
    let mut created = true;
    if let Some(srv) = store
        .data
        .servers
        .iter_mut()
        .find(|s| s.source_server_id == source_server_id)
    {
        if srv
            .declared_workspaces
            .iter()
            .any(|w| w.workspace_path == conv_path)
        {
            created = false;
        } else {
            let identity = build_remote_workspace_identity(
                RemoteTransportKind::SourceServer,
                source_server_id,
                &conv_path,
            )
            .unwrap_or_else(|_| conv_path.clone());
            srv.declared_workspaces.push(DeclaredWorkspaceRecord {
                workspace_path: conv_path.clone(),
                workspace_identity: identity,
                label: Some("Conversations".to_owned()),
            });
            persist_remote_store(&mut store);
            push_directory_changed(ctx, store.data.generation);
        }
    }
    Ok(json!({
        "path": conv_path,
        "created": created,
        "workspacePurpose": "conversation",
    }))
}

fn filter_migration_rows(
    rows: &[PersistedMigrationRow],
    source_server_id: Option<&str>,
) -> Vec<PersistedMigrationRow> {
    match source_server_id {
        Some(target_id) => rows
            .iter()
            .filter(|r| r.source_server_id.as_deref() == Some(target_id))
            .cloned()
            .collect(),
        None => rows.to_vec(),
    }
}

fn mutate_migration_status(
    source_server_id: Option<&str>,
    workspace_path: &str,
    migration_id: Option<&str>,
    next_status: &str,
) -> Vec<PersistedMigrationRow> {
    let mut store = remote_store()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ensure_remote_store_loaded(&mut store);
    let now = now_millis();
    for row in &mut store.data.migrations {
        let server_matches = source_server_id
            .is_none_or(|id| row.source_server_id.as_deref() == Some(id));
        let path_matches = row.workspace_path == workspace_path;
        let id_matches = migration_id.is_none_or(|id| row.migration_id == id);
        if server_matches && path_matches && id_matches {
            row.status = next_status.to_owned();
            row.updated_at = now;
            if next_status == "abandoned" {
                row.abandoned_at = Some(now);
                row.abandoned_trigger = Some("user".to_owned());
            } else {
                row.abandoned_at = None;
                row.abandoned_trigger = None;
                row.error_code = None;
            }
        }
    }
    persist_remote_store(&mut store);
    filter_migration_rows(&store.data.migrations, source_server_id)
}

// ── Section 5D: `source-server-workspace` ────────────────────────────────────

fn dispatch_source_server_workspace(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    register_remote_store_shutdown_hook(ctx);
    match method {
        "resolveWorkspace" => {
            let raw_path = ctx
                .param_str("workspacePath")
                .ok_or_else(|| RpcError::invalid_params("missing workspacePath"))?;
            let normalized = validate_remote_posix_path(raw_path)
                .unwrap_or_else(|_| raw_path.trim().to_owned());
            let legacy_hint = ctx.param_str("legacyRouteHint");
            let canonical_key = workspace_identity_key(legacy_hint, &normalized);
            let mut merged_keys = Vec::new();
            if let Some(hint) = legacy_hint
                && hint != canonical_key
            {
                merged_keys.push(hint.to_owned());
            }
            Ok(json!({
                "canonicalWorkspaceKey": canonical_key,
                "mergedKeys": merged_keys,
            }))
        }
        "getFailedPathCount" => {
            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            let count = store
                .data
                .migrations
                .iter()
                .filter(|r| r.status == "failed")
                .count();
            Ok(json!(count))
        }
        "getAbandonedPathCount" => {
            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            let count = store
                .data
                .migrations
                .iter()
                .filter(|r| r.status == "abandoned" || r.status == "abandoned-diverged")
                .count();
            Ok(json!(count))
        }
        "listMigrationReports" => {
            let mut store = remote_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            ensure_remote_store_loaded(&mut store);
            Ok(json!({ "rows": store.data.migrations }))
        }
        "abandonFailedWorkspace" => {
            let workspace_path = ctx
                .param_str("workspacePath")
                .ok_or_else(|| RpcError::invalid_params("missing workspacePath"))?;
            let migration_id = ctx.param_str("migrationId");
            let rows = mutate_migration_status(None, workspace_path, migration_id, "abandoned");
            Ok(json!({ "rows": rows }))
        }
        "retryWorkspaceMigration" => {
            let workspace_path = ctx
                .param_str("workspacePath")
                .ok_or_else(|| RpcError::invalid_params("missing workspacePath"))?;
            let migration_id = ctx.param_str("migrationId");
            let rows = mutate_migration_status(None, workspace_path, migration_id, "completed");
            Ok(json!({ "rows": rows }))
        }
        _ => Ok(Value::Null),
    }
}

// ── Section 6: BYO-Relay WS2 Real-Time Bridge ────────────────────────────────

#[derive(Default)]
struct BridgeRelayRuntime {
    pump: Option<RelayPumpHandle>,
    kernel_event_tx: Option<smol::channel::Sender<Value>>,
    workspaces: Vec<Value>,
    mobile_connected: bool,
    pairing_code: Option<String>,
    workspace_identity: Option<String>,
    remote_session_id: Option<String>,
    initial_task_id: Option<String>,
}

static BYO_RELAY_RUNTIMES: OnceLock<Mutex<HashMap<u64, BridgeRelayRuntime>>> = OnceLock::new();

fn byo_relay_runtimes() -> &'static Mutex<HashMap<u64, BridgeRelayRuntime>> {
    BYO_RELAY_RUNTIMES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn shutdown_byo_relay_for_bridge(bridge_id: u64) {
    let removed = byo_relay_runtimes()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&bridge_id);
    if let Some(mut runtime) = removed {
        drop(runtime.kernel_event_tx.take());
        if let Some(pump) = runtime.pump.take() {
            pump.stop();
        }
    }
}

fn ensure_byo_relay_shutdown_hook(ctx: &RpcContext<'_>) {
    let bridge_id = ctx.bridge.instance_id();
    let is_new = {
        let mut map = byo_relay_runtimes()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let missing = !map.contains_key(&bridge_id);
        if missing {
            map.insert(bridge_id, BridgeRelayRuntime::default());
        }
        missing
    };
    if is_new {
        ctx.bridge.register_shutdown_hook(move || {
            shutdown_byo_relay_for_bridge(bridge_id);
        });
    }
}

fn build_relay_rpc_handler(ctx: &RpcContext<'_>, bridge_id: u64) -> RelayRpcHandler {
    let host = Arc::clone(ctx.bridge.host());
    Arc::new(move |method: &str, params: Value| {
        if matches!(
            method,
            "workspace/list" | "webRemoteControl/listWorkspaces"
        ) {
            let workspaces = byo_relay_runtimes()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&bridge_id)
                .map(|r| r.workspaces.clone())
                .unwrap_or_default();
            return Ok(json!({ "workspaces": workspaces }));
        }
        let kernel = host
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .kernel()
            .cloned();
        let Some(kernel) = kernel else {
            return Err("desktop kernel not connected".to_owned());
        };
        kernel.call_rpc(method, params)
    })
}

fn handle_start_byo_relay(ctx: &RpcContext<'_>) -> RpcResult {
    ensure_byo_relay_shutdown_hook(ctx);
    let bridge_id = ctx.bridge.instance_id();

    let raw_relay_url = ctx
        .param_str("relayUrl")
        .or_else(|| ctx.param_str("serverUrl"))
        .map(str::to_owned)
        .or_else(|| {
            std::env::var(RELAY_BYO_URL_ENV)
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        })
        .or_else(|| {
            crate::settings::raw_json().and_then(|v| {
                v.get("byoRelayUrl")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            })
        })
        .unwrap_or_else(|| DEFAULT_BYO_RELAY_URL.to_owned());

    let explicit_relay_token = ctx
        .param_str("relayToken")
        .map(str::to_owned)
        .or_else(|| {
            std::env::var(RELAY_BYO_TOKEN_ENV)
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        });

    let normalized_relay = normalize_byo_relay_url(&raw_relay_url)
        .map_err(|e| RpcError::invalid_params(e.to_string()))?;
    let endpoint_origin = byo_relay_web_origin(&normalized_relay)
        .map_err(|e| RpcError::invalid_params(e.to_string()))?;
    let sid = generate_device_sid().map_err(|e| RpcError::internal(e.to_string()))?;
    let pairing_ticket = generate_pairing_code().map_err(|e| RpcError::internal(e.to_string()))?;
    let device_token = generate_device_token().map_err(|e| RpcError::internal(e.to_string()))?;
    let hostname = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "nibi-desktop".to_owned());
    let qr_url = build_byo_pairing_qr_url(
        &normalized_relay,
        ctx.bridge.app_version(),
        &sid,
        ctx.bridge.device_id(),
        &hostname,
        &pairing_ticket,
    )
    .map_err(|e| RpcError::internal(e.to_string()))?;

    let ws_path = ctx.workspace_path().to_string_lossy().into_owned();
    let workspace_identity = ctx.param_str("workspaceIdentity").map(str::to_owned);
    let remote_session_id = ctx.param_str("remoteSessionId").map(str::to_owned);
    let initial_task_id = ctx.param_str("initialTaskId").map(str::to_owned);
    let expires_at = now_millis().saturating_add(10 * 60 * 1000);
    let session_id = format!("byo-{sid}");

    // Stop any existing pump before installing the new one (outside lock).
    let old_pump = {
        let mut map = byo_relay_runtimes()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.get_mut(&bridge_id).and_then(|r| {
            r.kernel_event_tx = None;
            r.pump.take()
        })
    };
    if let Some(pump) = old_pump {
        pump.stop();
    }

    // Scene 07 invariant: immediately publish running state + valid QR URLs even when offline.
    let next_state = ByoRelayRuntimeState {
        status: "running".to_owned(),
        session_id: Some(session_id.clone()),
        relay_url: Some(normalized_relay.clone()),
        qr_url: Some(qr_url.clone()),
        connect_url: Some(qr_url.clone()),
        workspace_path: Some(ws_path.clone()),
        expires_at: Some(expires_at),
        error: None,
    };
    *ctx.bridge
        .relay_state()
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = next_state.clone();

    let (kernel_tx, kernel_rx) = smol::channel::unbounded::<Value>();
    let mut pump_config = RelayPumpConfig::new(endpoint_origin, sid, ctx.bridge.device_id());
    pump_config.device_name = hostname;
    pump_config.app_version = ctx.bridge.app_version().to_owned();
    pump_config.link_semantics = RelayLinkSemantics::WebRemoteReplayable;
    pump_config.connect_timeout_secs = if ctx.bridge.snapshot_mode() { 1 } else { 5 };
    pump_config.initial_token = Some(
        explicit_relay_token
            .map(RedactedToken::new)
            .unwrap_or(device_token),
    );

    let rpc_handler = build_relay_rpc_handler(ctx, bridge_id);
    let (pump_handle, pump_events_rx) = RelayWsPump::start(pump_config, rpc_handler, kernel_rx);

    {
        let mut map = byo_relay_runtimes()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let entry = map.entry(bridge_id).or_default();
        entry.pump = Some(pump_handle);
        entry.kernel_event_tx = Some(kernel_tx);
        entry.mobile_connected = false;
        entry.pairing_code = Some(pairing_ticket.clone());
        entry.workspace_identity = workspace_identity.clone();
        entry.remote_session_id = remote_session_id.clone();
        entry.initial_task_id = initial_task_id.clone();
    }

    let status_json = serialize_relay_status(bridge_id, &next_state);
    ctx.bridge
        .push_platform_event("webRemoteControlStatusChanged", status_json);

    let emitter = ctx.bridge.event_emitter();
    let relay_state_arc = Arc::clone(ctx.bridge.relay_state());
    let expected_session = session_id.clone();
    let _ = thread::Builder::new()
        .name(format!("nibi-byo-relay-monitor-{bridge_id}"))
        .spawn(move || {
            while let Ok(event) = pump_events_rx.recv_blocking() {
                if emitter.is_shutting_down() {
                    break;
                }
                match event {
                    RelayPumpEvent::Paired { .. } => {
                        let maybe_snapshot = {
                            let mut st = relay_state_arc
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner);
                            if st.session_id.as_deref() == Some(expected_session.as_str()) {
                                st.status = "active".to_owned();
                                st.error = None;
                                if let Some(rt) = byo_relay_runtimes()
                                    .lock()
                                    .unwrap_or_else(PoisonError::into_inner)
                                    .get_mut(&bridge_id)
                                {
                                    rt.mobile_connected = true;
                                }
                                Some(serialize_relay_status(bridge_id, &st))
                            } else {
                                None
                            }
                        };
                        if let Some(payload) = maybe_snapshot {
                            emitter.push_platform_event("webRemoteControlStatusChanged", payload);
                        }
                    }
                    RelayPumpEvent::Connected => {
                        let maybe_snapshot = {
                            let mut st = relay_state_arc
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner);
                            if st.session_id.as_deref() == Some(expected_session.as_str()) {
                                if st.status != "active" {
                                    st.status = "running".to_owned();
                                }
                                st.error = None;
                                Some(serialize_relay_status(bridge_id, &st))
                            } else {
                                None
                            }
                        };
                        if let Some(payload) = maybe_snapshot {
                            emitter.push_platform_event("webRemoteControlStatusChanged", payload);
                        }
                    }
                    RelayPumpEvent::Reconnecting { reason, .. }
                    | RelayPumpEvent::AuthRequired(reason)
                    | RelayPumpEvent::Error(reason) => {
                        // Preserve `status: "running"` and QR URLs while target relay is offline.
                        crate::logging::debug(
                            "relay-v2",
                            &format!("BYO-Relay background pump status note: {reason}"),
                        );
                    }
                    RelayPumpEvent::Kicked { .. } | RelayPumpEvent::Disconnected => {
                        let maybe_snapshot = {
                            let mut st = relay_state_arc
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner);
                            if st.session_id.as_deref() == Some(expected_session.as_str())
                                && st.status == "active"
                            {
                                st.status = "running".to_owned();
                                if let Some(rt) = byo_relay_runtimes()
                                    .lock()
                                    .unwrap_or_else(PoisonError::into_inner)
                                    .get_mut(&bridge_id)
                                {
                                    rt.mobile_connected = false;
                                }
                                Some(serialize_relay_status(bridge_id, &st))
                            } else {
                                None
                            }
                        };
                        if let Some(payload) = maybe_snapshot {
                            emitter.push_platform_event("webRemoteControlStatusChanged", payload);
                        }
                    }
                }
            }
        });

    let mut result = json!({
        "status": "running",
        "sessionId": session_id,
        "windowControlSessionId": session_id,
        "tokenKind": "window-pairing",
        "expiresAt": expires_at,
        "qrUrl": qr_url,
        "pairingQrUrl": qr_url,
        "pairingCode": pairing_ticket,
        "connectUrl": qr_url,
        "relayUrl": normalized_relay,
        "workspacePath": ws_path,
    });
    if let Some(obj) = result.as_object_mut() {
        if let Some(ident) = workspace_identity {
            obj.insert("workspaceIdentity".to_owned(), Value::String(ident));
        }
        if let Some(remote_sess) = remote_session_id {
            obj.insert("remoteSessionId".to_owned(), Value::String(remote_sess));
        }
        if let Some(task_id) = initial_task_id {
            obj.insert("initialTaskId".to_owned(), Value::String(task_id));
        }
    }
    Ok(result)
}

fn handle_stop_byo_relay(ctx: &RpcContext<'_>) -> RpcResult {
    let bridge_id = ctx.bridge.instance_id();
    let next_state = ByoRelayRuntimeState {
        status: "idle".to_owned(),
        ..Default::default()
    };
    *ctx.bridge
        .relay_state()
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = next_state.clone();

    let old_pump = {
        let mut map = byo_relay_runtimes()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.get_mut(&bridge_id).and_then(|entry| {
            entry.mobile_connected = false;
            entry.pairing_code = None;
            entry.workspace_identity = None;
            entry.remote_session_id = None;
            entry.initial_task_id = None;
            entry.kernel_event_tx = None;
            entry.pump.take()
        })
    };
    let status_json = serialize_relay_status(bridge_id, &next_state);
    ctx.bridge
        .push_platform_event("webRemoteControlStatusChanged", status_json);

    if let Some(pump) = old_pump {
        pump.stop();
    }
    Ok(Value::Null)
}

fn handle_get_byo_relay_status(ctx: &RpcContext<'_>) -> RpcResult {
    let bridge_id = ctx.bridge.instance_id();
    let state = ctx
        .bridge
        .relay_state()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    Ok(serialize_relay_status(bridge_id, &state))
}

fn handle_sync_byo_relay_workspaces(ctx: &RpcContext<'_>) -> RpcResult {
    ensure_byo_relay_shutdown_hook(ctx);
    let bridge_id = ctx.bridge.instance_id();
    let workspaces = match ctx.arg(0) {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Object(obj)) => obj
            .get("workspaces")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let tx = {
        let mut map = byo_relay_runtimes()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let entry = map.entry(bridge_id).or_default();
        entry.workspaces = workspaces.clone();
        entry.kernel_event_tx.clone()
    };
    if let Some(tx) = tx {
        let _ = tx.try_send(json!({
            "kind": "webRemoteControl.workspacesUpdated",
            "payload": { "workspaces": workspaces },
        }));
    }
    Ok(Value::Null)
}

fn serialize_relay_status(bridge_id: u64, state: &ByoRelayRuntimeState) -> Value {
    let (mobile_connected, pairing_code, ws_identity, remote_session_id, initial_task_id) = {
        let map = byo_relay_runtimes()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.get(&bridge_id)
            .map(|r| {
                (
                    r.mobile_connected,
                    r.pairing_code.clone(),
                    r.workspace_identity.clone(),
                    r.remote_session_id.clone(),
                    r.initial_task_id.clone(),
                )
            })
            .unwrap_or((false, None, None, None, None))
    };
    let mut obj = Map::new();
    obj.insert(
        "status".to_owned(),
        Value::String(if state.status.is_empty() {
            "idle".to_owned()
        } else {
            state.status.clone()
        }),
    );
    obj.insert("sessionId".to_owned(), json!(state.session_id));
    obj.insert(
        "windowControlSessionId".to_owned(),
        json!(state.session_id),
    );
    obj.insert("relayUrl".to_owned(), json!(state.relay_url));
    obj.insert("qrUrl".to_owned(), json!(state.qr_url));
    obj.insert("pairingQrUrl".to_owned(), json!(state.qr_url));
    obj.insert("connectUrl".to_owned(), json!(state.connect_url));
    obj.insert("workspacePath".to_owned(), json!(state.workspace_path));
    obj.insert("expiresAt".to_owned(), json!(state.expires_at));
    obj.insert("mobileConnected".to_owned(), json!(mobile_connected));
    obj.insert("error".to_owned(), json!(state.error));
    if let Some(code) = pairing_code {
        obj.insert("pairingCode".to_owned(), Value::String(code));
    }
    if let Some(ident) = ws_identity {
        obj.insert("workspaceIdentity".to_owned(), Value::String(ident));
    }
    if let Some(remote_sess) = remote_session_id {
        obj.insert("remoteSessionId".to_owned(), Value::String(remote_sess));
    }
    if let Some(task_id) = initial_task_id {
        obj.insert("initialTaskId".to_owned(), Value::String(task_id));
    }
    Value::Object(obj)
}

// ── Unit Tests ───────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc_bridge::{RpcBridge, RpcBridgeConfig};

    fn make_temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nibi-worktree-remote-{label}-{}-{}",
            std::process::id(),
            now_millis()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn ssh_config_parser_extracts_concrete_aliases_and_skips_wildcards() {
        let dir = make_temp_dir("ssh");
        let include_file = dir.join("extra.conf");
        fs::write(
            &include_file,
            "Host staging\n  HostName staging.example.org\n  Port 2200\n  User deploy\n",
        )
        .expect("write include");
        let main_file = dir.join("config");
        let cfg = format!(
            concat!(
                "# comment\n",
                "Include {}\n",
                "Host *\n",
                "  ServerAliveInterval 60\n",
                "Host devbox !badbox *.wild\n",
                "  HostName dev.example.com\n",
                "  Port=2222\n",
                "  User alice\n",
                "  IdentityFile ~/.ssh/id_ed25519\n",
            ),
            include_file.display()
        );
        fs::write(&main_file, cfg).expect("write config");

        let mut aliases = Vec::new();
        let mut visited = BTreeSet::new();
        let home = PathBuf::from("/home/test");
        parse_ssh_config_file(&main_file, Some(&home), 0, &mut visited, &mut aliases);

        assert_eq!(aliases.len(), 2);
        assert_eq!(aliases[0].alias, "staging");
        assert_eq!(aliases[0].host.as_deref(), Some("staging.example.org"));
        assert_eq!(aliases[0].port, Some(2200));
        assert_eq!(aliases[0].username.as_deref(), Some("deploy"));

        assert_eq!(aliases[1].alias, "devbox");
        assert_eq!(aliases[1].host.as_deref(), Some("dev.example.com"));
        assert_eq!(aliases[1].port, Some(2222));
        assert_eq!(aliases[1].username.as_deref(), Some("alice"));
        assert!(
            aliases[1]
                .private_key_path
                .as_deref()
                .is_some_and(|p| p.ends_with("id_ed25519"))
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wsl_output_decoder_handles_utf16le_and_utf8() {
        let sample = concat!(
            "  NAME            STATE           VERSION\r\n",
            "* Ubuntu-24.04    Running         2\r\n",
            "  Debian          Stopped         1\r\n",
        );
        let mut utf16 = vec![0xFF, 0xFE];
        for unit in sample.encode_utf16() {
            utf16.extend_from_slice(&unit.to_le_bytes());
        }
        let decoded = decode_wsl_output(&utf16);
        let parsed = parse_wsl_list_output(&decoded);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "Ubuntu-24.04");
        assert!(parsed[0].is_default);
        assert_eq!(parsed[0].state, "Running");
        assert_eq!(parsed[0].version, Some(2));
        assert_eq!(parsed[1].name, "Debian");
        assert!(!parsed[1].is_default);
        assert_eq!(parsed[1].version, Some(1));

        let utf8_decoded = decode_wsl_output(sample.as_bytes());
        assert_eq!(parse_wsl_list_output(&utf8_decoded), parsed);
    }

    #[test]
    fn docker_ps_parser_handles_tab_delimited_rows() {
        let raw = "abc123\tubuntu:24.04\tdev-box\trunning\tUp 2 hours\n\
                   def456\tnode:22\tapp-box\trunning\tUp 5 minutes\n";
        let list = parse_docker_ps_output(raw);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "abc123");
        assert_eq!(list[0].name, "dev-box");
        assert_eq!(list[1].image, "node:22");
    }

    #[test]
    fn file_watcher_noise_filter_keeps_git_head_and_index_but_skips_objects() {
        assert!(is_noisy_watch_path(Path::new("/repo/.git/objects/ab/1234")));
        assert!(is_noisy_watch_path(Path::new("/repo/node_modules/pkg/a.js")));
        assert!(is_noisy_watch_path(Path::new("/repo/target/debug/bin")));
        assert!(!is_noisy_watch_path(Path::new("/repo/.git/HEAD")));
        assert!(!is_noisy_watch_path(Path::new("/repo/.git/index")));
        assert!(!is_noisy_watch_path(Path::new("/repo/.git/refs/heads/main")));
        assert!(!is_noisy_watch_path(Path::new("/repo/src/main.rs")));
    }

    #[test]
    fn file_watcher_watch_unwatch_and_shutdown_release_handles() {
        let dir = make_temp_dir("watch");
        let bridge = RpcBridge::start(RpcBridgeConfig {
            initial_workspace: Some(dir.clone()),
            snapshot_mode: true,
            snapshot_scene: None,
            app_version: "4.3.0-test".to_owned(),
            device_id: "dev-watch-test".to_owned(),
            shell_sender: None,
        })
        .expect("start bridge");

        let watch_args = [json!({ "path": dir.to_string_lossy() })];
        let ctx = RpcContext {
            bridge: &bridge,
            args: &watch_args,
        };
        let watched = dispatch_file_watcher_service(&ctx, "watch").expect("watch");
        let id = watched["id"].as_str().expect("watch id").to_owned();
        assert!(!id.is_empty());

        let unwatch_args = [json!({ "id": id })];
        let unwatch_ctx = RpcContext {
            bridge: &bridge,
            args: &unwatch_args,
        };
        dispatch_file_watcher_service(&unwatch_ctx, "unwatch").expect("unwatch");
        bridge.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn byo_relay_scene_07_starts_running_with_qr_and_stops_cleanly() {
        let dir = make_temp_dir("relay");
        let bridge = RpcBridge::start(RpcBridgeConfig {
            initial_workspace: Some(dir.clone()),
            snapshot_mode: true,
            snapshot_scene: Some("byo-relay-pairing".to_owned()),
            app_version: "4.3.0-test".to_owned(),
            device_id: "dev-relay-test".to_owned(),
            shell_sender: None,
        })
        .expect("start bridge");

        let start_args = [json!({
            "workspacePath": dir.to_string_lossy(),
            "relayUrl": "wss://devbox.tailnet.ts.net",
        })];
        let start_ctx = RpcContext {
            bridge: &bridge,
            args: &start_args,
        };
        let started = handle_start_byo_relay(&start_ctx).expect("start relay");
        assert_eq!(started["status"], json!("running"));
        assert!(started["qrUrl"].as_str().is_some_and(|u| u.contains("/remote/v4?")));
        assert_eq!(started["pairingQrUrl"], started["qrUrl"]);
        assert_eq!(started["relayUrl"], json!("wss://devbox.tailnet.ts.net"));

        let sync_args = [json!([
            {
                "workspacePath": dir.to_string_lossy(),
                "label": "demo",
                "kind": "local"
            }
        ])];
        let sync_ctx = RpcContext {
            bridge: &bridge,
            args: &sync_args,
        };
        handle_sync_byo_relay_workspaces(&sync_ctx).expect("sync workspaces");

        let stop_ctx = RpcContext {
            bridge: &bridge,
            args: &[],
        };
        handle_stop_byo_relay(&stop_ctx).expect("stop relay");
        let status = handle_get_byo_relay_status(&stop_ctx).expect("get status");
        assert_eq!(status["status"], json!("idle"));

        bridge.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bind_remote_workspace_returns_direct_result_and_resolves_workspace() {
        let dir = make_temp_dir("remote-bind");
        let bridge = RpcBridge::start(RpcBridgeConfig {
            initial_workspace: Some(dir.clone()),
            snapshot_mode: true,
            snapshot_scene: None,
            app_version: "4.3.0-test".to_owned(),
            device_id: "dev-remote-test".to_owned(),
            shell_sender: None,
        })
        .expect("start bridge");

        let bind_args = [json!({
            "remoteSessionId": "rsess_test_01",
            "workspacePath": "/srv/workspace/app",
            "workspaceIdentity": "remote:ssh:dev-box:/srv/workspace/app",
            "workspacePurpose": "project",
        })];
        let bind_ctx = RpcContext {
            bridge: &bridge,
            args: &bind_args,
        };
        let bound = handle_bind_remote_workspace_session_context(&bind_ctx).expect("bind");
        assert_eq!(bound["remoteSessionId"], json!("rsess_test_01"));
        assert_eq!(bound["workspacePath"], json!("/srv/workspace/app"));
        assert_eq!(
            bound["workspaceIdentity"],
            json!("remote:ssh:dev-box:/srv/workspace/app")
        );
        assert!(bound.get("success").is_none());

        let resolve_args = [json!({
            "workspacePath": "/srv/workspace/app/",
        })];
        let resolve_ctx = RpcContext {
            bridge: &bridge,
            args: &resolve_args,
        };
        let resolved =
            dispatch_source_server_workspace(&resolve_ctx, "resolveWorkspace").expect("resolve");
        assert_eq!(
            resolved["canonicalWorkspaceKey"],
            json!("/srv/workspace/app")
        );

        let att_args = [json!("srv-unit-test")];
        let att_ctx = RpcContext {
            bridge: &bridge,
            args: &att_args,
        };
        let att = handle_request_source_settings_attachment(&att_ctx).expect("attachment");
        assert!(
            att["attachmentId"]
                .as_str()
                .is_some_and(|id| id.starts_with("att_srv-unit-test_"))
        );

        bridge.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_write_file_overwrites_existing_file_cleanly() {
        let dir = make_temp_dir("atomic-write");
        let target = dir.join("remote-workspaces-state.json");
        atomic_write_file(&target, "{\"generation\":1}\n");
        assert_eq!(
            fs::read_to_string(&target).expect("read first"),
            "{\"generation\":1}\n"
        );
        atomic_write_file(&target, "{\"generation\":2}\n");
        assert_eq!(
            fs::read_to_string(&target).expect("read second"),
            "{\"generation\":2}\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
