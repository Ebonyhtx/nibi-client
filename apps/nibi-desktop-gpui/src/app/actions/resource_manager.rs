//! 资源管理器动作（W2-10 / AC-P1-11）：后台进程采样、存储扫描/清理、网络捕获轮换与进程终止。

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::app::resource_manager_view::{NETWORK_PAGE_SIZE, ResourceManagerTab};
use crate::app::*;
use crate::paths::ShellPaths;
use crate::resource_monitor;
use crate::storage_catalog::{
    self, StorageCategoryId, StorageCleanability, StorageRootId, StorageScanStatus,
    StorageUsageSnapshot, cleanability, format_storage_bytes,
};

impl NibiDesktopApp {
    fn notify_kernel_network_capture(&self, capture_id: Option<&str>) {
        if let Some(client) = self.kernel.as_ref() {
            client.notify("process/networkCapture", json!({ "captureId": capture_id }));
        }
    }

    pub(in crate::app) fn open_resource_manager(&mut self, cx: &mut Context<Self>) {
        self.resource_manager.open = true;
        self.resource_manager.tab = ResourceManagerTab::Processes;
        self.resource_manager.snapshot = None;
        self.resource_manager.terminate_confirm = None;
        self.resource_manager.terminate_notice = None;
        self.resource_manager.terminate_error = None;
        self.resource_manager.storage_error = None;
        self.resource_manager.storage_notice = None;
        self.resource_manager.storage_clean_confirm = None;
        self.resource_manager.storage_cleaning = false;
        self.resource_manager.network_filter = None;
        self.resource_manager.network_page = 0;
        self.resource_manager.network_notice = None;
        let capture_id = resource_monitor::capture_id_for_now();
        resource_monitor::start_network_capture(&capture_id);
        self.resource_manager.network_snapshot = resource_monitor::network_capture_snapshot().ok();
        self.resource_manager.network_capture_id = Some(capture_id.clone());
        self.notify_kernel_network_capture(Some(&capture_id));
        self.resource_manager.poll_generation =
            self.resource_manager.poll_generation.wrapping_add(1);
        let generation = self.resource_manager.poll_generation;
        self.spawn_resource_manager_poll(generation, cx);
        cx.notify();
    }

    pub(in crate::app) fn close_resource_manager(&mut self, cx: &mut Context<Self>) {
        self.resource_manager.open = false;
        self.resource_manager.poll_generation =
            self.resource_manager.poll_generation.wrapping_add(1);
        if let Some(cancel) = self.resource_manager.storage_scan_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.resource_manager.storage_scanning = false;
        self.resource_manager.storage_clean_confirm = None;
        self.resource_manager.terminate_confirm = None;
        self.notify_kernel_network_capture(None);
        resource_monitor::stop_network_capture();
        self.resource_manager.network_capture_id = None;
        self.resource_manager.network_snapshot = None;
        cx.notify();
    }

    pub(in crate::app) fn select_resource_manager_tab(
        &mut self,
        tab: ResourceManagerTab,
        cx: &mut Context<Self>,
    ) {
        if self.resource_manager.tab == tab {
            if tab == ResourceManagerTab::Network {
                self.refresh_resource_network_snapshot(cx);
            }
            return;
        }
        if self.resource_manager.tab == ResourceManagerTab::Storage {
            self.cancel_resource_storage_scan(cx);
        }
        self.resource_manager.tab = tab;
        self.resource_manager.terminate_confirm = None;
        match tab {
            ResourceManagerTab::Storage => {
                self.resource_manager.storage_clean_confirm = None;
                let needs_scan = self.resource_manager.storage_status.is_none()
                    || self
                        .resource_manager
                        .storage_status
                        .as_ref()
                        .is_some_and(|snapshot| snapshot.status != StorageScanStatus::Complete);
                if needs_scan && !self.resource_manager.storage_scanning {
                    self.refresh_resource_storage(cx);
                }
            }
            ResourceManagerTab::Network => {
                if self.resource_manager.network_capture_id.is_none() {
                    let capture_id = resource_monitor::capture_id_for_now();
                    resource_monitor::start_network_capture(&capture_id);
                    self.resource_manager.network_capture_id = Some(capture_id.clone());
                    self.notify_kernel_network_capture(Some(&capture_id));
                }
                self.refresh_resource_network_snapshot(cx);
            }
            ResourceManagerTab::Processes => {}
        }
        cx.notify();
    }

