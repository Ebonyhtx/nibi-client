//! 资源管理器浮层（W2-10 / AC-P1-11）：进程 CPU/内存采样与终止、存储全 catalog 扫描清理、
//! 网络请求捕获列表（过滤/分页/清空）。

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::app::*;
use crate::resource_monitor::{
    NetworkCaptureSnapshot, ResourceSampler, ResourceUsageSnapshot, format_percent,
    format_resource_bytes, group_resource_usage,
};
use crate::storage_catalog::{
    StorageCategoryId, StorageCleanability, StorageRootId, StorageScanStatus, StorageUsageSnapshot,
    format_storage_bytes, group_storage_roots_by_volume,
};
use gpui_kit::component::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;

pub(in crate::app) const NETWORK_PAGE_SIZE: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::app) enum ResourceManagerTab {
    #[default]
    Processes,
    Storage,
    Network,
}

pub(in crate::app) struct ResourceManagerUi {
    pub open: bool,
    pub tab: ResourceManagerTab,
    pub sampler: Arc<Mutex<ResourceSampler>>,
    pub snapshot: Option<ResourceUsageSnapshot>,
    pub poll_generation: u64,
    pub terminate_confirm: Option<u32>,
    pub terminate_notice: Option<String>,
    pub terminate_error: Option<String>,
    pub storage_status: Option<StorageUsageSnapshot>,
    pub storage_scan_generation: u64,
    pub storage_scan_cancel: Option<Arc<AtomicBool>>,
    pub storage_scanning: bool,
    pub storage_selected_root: Option<StorageRootId>,
    pub storage_selected_category: Option<StorageCategoryId>,
    pub storage_clean_confirm: Option<StorageCategoryId>,
    pub storage_cleaning: bool,
    pub storage_notice: Option<String>,
    pub storage_error: Option<String>,
    pub network_capture_id: Option<String>,
    pub network_snapshot: Option<NetworkCaptureSnapshot>,
    pub network_filter: Option<String>,
    pub network_page: usize,
    pub network_notice: Option<String>,
}

impl Default for ResourceManagerUi {
    fn default() -> Self {
        Self {
            open: false,
            tab: ResourceManagerTab::Processes,
            sampler: Arc::new(Mutex::new(ResourceSampler::new())),
            snapshot: None,
            poll_generation: 0,
            terminate_confirm: None,
            terminate_notice: None,
            terminate_error: None,
            storage_status: None,
            storage_scan_generation: 0,
            storage_scan_cancel: None,
            storage_scanning: false,
            storage_selected_root: None,
            storage_selected_category: None,
            storage_clean_confirm: None,
            storage_cleaning: false,
            storage_notice: None,
            storage_error: None,
            network_capture_id: None,
            network_snapshot: None,
            network_filter: None,
            network_page: 0,
            network_notice: None,
        }
    }
}

fn format_utc_clock(ms: i64) -> String {
    let seconds = (ms / 1000).max(0);
    let rem = seconds % 86_400;
    format!(
        "{:02}:{:02}:{:02} UTC",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn network_process_label(process_type: &str, zh: bool) -> &'static str {
    match (process_type, zh) {
        ("main", true) => "主进程",
        ("main", false) => "main",
        ("host", true) => "Host",
        ("host", false) => "host",
        ("renderer", true) => "渲染进程",
        ("renderer", false) => "renderer",
        ("cli", true) => "内核/CLI",
        ("cli", false) => "cli",
        (_, true) => "其它",
        (_, false) => "other",
    }
}

fn storage_cleanability_label(cleanability: StorageCleanability, zh: bool) -> &'static str {
    match (cleanability, zh) {
        (StorageCleanability::Safe, true) => "可安全清理",
        (StorageCleanability::Safe, false) => "Safe to clean",
        (StorageCleanability::Confirm, true) => "清理需确认",
        (StorageCleanability::Confirm, false) => "Confirm before clean",
        (StorageCleanability::None, true) => "受保护",
        (StorageCleanability::None, false) => "Protected",
    }
}