    fn spawn_resource_manager_poll(&mut self, generation: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let Some(entity) = this.upgrade() else {
                    break;
                };
                type ResourceSampleTask = (
                    Arc<std::sync::Mutex<resource_monitor::ResourceSampler>>,
                    Option<Arc<crate::kernel::KernelClient>>,
                    Option<u32>,
                );
                let mut sample_task: Option<ResourceSampleTask> = None;
                let mut network_active = false;
                let keep_going = entity.update(cx, |app, _cx| {
                    if !app.resource_manager.open
                        || app.resource_manager.poll_generation != generation
                    {
                        return false;
                    }
                    match app.resource_manager.tab {
                        ResourceManagerTab::Processes => {
                            let client = app.kernel.clone();
                            let kernel_pid = client.as_ref().and_then(|client| client.child_pid());
                            sample_task =
                                Some((app.resource_manager.sampler.clone(), client, kernel_pid));
                        }
                        ResourceManagerTab::Network => network_active = true,
                        ResourceManagerTab::Storage => {}
                    }
                    true
                });
                if !keep_going {
                    break;
                }
                if let Some((sampler, client, kernel_pid)) = sample_task {
                    let snapshot = cx
                        .background_executor()
                        .spawn(async move {
                            let processes = client
                                .as_ref()
                                .and_then(|client| client.child_processes().ok())
                                .map(|value| parse_child_processes(&value))
                                .unwrap_or_default();
                            let mut guard =
                                sampler.lock().unwrap_or_else(|poison| poison.into_inner());
                            guard.sample(kernel_pid, &processes)
                        })
                        .await;
                    entity.update(cx, |app, cx| {
                        if app.resource_manager.open
                            && app.resource_manager.poll_generation == generation
                            && app.resource_manager.tab == ResourceManagerTab::Processes
                        {
                            app.resource_manager.snapshot = Some(snapshot);
                            cx.notify();
                        }
                    });
                } else if network_active {
                    entity.update(cx, |app, cx| {
                        if app.resource_manager.open
                            && app.resource_manager.poll_generation == generation
                            && app.resource_manager.tab == ResourceManagerTab::Network
                        {
                            if let Ok(snapshot) = resource_monitor::network_capture_snapshot() {
                                app.resource_manager.network_snapshot = Some(snapshot);
                                app.clamp_resource_network_page();
                            }
                            cx.notify();
                        }
                    });
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        })
        .detach();
    }

    pub(in crate::app) fn request_terminate_process(&mut self, pid: u32, cx: &mut Context<Self>) {
        self.resource_manager.terminate_confirm = Some(pid);
        self.resource_manager.terminate_notice = None;
        self.resource_manager.terminate_error = None;
        cx.notify();
    }

    pub(in crate::app) fn cancel_terminate_process(&mut self, cx: &mut Context<Self>) {
        self.resource_manager.terminate_confirm = None;
        cx.notify();
    }

    pub(in crate::app) fn confirm_terminate_process(&mut self, pid: u32, cx: &mut Context<Self>) {
        if self.resource_manager.terminate_confirm != Some(pid) {
            return;
        }
        self.resource_manager.terminate_confirm = None;
        let Some(snapshot) = self.resource_manager.snapshot.as_ref() else {
            self.resource_manager.terminate_error =
                Some("尚未完成进程采样，无法终止该进程。".to_owned());
            cx.notify();
            return;
        };
        let observed: HashSet<u32> = snapshot
            .processes
            .iter()
            .map(|process| process.pid)
            .collect();
        let mut protected = vec![std::process::id()];
        if let Some(kernel_pid) = self.kernel.as_ref().and_then(|client| client.child_pid()) {
            protected.push(kernel_pid);
        }
        if let Err(error) = resource_monitor::validate_terminate_target(pid, &protected, &observed)
        {
            self.resource_manager.terminate_error = Some(error);
            cx.notify();
            return;
        }
        self.resource_manager.terminate_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { resource_monitor::terminate_process(pid) })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                match result {
                    Ok(()) => {
                        app.resource_manager.terminate_notice =
                            Some(format!("已请求终止进程 {pid}。"));
                        app.resource_manager.terminate_error = None;
                    }
                    Err(error) => {
                        app.resource_manager.terminate_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn refresh_resource_storage(&mut self, cx: &mut Context<Self>) {
        if self.resource_manager.storage_cleaning {
            return;
        }
        if let Some(previous) = self.resource_manager.storage_scan_cancel.take() {
            previous.store(true, Ordering::Relaxed);
        }
        let Some(paths) = ShellPaths::resolve() else {
            self.resource_manager.storage_error =
                Some("无法解析用户目录（HOME/USERPROFILE 未设置）。".to_owned());
            self.resource_manager.storage_scanning = false;
            cx.notify();
            return;
        };
        let roots = storage_catalog::resolve_storage_roots(paths.home(), paths.data_base());
        let now_ms = resource_monitor::now_ms();
        self.resource_manager.storage_scan_generation = self
            .resource_manager
            .storage_scan_generation
            .wrapping_add(1);
        let generation = self.resource_manager.storage_scan_generation;
        let job_id = format!("storage-scan-{}-{}", std::process::id(), generation);
        let cancel = Arc::new(AtomicBool::new(false));
        self.resource_manager.storage_scan_cancel = Some(cancel.clone());
        self.resource_manager.storage_scanning = true;
        self.resource_manager.storage_error = None;
        self.resource_manager.storage_notice = None;
        self.resource_manager.storage_clean_confirm = None;
        let (sender, receiver) = smol::channel::unbounded::<StorageUsageSnapshot>();
        let spawn_result = std::thread::Builder::new()
            .name("nibi-storage-scan".to_owned())
            .spawn(move || {
                storage_catalog::run_storage_scan(
                    &roots,
                    &job_id,
                    now_ms,
                    cancel.as_ref(),
                    |snapshot| {
                        let _ = sender.try_send(snapshot.clone());
                    },
                    Duration::from_millis(300),
                );
            });
        if let Err(error) = spawn_result {
            self.resource_manager.storage_scanning = false;
            self.resource_manager.storage_scan_cancel = None;
            self.resource_manager.storage_error = Some(format!("启动存储扫描失败：{error}"));
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            while let Ok(snapshot) = receiver.recv().await {
                let Some(entity) = this.upgrade() else {
                    break;
                };
                let final_status = snapshot.status;
                entity.update(cx, |app, cx| {
                    if !app.resource_manager.open
                        || app.resource_manager.storage_scan_generation != generation
                    {
                        return;
                    }
                    app.resource_manager.storage_status = Some(snapshot);
                    if final_status != StorageScanStatus::Scanning {
                        app.resource_manager.storage_scanning = false;
                        app.resource_manager.storage_scan_cancel = None;
                    }
                    if app.resource_manager.storage_selected_root.is_none()
                        && let Some(root) = app
                            .resource_manager
                            .storage_status
                            .as_ref()
                            .and_then(|status| status.roots.first())
                    {
                        app.resource_manager.storage_selected_root = Some(root.id);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn cancel_resource_storage_scan(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.resource_manager.storage_scan_cancel.as_ref() {
            cancel.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    pub(in crate::app) fn select_storage_root(
        &mut self,
        root_id: StorageRootId,
        cx: &mut Context<Self>,
    ) {
        self.resource_manager.storage_selected_root = Some(root_id);
        self.resource_manager.storage_selected_category = None;
        self.resource_manager.storage_clean_confirm = None;
        cx.notify();
    }

    pub(in crate::app) fn select_storage_category(
        &mut self,
        category: StorageCategoryId,
        cx: &mut Context<Self>,
    ) {
        self.resource_manager.storage_selected_category = Some(category);
        self.resource_manager.storage_clean_confirm = None;
        cx.notify();
    }

    pub(in crate::app) fn request_storage_clean(
        &mut self,
        category: StorageCategoryId,
        cx: &mut Context<Self>,
    ) {
        if cleanability(category) == StorageCleanability::None
            || self.resource_manager.storage_cleaning
        {
            return;
        }
        self.resource_manager.storage_clean_confirm = Some(category);
        self.resource_manager.storage_error = None;
        self.resource_manager.storage_notice = None;
        cx.notify();
    }

    pub(in crate::app) fn cancel_storage_clean(&mut self, cx: &mut Context<Self>) {
        self.resource_manager.storage_clean_confirm = None;
        cx.notify();
    }

    pub(in crate::app) fn confirm_storage_clean(&mut self, cx: &mut Context<Self>) {
        let Some(category) = self.resource_manager.storage_clean_confirm.take() else {
            return;
        };
        if self.resource_manager.storage_cleaning {
            return;
        }
        if cleanability(category) == StorageCleanability::None {
            self.resource_manager.storage_error = Some("该分类受保护，不能清理。".to_owned());
            cx.notify();
            return;
        }
        let Some(paths) = ShellPaths::resolve() else {
            self.resource_manager.storage_error =
                Some("无法解析用户目录（HOME/USERPROFILE 未设置）。".to_owned());
            cx.notify();
            return;
        };
        let status = self.resource_manager.storage_status.as_ref();
        let root_id = self
            .resource_manager
            .storage_selected_root
            .or_else(|| status.and_then(|status| status.roots.first().map(|root| root.id)));
        let Some(root_id) = root_id else {
            self.resource_manager.storage_error = Some("尚未扫描到存储根目录。".to_owned());
            cx.notify();
            return;
        };
        let roots = storage_catalog::resolve_storage_roots(paths.home(), paths.data_base());
        let Some(root_spec) = roots.into_iter().find(|spec| spec.id == root_id) else {
            self.resource_manager.storage_error = Some("找不到存储根目录配置。".to_owned());
            cx.notify();
            return;
        };
        self.resource_manager.storage_cleaning = true;
        self.resource_manager.storage_error = None;
        self.resource_manager.storage_notice = None;
        let now_ms = resource_monitor::now_ms();
        let (sender, receiver) = smol::channel::unbounded::<Result<_, String>>();
        let spawn_result = std::thread::Builder::new()
            .name("nibi-storage-clean".to_owned())
            .spawn(move || {
                let result = storage_catalog::clean_storage_category(&root_spec, category, now_ms);
                let _ = sender.try_send(result);
            });
        if let Err(error) = spawn_result {
            self.resource_manager.storage_cleaning = false;
            self.resource_manager.storage_error = Some(format!("启动清理任务失败：{error}"));
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            let Ok(result) = receiver.recv().await else {
                return;
            };
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.resource_manager.storage_cleaning = false;
                if !app.resource_manager.open {
                    return;
                }
                let zh = app.locale == crate::i18n::Locale::ZhCn;
                match result {
                    Ok(result) => {
                        let notice = format!(
                            "已清理 {}：删除 {} 项，跳过 {} 项，释放 {}",
                            category.label(zh),
                            result.deleted_count,
                            result.skipped_count,
                            format_storage_bytes(result.freed_bytes)
                        );
                        app.resource_manager.storage_notice = Some(notice);
                        app.resource_manager.storage_error = if result.failures.is_empty() {
                            None
                        } else {
                            Some(format!("{} 个路径清理失败。", result.failures.len()))
                        };
                    }
                    Err(error) => {
                        app.resource_manager.storage_error = Some(format!("清理失败：{error}"));
                    }
                }
                app.refresh_resource_storage(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn filtered_network_count(&self) -> usize {
        self.resource_manager
            .network_snapshot
            .as_ref()
            .map(|snapshot| {
                snapshot
                    .records
                    .iter()
                    .filter(|record| {
                        self.resource_manager
                            .network_filter
                            .as_deref()
                            .is_none_or(|filter| record.process_type == filter)
                    })
                    .count()
            })
            .unwrap_or(0)
    }

    fn clamp_resource_network_page(&mut self) {
        let count = self
            .resource_manager
            .network_snapshot
            .as_ref()
            .map(|snapshot| {
                snapshot
                    .records
                    .iter()
                    .filter(|record| {
                        self.resource_manager
                            .network_filter
                            .as_deref()
                            .is_none_or(|filter| record.process_type == filter)
                    })
                    .count()
            })
            .unwrap_or(0);
        let max_page = count
            .saturating_sub(1)
            .checked_div(NETWORK_PAGE_SIZE)
            .unwrap_or(0);
        if self.resource_manager.network_page > max_page {
            self.resource_manager.network_page = max_page;
        }
    }

    pub(in crate::app) fn refresh_resource_network_snapshot(&mut self, cx: &mut Context<Self>) {
        if let Ok(snapshot) = resource_monitor::network_capture_snapshot() {
            self.resource_manager.network_snapshot = Some(snapshot);
            self.clamp_resource_network_page();
        }
        cx.notify();
    }

    pub(in crate::app) fn set_resource_network_filter(
        &mut self,
        filter: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.resource_manager.network_filter = filter;
        self.resource_manager.network_page = 0;
        self.refresh_resource_network_snapshot(cx);
    }

    pub(in crate::app) fn resource_network_page_prev(&mut self, cx: &mut Context<Self>) {
        self.resource_manager.network_page = self.resource_manager.network_page.saturating_sub(1);
        cx.notify();
    }

    pub(in crate::app) fn resource_network_page_next(&mut self, cx: &mut Context<Self>) {
        let count = self.filtered_network_count();
        let total_pages = count.div_ceil(NETWORK_PAGE_SIZE).max(1);
        if self.resource_manager.network_page + 1 < total_pages {
            self.resource_manager.network_page += 1;
        }
        cx.notify();
    }

    pub(in crate::app) fn clear_resource_network(&mut self, cx: &mut Context<Self>) {
        let capture_id = resource_monitor::capture_id_for_now();
        if self.resource_manager.network_capture_id.is_some() {
            resource_monitor::clear_network_capture(&capture_id);
        } else {
            resource_monitor::start_network_capture(&capture_id);
        }
        self.resource_manager.network_capture_id = Some(capture_id.clone());
        self.resource_manager.network_page = 0;
        self.resource_manager.network_notice =
            Some("已清空网络记录，旧批次因 captureId 不一致会被丢弃。".to_owned());
        self.notify_kernel_network_capture(Some(&capture_id));
        self.resource_manager.network_snapshot = resource_monitor::network_capture_snapshot().ok();
        cx.notify();
    }
}