impl NibiDesktopApp {
    fn resource_tab_button(
        &self,
        id: &'static str,
        label: &'static str,
        tab: ResourceManagerTab,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.resource_manager.tab == tab;
        Button::new(id)
            .compact()
            .ghost()
            .label(label)
            .when(active, |button| {
                button
                    .bg(rgb(palette.primary))
                    .text_color(rgb(palette.primary_foreground))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_resource_manager_tab(tab, cx);
            }))
            .into_any_element()
    }

    fn render_resource_processes_tab(
        &self,
        palette: theme::Palette,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut sections: Vec<AnyElement> = Vec::new();
        if let Some(error) = self.resource_manager.terminate_error.as_ref() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        if let Some(notice) = self.resource_manager.terminate_notice.as_ref() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.success))
                    .child(notice.clone())
                    .into_any_element(),
            );
        }
        let Some(snapshot) = self.resource_manager.snapshot.as_ref() else {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "正在采样进程资源…"
                    } else {
                        "Sampling process resources…"
                    })
                    .into_any_element(),
            );
            return sections;
        };
        let system = &snapshot.system;
        let app = &snapshot.app;
        let metrics = [
            (
                if zh { "系统 CPU" } else { "System CPU" },
                format_percent(system.cpu_percent),
            ),
            (
                if zh { "系统内存" } else { "System memory" },
                format!(
                    "{} / {}",
                    format_resource_bytes(system.memory_used_bytes),
                    format_resource_bytes(system.memory_total_bytes)
                ),
            ),
            (
                if zh { "应用 CPU" } else { "App CPU" },
                format_percent(app.cpu_percent),
            ),
            (
                if zh { "应用内存" } else { "App memory" },
                format_resource_bytes(app.memory_bytes),
            ),
            (
                if zh { "逻辑核数" } else { "Logical CPUs" },
                snapshot.logical_cpu_count.max(1).to_string(),
            ),
            (
                if zh { "采样时间" } else { "Sampled" },
                format_utc_clock(snapshot.sampled_at),
            ),
        ];
        sections.push(
            h_flex()
                .gap_4()
                .flex_wrap()
                .children(metrics.into_iter().map(|(label, value)| {
                    v_flex()
                        .gap_1()
                        .min_w(px(110.))
                        .child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(label),
                        )
                        .child(div().text_size(ui_px(13.)).font_bold().child(value))
                        .into_any_element()
                }))
                .into_any_element(),
        );
        sections.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(if zh {
                    "CPU 为整机百分比（100% = 全部逻辑核）；仅列出本应用与内核子树进程，每秒刷新。"
                } else {
                    "CPU is normalized to the whole machine (100% = all logical CPUs); only this app and kernel subtree are listed, refreshed every second."
                })
                .into_any_element(),
        );
        let current_pid = std::process::id();
        let groups = group_resource_usage(&snapshot.processes);
        if groups.is_empty() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "当前没有可显示的进程。"
                    } else {
                        "No processes to display."
                    })
                    .into_any_element(),
            );
            return sections;
        }
        for group in groups {
            let header = h_flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .font_bold()
                        .text_size(ui_px(12.))
                        .child(group.category.label(zh)),
                )
                .child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(format!(
                            "{} · {} · {}",
                            if zh {
                                format!("{} 个进程", group.process_count)
                            } else {
                                format!("{} process(es)", group.process_count)
                            },
                            format_percent(group.cpu_percent),
                            format_resource_bytes(group.memory_bytes)
                        )),
                );
            let rows: Vec<AnyElement> = group
                .processes
                .iter()
                .map(|process| {
                    let pid = process.pid;
                    let protected = pid <= 1 || pid == current_pid;
                    let confirming = self.resource_manager.terminate_confirm == Some(pid);
                    let mut row = h_flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .child(
                            div()
                                .w(px(64.))
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!("PID {pid}")),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_size(ui_px(11.))
                                .child(format!("{} · {}", process.name, process.group_label)),
                        )
                        .child(
                            div()
                                .w(px(64.))
                                .text_size(ui_px(11.))
                                .child(format_percent(process.cpu_percent)),
                        )
                        .child(
                            div()
                                .w(px(84.))
                                .text_size(ui_px(11.))
                                .child(format_resource_bytes(process.memory_bytes)),
                        );
                    if !process.sampled {
                        row = row.child(
                            div()
                                .text_size(ui_px(9.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(if zh { "未采样" } else { "unsampled" }),
                        );
                    }
                    if confirming {
                        row = row
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.error))
                                    .child(if zh {
                                        "确认终止该进程及其子进程？"
                                    } else {
                                        "Terminate this process?"
                                    }),
                            )
                            .child(
                                Button::new(format!("rm-process-terminate-confirm-{pid}"))
                                    .compact()
                                    .label(if zh { "确认终止" } else { "Terminate" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.confirm_terminate_process(pid, cx);
                                    })),
                            )
                            .child(
                                Button::new(format!("rm-process-terminate-cancel-{pid}"))
                                    .ghost()
                                    .compact()
                                    .label(if zh { "取消" } else { "Cancel" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_terminate_process(cx);
                                    })),
                            );
                    } else if !protected {
                        row = row.child(
                            Button::new(format!("rm-process-terminate-{pid}"))
                                .ghost()
                                .compact()
                                .label(if zh { "终止" } else { "Terminate" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.request_terminate_process(pid, cx);
                                })),
                        );
                    }
                    row.into_any_element()
                })
                .collect();
            sections.push(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .child(header)
                    .children(rows)
                    .into_any_element(),
            );
        }
        sections
    }

    fn render_resource_storage_tab(
        &self,
        palette: theme::Palette,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut sections: Vec<AnyElement> = Vec::new();
        if let Some(error) = self.resource_manager.storage_error.as_ref() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        if let Some(notice) = self.resource_manager.storage_notice.as_ref() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.success))
                    .child(notice.clone())
                    .into_any_element(),
            );
        }
        if self.resource_manager.storage_scanning {
            sections.push(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(if zh {
                                "正在扫描存储目录…"
                            } else {
                                "Scanning storage…"
                            }),
                    )
                    .child(
                        Button::new("rm-storage-cancel-scan")
                            .ghost()
                            .compact()
                            .label(if zh { "取消扫描" } else { "Cancel scan" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_resource_storage_scan(cx);
                            })),
                    )
                    .into_any_element(),
            );
        }
        let Some(snapshot) = self.resource_manager.storage_status.as_ref() else {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "正在等待存储扫描结果…"
                    } else {
                        "Waiting for storage scan…"
                    })
                    .into_any_element(),
            );
            return sections;
        };
        if snapshot.status == StorageScanStatus::Scanning {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "扫描进行中，结果会逐步更新…"
                    } else {
                        "Scan in progress, results update incrementally…"
                    })
                    .into_any_element(),
            );
        }
        let groups = group_storage_roots_by_volume(&snapshot.roots);
        let volumes: Vec<AnyElement> = groups
            .iter()
            .map(|group| {
                let volume_label = group
                    .volume
                    .as_ref()
                    .map(|volume| {
                        let used = volume.total_bytes.saturating_sub(volume.free_bytes);
                        format!(
                            "{} · {} / {} ({} {})",
                            volume.mount_point,
                            format_storage_bytes(used),
                            format_storage_bytes(volume.total_bytes),
                            format_storage_bytes(volume.free_bytes),
                            if zh { "可用" } else { "free" }
                        )
                    })
                    .unwrap_or_else(|| {
                        group
                            .roots
                            .first()
                            .map(|root| root.path.clone())
                            .unwrap_or_default()
                    });
                h_flex()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(div().font_bold().text_size(ui_px(12.)).child(if zh {
                        "磁盘/卷"
                    } else {
                        "Volume"
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(volume_label),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .child(format_storage_bytes(group.bytes)),
                    )
                    .into_any_element()
            })
            .collect();
        sections.extend(volumes);
        if snapshot.roots.is_empty() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "尚未扫描到 NIBI 数据目录。"
                    } else {
                        "No NIBI data directories found."
                    })
                    .into_any_element(),
            );
            return sections;
        }
        let selected_root = self
            .resource_manager
            .storage_selected_root
            .filter(|id| snapshot.roots.iter().any(|root| root.id == *id))
            .unwrap_or(snapshot.roots[0].id);
        let root_cards: Vec<AnyElement> = snapshot
            .roots
            .iter()
            .map(|root| {
                let root_id = root.id;
                let selected = root_id == selected_root;
                Button::new(format!("rm-storage-root-{}", root.id.as_str()))
                    .ghost()
                    .compact()
                    .label(format!(
                        "{} · {} · {} {}",
                        root.id.label(zh),
                        format_storage_bytes(root.bytes),
                        root.file_count,
                        if zh { "个文件" } else { "files" }
                    ))
                    .when(selected, |button| button.bg(rgb(palette.accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_storage_root(root_id, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        sections.push(
            h_flex()
                .gap_2()
                .flex_wrap()
                .children(root_cards)
                .into_any_element(),
        );
        let Some(root) = snapshot.roots.iter().find(|root| root.id == selected_root) else {
            return sections;
        };
        sections.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(root.path.clone())
                .into_any_element(),
        );
        let categories: Vec<AnyElement> = root
            .categories
            .iter()
            .map(|category| {
                let category_id = category.id;
                let selected = self.resource_manager.storage_selected_category == Some(category_id);
                let cleanability = category.cleanability;
                let confirming = self.resource_manager.storage_clean_confirm == Some(category_id);
                let mut row = h_flex()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(if selected {
                        palette.primary
                    } else {
                        palette.border
                    }))
                    .when(selected, |row| row.bg(rgb(palette.accent)))
                    .child(
                        Button::new(format!("rm-storage-cat-{}", category.id.as_str()))
                            .ghost()
                            .compact()
                            .label(category.id.label(zh))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_storage_category(category_id, cx);
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!(
                                "{} · {} {} · {}",
                                format_storage_bytes(category.bytes),
                                category.file_count,
                                if zh { "个文件" } else { "files" },
                                storage_cleanability_label(cleanability, zh)
                            )),
                    );
                if cleanability != StorageCleanability::None {
                    let cleaning = self.resource_manager.storage_cleaning;
                    if confirming {
                        row = row
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.error))
                                    .child(if zh {
                                        "清理后不可恢复，确认清理该分类？"
                                    } else {
                                        "This cannot be undone. Clean this category?"
                                    }),
                            )
                            .child(
                                Button::new(format!(
                                    "rm-storage-clean-confirm-{}",
                                    category.id.as_str()
                                ))
                                .compact()
                                .label(if zh { "确认清理" } else { "Clean" })
                                .disabled(cleaning)
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.confirm_storage_clean(cx);
                                    },
                                )),
                            )
                            .child(
                                Button::new(format!(
                                    "rm-storage-clean-cancel-{}",
                                    category.id.as_str()
                                ))
                                .ghost()
                                .compact()
                                .label(if zh { "取消" } else { "Cancel" })
                                .disabled(cleaning)
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.cancel_storage_clean(cx);
                                    },
                                )),
                            );
                    } else {
                        row = row.child(
                            Button::new(format!("rm-storage-clean-{}", category.id.as_str()))
                                .ghost()
                                .compact()
                                .label(if cleaning {
                                    if zh { "清理中…" } else { "Cleaning…" }
                                } else if zh {
                                    "清理"
                                } else {
                                    "Clean"
                                })
                                .disabled(cleaning || self.resource_manager.storage_scanning)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.request_storage_clean(category_id, cx);
                                })),
                        );
                    }
                }
                row.into_any_element()
            })
            .collect();
        sections.push(v_flex().gap_1().children(categories).into_any_element());
        if let Some(selected) = self.resource_manager.storage_selected_category
            && let Some(category) = root
                .categories
                .iter()
                .find(|category| category.id == selected)
        {
            let entries: Vec<AnyElement> = category
                .entries
                .iter()
                .map(|entry| {
                    h_flex()
                        .gap_2()
                        .items_center()
                        .px_2()
                        .py_1()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_size(ui_px(10.))
                                .child(entry.relative_path.clone()),
                        )
                        .child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format_storage_bytes(entry.bytes)),
                        )
                        .into_any_element()
                })
                .collect();
            sections.push(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .child(div().font_bold().text_size(ui_px(11.)).child(format!(
                        "{} · {}",
                        category.id.label(zh),
                        format_storage_bytes(category.bytes)
                    )))
                    .children(entries)
                    .into_any_element(),
            );
        }
        if !snapshot.errors.is_empty() {
            sections.push(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(format!(
                        "{}: {}",
                        if zh {
                            "扫描跳过/失败路径数"
                        } else {
                            "Scan errors"
                        },
                        snapshot.errors.len()
                    ))
                    .into_any_element(),
            );
        }
        sections
    }

    fn render_resource_network_tab(
        &self,
        palette: theme::Palette,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut sections: Vec<AnyElement> = Vec::new();
        if let Some(notice) = self.resource_manager.network_notice.as_ref() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.success))
                    .child(notice.clone())
                    .into_any_element(),
            );
        }
        let filters = [
            (None, if zh { "全部" } else { "All" }),
            (Some("main"), if zh { "主进程" } else { "main" }),
            (Some("host"), "Host"),
            (Some("renderer"), if zh { "渲染进程" } else { "renderer" }),
            (Some("cli"), if zh { "内核/CLI" } else { "cli" }),
        ];
        let mut filter_buttons: Vec<AnyElement> = Vec::new();
        for (value, label) in filters {
            let active = self.resource_manager.network_filter.as_deref() == value;
            let value_for_click = value.map(str::to_owned);
            filter_buttons.push(
                Button::new(format!("rm-net-filter-{}", value.unwrap_or("all")))
                    .ghost()
                    .compact()
                    .label(label)
                    .when(active, |button| {
                        button
                            .bg(rgb(palette.primary))
                            .text_color(rgb(palette.primary_foreground))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_resource_network_filter(value_for_click.clone(), cx);
                    }))
                    .into_any_element(),
            );
        }
        sections.push(
            h_flex()
                .gap_2()
                .flex_wrap()
                .children(filter_buttons)
                .into_any_element(),
        );
        let Some(snapshot) = self.resource_manager.network_snapshot.as_ref() else {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "正在读取网络捕获…"
                    } else {
                        "Loading network capture…"
                    })
                    .into_any_element(),
            );
            return sections;
        };
        let filtered: Vec<&crate::resource_monitor::NetworkRequestRecord> = snapshot
            .records
            .iter()
            .filter(|record| {
                self.resource_manager
                    .network_filter
                    .as_deref()
                    .is_none_or(|filter| record.process_type == filter)
            })
            .collect();
        let total_pages = filtered.len().div_ceil(NETWORK_PAGE_SIZE).max(1);
        let page = self.resource_manager.network_page.min(total_pages - 1);
        let start = page.saturating_mul(NETWORK_PAGE_SIZE);
        let page_records =
            &filtered[start.min(filtered.len())..(start + NETWORK_PAGE_SIZE).min(filtered.len())];
        let page_label = format!("{}/{}", page + 1, total_pages);
        let meta = format!(
            "{} {} · {} {} · {} {} · capture {}",
            if zh { "共" } else { "total" },
            filtered.len(),
            if zh { "丢弃" } else { "dropped" },
            snapshot.dropped,
            if zh { "第" } else { "page" },
            page_label,
            self.resource_manager
                .network_capture_id
                .as_deref()
                .unwrap_or("—")
        );
        sections.push(
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(meta),
                )
                .child(
                    Button::new("rm-net-prev")
                        .ghost()
                        .compact()
                        .label(if zh { "上一页" } else { "Prev" })
                        .disabled(page == 0)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.resource_network_page_prev(cx);
                        })),
                )
                .child(
                    Button::new("rm-net-next")
                        .ghost()
                        .compact()
                        .label(if zh { "下一页" } else { "Next" })
                        .disabled(page + 1 >= total_pages)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.resource_network_page_next(cx);
                        })),
                )
                .child(
                    Button::new("rm-net-refresh")
                        .ghost()
                        .compact()
                        .label(if zh { "刷新" } else { "Refresh" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refresh_resource_network_snapshot(cx);
                        })),
                )
                .child(
                    Button::new("rm-net-clear")
                        .ghost()
                        .compact()
                        .label(if zh { "清空" } else { "Clear" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.clear_resource_network(cx);
                        })),
                )
                .into_any_element(),
        );
        if filtered.is_empty() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "暂无捕获到的网络请求。"
                    } else {
                        "No captured network requests."
                    })
                    .into_any_element(),
            );
            return sections;
        }
        let rows: Vec<AnyElement> = page_records
            .iter()
            .map(|record| {
                h_flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .child(
                        div()
                            .w(px(78.))
                            .text_size(ui_px(9.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format_utc_clock(record.timestamp)),
                    )
                    .child(
                        div()
                            .w(px(72.))
                            .text_size(ui_px(10.))
                            .child(network_process_label(&record.process_type, zh)),
                    )
                    .child(
                        div()
                            .w(px(56.))
                            .text_size(ui_px(9.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("pid {}", record.pid)),
                    )
                    .child(
                        div()
                            .w(px(48.))
                            .text_size(ui_px(10.))
                            .font_bold()
                            .child(record.method.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(ui_px(10.))
                            .child(record.url.clone()),
                    )
                    .into_any_element()
            })
            .collect();
        sections.push(
            v_flex()
                .gap_1()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .children(rows)
                .into_any_element(),
        );
        sections
    }

    pub(in crate::app) fn render_resource_manager_overlay(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let zh = self.locale == crate::i18n::Locale::ZhCn;
        let mut sections: Vec<AnyElement> = Vec::new();
        let mut header = h_flex()
            .items_center()
            .gap_2()
            .child(div().font_bold().text_size(ui_px(15.)).child(if zh {
                "资源管理器"
            } else {
                "Resource manager"
            }))
            .child(div().flex_1());
        if self.resource_manager.tab == ResourceManagerTab::Storage {
            header = header.child(
                Button::new("rm-storage-refresh")
                    .ghost()
                    .compact()
                    .label(if zh { "重新扫描" } else { "Rescan" })
                    .disabled(
                        self.resource_manager.storage_scanning
                            || self.resource_manager.storage_cleaning,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_resource_storage(cx);
                    })),
            );
        }
        header = header.child(
            Button::new("rm-close")
                .ghost()
                .compact()
                .label(if zh { "关闭" } else { "Close" })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.close_resource_manager(cx);
                })),
        );
        sections.push(header.into_any_element());
        sections.push(
            h_flex()
                .gap_2()
                .items_center()
                .child(self.resource_tab_button(
                    "rm-tab-processes",
                    if zh { "进程" } else { "Processes" },
                    ResourceManagerTab::Processes,
                    palette,
                    cx,
                ))
                .child(self.resource_tab_button(
                    "rm-tab-storage",
                    if zh { "存储" } else { "Storage" },
                    ResourceManagerTab::Storage,
                    palette,
                    cx,
                ))
                .child(self.resource_tab_button(
                    "rm-tab-network",
                    if zh { "网络" } else { "Network" },
                    ResourceManagerTab::Network,
                    palette,
                    cx,
                ))
                .into_any_element(),
        );
        let body = match self.resource_manager.tab {
            ResourceManagerTab::Processes => self.render_resource_processes_tab(palette, zh, cx),
            ResourceManagerTab::Storage => self.render_resource_storage_tab(palette, zh, cx),
            ResourceManagerTab::Network => self.render_resource_network_tab(palette, zh, cx),
        };
        h_flex()
            .id("resource-manager-overlay")
            .role(Role::Dialog)
            .aria_label(if zh {
                "资源管理器"
            } else {
                "Resource manager"
            })
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000066))
            .child(
                v_flex()
                    .id("resource-manager-scroll")
                    .w(px(860.))
                    .max_h(px(680.))
                    .overflow_y_scroll()
                    .gap_2()
                    .p_6()
                    .rounded(px(14.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .children(sections)
                    .children(body),
            )
            .into_any_element()
    }
}
