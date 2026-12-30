//! 产物面板内容、图表/预设模型可视化、附件预览与实时工作流调试器。

use crate::app::*;
use crate::i18n::{self, Locale};

#[inline]
fn tr_art(locale: Locale, key: &'static str) -> &'static str {
    i18n::t(locale, key)
}

#[inline]
fn tr_art_fmt(locale: Locale, key: &'static str, args: &[(&str, &str)]) -> String {
    i18n::format(locale, key, args)
}

impl NibiDesktopApp {
    pub(super) fn render_artifact_panel(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let locale = self.locale;
        i18n::set_active_ui_locale(locale);
        if self.artifact_panel_open {
            let artifacts = self.conversation_state.artifacts();
            let mut rows: Vec<AnyElement> = Vec::new();
            if artifacts.is_empty() {
                rows.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("artifacts.empty"))
                        .into_any_element(),
                );
            } else {
                for artifact in &artifacts {
                    let icon = match artifact.artifact_type.as_str() {
                        "chart" => IconName::ChartPie,
                        "board" | "metrics" => IconName::LayoutDashboard,
                        "table" => IconName::Frame,
                        _ => IconName::FileText,
                    };
                    let mut detail: Vec<AnyElement> = vec![
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .size_6()
                                    .rounded(px(6.))
                                    .bg(rgb(palette.surface))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(rgb(palette.primary))
                                    .child(Icon::new(icon).size(px(13.))),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .text_size(ui_px(12.))
                                    .font_semibold()
                                    .text_color(rgb(palette.ink))
                                    .child(artifact.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(artifact.meta_label()),
                            )
                            .into_any_element(),
                    ];
                    if !artifact.reference.is_empty() {
                        detail.push(
                            div()
                                .font_family(theme::font_mono())
                                .text_size(code_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(tr_art_fmt(
                                    locale,
                                    "artifacts.reference",
                                    &[("reference", &artifact.reference)],
                                ))
                                .into_any_element(),
                        );
                    }
                    rows.push(
                        v_flex()
                            .gap_1p5()
                            .p_2p5()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .children(detail)
                            .into_any_element(),
                    );
                }
            }
            let count_str = artifacts.len().to_string();
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_semibold()
                                    .text_size(ui_px(13.))
                                    .text_color(rgb(palette.ink))
                                    .child(tr_art_fmt(
                                        locale,
                                        "artifacts.panel_title",
                                        &[("count", &count_str)],
                                    )),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("artifact-close")
                                    .ghost()
                                    .compact()
                                    .icon(IconName::Close)
                                    .tooltip(self.tr("artifacts.collapse"))
                                    .accessibility_label(self.tr("artifacts.collapse"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.artifact_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("artifact-panel-scroll")
                            .max_h(px(280.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(rows)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        }
    }
}

const ARTIFACT_SERIES_COLORS: [u32; 8] = [
    0x2563eb, 0x16a34a, 0xd97706, 0xdc2626, 0x7c3aed, 0x0891b2, 0xdb2777, 0x4d7c0f,
];

fn artifact_series_color(index: usize) -> u32 {
    ARTIFACT_SERIES_COLORS[index % ARTIFACT_SERIES_COLORS.len()]
}

fn artifact_preset_heading(
    title: Option<&str>,
    description: Option<&str>,
    trailing: Option<String>,
    palette: &theme::Palette,
) -> Option<AnyElement> {
    if title.is_none() && description.is_none() && trailing.is_none() {
        return None;
    }
    Some(
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .when_some(title.map(str::to_owned), |this, title| {
                        this.child(div().font_bold().text_size(ui_px(12.)).child(title))
                    })
                    .when_some(trailing, |this, trailing| {
                        this.child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(trailing),
                        )
                    }),
            )
            .when_some(description.map(str::to_owned), |this, description| {
                this.child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(description),
                )
            })
            .into_any_element(),
    )
}

fn render_artifact_chart(model: &ChartModel, palette: &theme::Palette, key: &str) -> AnyElement {
    let locale = i18n::active_ui_locale();
    let mut children: Vec<AnyElement> = Vec::new();
    if let Some(heading) = artifact_preset_heading(
        model.title.as_deref(),
        model.description.as_deref(),
        Some(tr_art_fmt(
            locale,
            "artifacts.chart_axis",
            &[
                ("chart_type", model.chart_type.label()),
                ("scale", model.scale.label()),
            ],
        )),
        palette,
    ) {
        children.push(heading);
    }
    if !model.series.is_empty() {
        let mut legend_items: Vec<AnyElement> = Vec::new();
        for series in &model.series {
            let color = artifact_series_color(series.color_index);
            legend_items.push(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(div().w(px(8.)).h(px(8.)).rounded(px(4.)).bg(rgb(color)))
                    .child(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(match series.unit.as_deref() {
                                Some(unit) => format!("{} ({unit})", series.label),
                                None => series.label.clone(),
                            }),
                    )
                    .into_any_element(),
            );
        }
        children.push(
            h_flex()
                .flex_wrap()
                .gap_2()
                .children(legend_items)
                .into_any_element(),
        );
    }
    let Some(domain) = model.domain.clone() else {
        children.push(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child(tr_art(locale, "artifacts.no_data"))
                .into_any_element(),
        );
        return v_flex()
            .gap_2()
            .p_2()
            .rounded(px(6.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            .children(children)
            .into_any_element();
    };
    let y_min_str = domain.y_min.to_string();
    let y_max_str = domain.y_max.to_string();
    let mut summary_parts = vec![tr_art_fmt(
        locale,
        "artifacts.chart_y_range",
        &[
            ("min", &y_min_str),
            ("max", &y_max_str),
            ("scale", model.scale.label()),
        ],
    )];
    if let Some(baseline) = &model.baseline {
        let value_str = baseline.value.to_string();
        summary_parts.push(tr_art_fmt(
            locale,
            "artifacts.chart_baseline",
            &[("label", &baseline.label), ("value", &value_str)],
        ));
    }
    let points_str = model.points.len().to_string();
    summary_parts.push(tr_art_fmt(
        locale,
        "artifacts.chart_points",
        &[("count", &points_str)],
    ));
    children.push(
        div()
            .text_size(ui_px(10.))
            .text_color(rgb(palette.ink_subtle))
            .child(summary_parts.join(" · "))
            .into_any_element(),
    );
    let plot_model = model.clone();
    let grid_color = palette.border;
    let baseline_color = palette.error;
    children.push(
        div()
            .w_full()
            .h(px(220.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let left = f32::from(bounds.origin.x) + 12.0;
                        let top = f32::from(bounds.origin.y) + 12.0;
                        let right = f32::from(bounds.origin.x + bounds.size.width) - 12.0;
                        let bottom = f32::from(bounds.origin.y + bounds.size.height) - 20.0;
                        if right <= left || bottom <= top {
                            return;
                        }
                        let plot_w = right - left;
                        let plot_h = bottom - top;
                        for step in 0..=4 {
                            let t = step as f32 / 4.0;
                            let y = bottom - t * plot_h;
                            window.paint_quad(fill(
                                Bounds::new(point(px(left), px(y)), size(px(plot_w), px(1.0))),
                                rgb(grid_color),
                            ));
                        }
                        let x_span = (domain.x_max - domain.x_min) as f32;
                        let map_x = |x: f64| -> f32 {
                            if x_span.abs() < f32::EPSILON {
                                left + plot_w / 2.0
                            } else {
                                left + ((x - domain.x_min) as f32 / x_span) * plot_w
                            }
                        };
                        let y_transform = |value: f64| -> f32 {
                            if matches!(plot_model.scale, ChartScale::Log) {
                                value.log10() as f32
                            } else {
                                value as f32
                            }
                        };
                        let y_min = y_transform(domain.y_min);
                        let y_max = y_transform(domain.y_max);
                        let y_span = y_max - y_min;
                        let map_y = |value: f64| -> f32 {
                            let t = if y_span.abs() < 1e-6 {
                                0.5
                            } else {
                                (y_transform(value) - y_min) / y_span
                            };
                            bottom - t.clamp(0.0, 1.0) * plot_h
                        };
                        if let Some(baseline) = &plot_model.baseline {
                            let y = map_y(baseline.value);
                            window.paint_quad(fill(
                                Bounds::new(point(px(left), px(y)), size(px(plot_w), px(1.0))),
                                rgb(baseline_color),
                            ));
                        }
                        if plot_model.chart_type == ChartType::Bar {
                            let count = plot_model.points.len().max(1) as f32;
                            let group_w = plot_w / count;
                            let series_count = plot_model.series.len().max(1) as f32;
                            let bar_w = (group_w * 0.7 / series_count).max(1.0);
                            for (point_index, chart_point) in plot_model.points.iter().enumerate() {
                                let group_left =
                                    left + point_index as f32 * group_w + group_w * 0.15;
                                for (series_index, value) in chart_point.values.iter().enumerate() {
                                    let Some(value) = value else {
                                        continue;
                                    };
                                    let x = group_left + series_index as f32 * bar_w;
                                    let y = map_y(*value);
                                    let height = (bottom - y).max(0.5);
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(px(x), px(y)),
                                            size(px((bar_w - 1.0).max(1.0)), px(height)),
                                        ),
                                        rgb(artifact_series_color(series_index)),
                                    ));
                                }
                            }
                        } else {
                            for (series_index, series) in plot_model.series.iter().enumerate() {
                                let color = artifact_series_color(series.color_index);
                                if plot_model.chart_type == ChartType::Line {
                                    let mut builder = PathBuilder::stroke(px(2.0));
                                    if series_index % 2 == 1 {
                                        builder = builder.dash_array(&[px(6.), px(4.)]);
                                    }
                                    let mut started = false;
                                    for chart_point in &plot_model.points {
                                        let Some(value) =
                                            chart_point.values.get(series_index).and_then(|v| *v)
                                        else {
                                            started = false;
                                            continue;
                                        };
                                        let x = map_x(chart_point.x);
                                        let y = map_y(value);
                                        if started {
                                            builder.line_to(point(px(x), px(y)));
                                        } else {
                                            builder.move_to(point(px(x), px(y)));
                                            started = true;
                                        }
                                    }
                                    if let Ok(path) = builder.build() {
                                        window.paint_path(path, rgb(color));
                                    }
                                }
                                if plot_model.chart_type == ChartType::Scatter
                                    || plot_model.points.len() <= 60
                                {
                                    let radius = if plot_model.chart_type == ChartType::Scatter {
                                        4.0
                                    } else {
                                        3.0
                                    };
                                    for chart_point in &plot_model.points {
                                        let Some(value) =
                                            chart_point.values.get(series_index).and_then(|v| *v)
                                        else {
                                            continue;
                                        };
                                        let x = map_x(chart_point.x);
                                        let y = map_y(value);
                                        window.paint_quad(fill(
                                            Bounds::new(
                                                point(px(x - radius), px(y - radius)),
                                                size(px(radius * 2.0), px(radius * 2.0)),
                                            ),
                                            rgb(color),
                                        ));
                                    }
                                }
                            }
                        }
                    },
                )
                .size_full(),
            )
            .into_any_element(),
    );
    let first_label = model
        .points
        .first()
        .map(|point| point.x_label.clone())
        .unwrap_or_default();
    let last_label = model
        .points
        .last()
        .map(|point| point.x_label.clone())
        .unwrap_or_default();
    children.push(
        h_flex()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(first_label),
            )
            .child(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(format!(
                        "{} · {}",
                        model.x_label,
                        if model.x_numeric {
                            tr_art(locale, "artifacts.chart_numeric_axis")
                        } else {
                            tr_art(locale, "artifacts.chart_order_axis")
                        }
                    )),
            )
            .child(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(last_label),
            )
            .into_any_element(),
    );
    let _ = key;
    v_flex()
        .gap_2()
        .p_2()
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.paper))
        .children(children)
        .into_any_element()
}

pub(super) fn render_artifact_preset_model(
    model: &ArtifactPresetModel,
    palette: &theme::Palette,
    key: &str,
) -> AnyElement {
    let locale = i18n::active_ui_locale();
    match model {
        ArtifactPresetModel::Chart(chart) => render_artifact_chart(chart, palette, key),
        ArtifactPresetModel::Table(table) => {
            let mut children: Vec<AnyElement> = Vec::new();
            let row_count_str = table.rows.len().to_string();
            if let Some(heading) = artifact_preset_heading(
                table.title.as_deref(),
                table.description.as_deref(),
                Some(tr_art_fmt(
                    locale,
                    "artifacts.table_rows",
                    &[("count", &row_count_str)],
                )),
                palette,
            ) {
                children.push(heading);
            }
            if table.rows.is_empty() {
                children.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(tr_art(locale, "artifacts.no_data"))
                        .into_any_element(),
                );
            } else {
                let mut header_cells: Vec<AnyElement> = Vec::new();
                for column in &table.columns {
                    header_cells.push(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(ui_px(10.))
                            .font_bold()
                            .child(column.label.clone())
                            .into_any_element(),
                    );
                }
                let mut row_elements: Vec<AnyElement> = Vec::new();
                row_elements.push(
                    h_flex()
                        .gap_2()
                        .p_1()
                        .rounded(px(4.))
                        .bg(rgb(palette.accent))
                        .children(header_cells)
                        .into_any_element(),
                );
                for row in table.rows.iter().take(200) {
                    let cells: Vec<AnyElement> = row
                        .cells
                        .iter()
                        .map(|cell| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_size(ui_px(10.))
                                .child(cell.clone())
                                .into_any_element()
                        })
                        .collect();
                    row_elements.push(
                        h_flex()
                            .gap_2()
                            .p_1()
                            .border_b_1()
                            .border_color(rgb(palette.border))
                            .children(cells)
                            .into_any_element(),
                    );
                }
                children.push(
                    div()
                        .id(format!("artifact-preset-table-{key}"))
                        .max_h(px(280.))
                        .overflow_y_scroll()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .child(v_flex().children(row_elements))
                        .into_any_element(),
                );
                if table.rows.len() > 200 {
                    children.push(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(tr_art_fmt(
                                locale,
                                "artifacts.table_truncated",
                                &[("count", &row_count_str)],
                            ))
                            .into_any_element(),
                    );
                }
            }
            v_flex()
                .gap_2()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .children(children)
                .into_any_element()
        }
        ArtifactPresetModel::Metrics(metrics) => {
            let mut children: Vec<AnyElement> = Vec::new();
            if let Some(heading) = artifact_preset_heading(
                metrics.title.as_deref(),
                metrics.description.as_deref(),
                None,
                palette,
            ) {
                children.push(heading);
            }
            let tiles: Vec<AnyElement> = metrics
                .metrics
                .iter()
                .map(|tile| {
                    let value = tile.value.clone().unwrap_or_else(|| "—".to_owned());
                    v_flex()
                        .gap_1()
                        .p_2()
                        .w(px(150.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.card))
                        .child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(tile.label.clone()),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .items_baseline()
                                .child(div().text_size(ui_px(16.)).font_bold().child(value))
                                .when_some(tile.unit.clone(), |this, unit| {
                                    this.child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(unit),
                                    )
                                }),
                        )
                        .into_any_element()
                })
                .collect();
            children.push(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(tiles)
                    .into_any_element(),
            );
            v_flex()
                .gap_2()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .children(children)
                .into_any_element()
        }
        ArtifactPresetModel::Board(board) => {
            let mut children: Vec<AnyElement> = Vec::new();
            let cards_str = board.card_count.to_string();
            if let Some(heading) = artifact_preset_heading(
                board.title.as_deref(),
                board.description.as_deref(),
                Some(tr_art_fmt(
                    locale,
                    "artifacts.board_cards",
                    &[("count", &cards_str)],
                )),
                palette,
            ) {
                children.push(heading);
            }
            if board.card_count == 0 {
                children.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(tr_art(locale, "artifacts.no_data"))
                        .into_any_element(),
                );
            } else {
                let columns: Vec<AnyElement> = board
                    .columns
                    .iter()
                    .map(|column| {
                        let mut column_children: Vec<AnyElement> = Vec::new();
                        for card in &column.cards {
                            let mut card_children: Vec<AnyElement> = vec![
                                div()
                                    .text_size(ui_px(11.))
                                    .font_bold()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(card.title.clone())
                                    .into_any_element(),
                            ];
                            for detail in &card.details {
                                card_children.push(
                                    h_flex()
                                        .gap_1()
                                        .items_baseline()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(detail.label.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_right()
                                                .text_size(ui_px(10.))
                                                .child(match detail.unit.as_deref() {
                                                    Some(unit) => {
                                                        format!("{} {}", detail.value, unit)
                                                    }
                                                    None => detail.value.clone(),
                                                }),
                                        )
                                        .into_any_element(),
                                );
                            }
                            column_children.push(
                                v_flex()
                                    .gap_1()
                                    .p_2()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.card))
                                    .children(card_children)
                                    .into_any_element(),
                            );
                        }
                        v_flex()
                            .w(px(180.))
                            .flex_none()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .bg(rgb(palette.accent))
                            .child(
                                h_flex()
                                    .justify_between()
                                    .items_baseline()
                                    .child(div().text_size(ui_px(11.)).font_bold().child(
                                        if column.other {
                                            tr_art(locale, "artifacts.board_other").to_owned()
                                        } else {
                                            column.id.clone()
                                        },
                                    ))
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(column.cards.len().to_string()),
                                    ),
                            )
                            .children(column_children)
                            .into_any_element()
                    })
                    .collect();
                children.push(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .children(columns)
                        .into_any_element(),
                );
            }
            v_flex()
                .gap_2()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .children(children)
                .into_any_element()
        }
    }
}

pub(super) fn render_attachment_preview_body(
    preview: &AttachmentPreview,
    element_id: &str,
    max_height: f32,
    palette: &crate::theme::Palette,
) -> Option<AnyElement> {
    let locale = i18n::active_ui_locale();
    match preview {
        AttachmentPreview::Image { image, .. } => Some(
            img(image.clone())
                .w_full()
                .max_h(px(max_height))
                .rounded(px(8.))
                .into_any_element(),
        ),
        AttachmentPreview::Text { text, .. } => Some(
            div()
                .id(element_id.to_owned())
                .max_h(px(max_height))
                .overflow_y_scroll()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .p_2()
                .child(
                    div()
                        .font_family(theme::font_mono())
                        .text_size(code_px(11.))
                        .child(text.clone()),
                )
                .into_any_element(),
        ),
        AttachmentPreview::Document {
            kind,
            text,
            page_count,
            truncated,
            total_bytes,
        } => {
            let mut caption = tr_art_fmt(locale, "artifacts.preview_doc_base", &[("kind", kind)]);
            if let Some(pages) = page_count {
                let pages_str = pages.to_string();
                caption.push_str(" · ");
                caption.push_str(&tr_art_fmt(
                    locale,
                    "artifacts.preview_doc_pages",
                    &[("pages", &pages_str)],
                ));
            }
            caption.push_str(&format!(
                " · {} · {}",
                crate::model::format_attachment_bytes(*total_bytes),
                tr_art(locale, "artifacts.preview_doc_extract"),
            ));
            if *truncated {
                caption.push_str(" · ");
                caption.push_str(tr_art(locale, "artifacts.preview_truncated"));
            }
            Some(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(caption),
                    )
                    .child(
                        div()
                            .id(element_id.to_owned())
                            .max_h(px(max_height))
                            .overflow_y_scroll()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .p_2()
                            .child(div().text_size(ui_px(11.)).child(text.clone()))
                            .into_any_element(),
                    )
                    .into_any_element(),
            )
        }
        AttachmentPreview::Media {
            kind,
            mime,
            total_bytes,
        } => {
            let size_str = crate::model::format_attachment_bytes(*total_bytes);
            Some(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(div().text_size(ui_px(12.)).font_bold().child(tr_art_fmt(
                        locale,
                        "artifacts.preview_media_heading",
                        &[("kind", kind), ("mime", mime), ("size", &size_str)],
                    )))
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(tr_art(locale, "artifacts.preview_media_hint")),
                    )
                    .into_any_element(),
            )
        }
        AttachmentPreview::Unsupported { .. } => None,
    }
}

pub(super) fn format_relative_age(timestamp_ms: u64, now_ms: u64) -> String {
    let locale = i18n::active_ui_locale();
    let elapsed_seconds = now_ms.saturating_sub(timestamp_ms) / 1000;
    if elapsed_seconds < 60 {
        tr_art(locale, "artifacts.age.just_now").to_owned()
    } else if elapsed_seconds < 3600 {
        let count = (elapsed_seconds / 60).to_string();
        tr_art_fmt(locale, "artifacts.age.minutes", &[("count", &count)])
    } else if elapsed_seconds < 86_400 {
        let count = (elapsed_seconds / 3600).to_string();
        tr_art_fmt(locale, "artifacts.age.hours", &[("count", &count)])
    } else {
        let count = (elapsed_seconds / 86_400).to_string();
        tr_art_fmt(locale, "artifacts.age.days", &[("count", &count)])
    }
}

pub(super) fn render_workflow_debugger_panel(
    debug: &crate::workflows::WorkflowLiveDebugger,
    palette: theme::Palette,
) -> AnyElement {
    let locale = i18n::active_ui_locale();
    let mut lines: Vec<AnyElement> = Vec::new();
    let reason = debug
        .stop_reason
        .as_deref()
        .map(|reason| {
            format!(
                " ({})",
                crate::workflows::workflow_stop_reason_label(reason)
            )
        })
        .unwrap_or_default();
    let tokens_str = debug.spent_tokens.to_string();
    let steps_str = debug.nodes_used.to_string();
    let mut summary = tr_art_fmt(
        locale,
        "artifacts.debug.summary",
        &[
            ("status", debug.status_label()),
            ("reason", &reason),
            ("tokens", &tokens_str),
            ("steps", &steps_str),
        ],
    );
    if let Some(limit) = debug.concurrency_limit {
        let limit_str = limit.to_string();
        summary.push_str(" · ");
        summary.push_str(&tr_art_fmt(
            locale,
            "artifacts.debug.concurrency_limit",
            &[("limit", &limit_str)],
        ));
    }
    if let Some(ceiling) = debug.concurrency_ceiling {
        let ceiling_str = ceiling.to_string();
        summary.push_str(" · ");
        summary.push_str(&tr_art_fmt(
            locale,
            "artifacts.debug.concurrency_default",
            &[("ceiling", &ceiling_str)],
        ));
    }
    if let Some(model) = &debug.subagent_model {
        summary.push_str(" · ");
        summary.push_str(&tr_art_fmt(
            locale,
            "artifacts.debug.subagent_model",
            &[("model", model)],
        ));
    }
    if debug.resumable {
        summary.push_str(" · ");
        summary.push_str(tr_art(locale, "artifacts.debug.resumable"));
    }
    lines.push(
        div()
            .text_size(ui_px(11.))
            .font_bold()
            .child(tr_art(locale, "artifacts.debug.title"))
            .into_any_element(),
    );
    lines.push(
        div()
            .text_size(ui_px(11.))
            .child(summary)
            .into_any_element(),
    );
    if let Some(resumed_from) = &debug.resumed_from {
        lines.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(tr_art_fmt(
                    locale,
                    "artifacts.debug.resumed_from",
                    &[("id", resumed_from)],
                ))
                .into_any_element(),
        );
    }
    if let Some(superseded_by) = &debug.superseded_by {
        lines.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(tr_art_fmt(
                    locale,
                    "artifacts.debug.superseded_by",
                    &[("id", superseded_by)],
                ))
                .into_any_element(),
        );
    }
    if let Some(error) = &debug.error {
        lines.push(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.error))
                .child(tr_art_fmt(
                    locale,
                    "artifacts.debug.error",
                    &[("error", error)],
                ))
                .into_any_element(),
        );
    }
    if let Some(result) = &debug.result_preview {
        let preview = truncate_chars(result, 300);
        lines.push(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child(tr_art_fmt(
                    locale,
                    "artifacts.debug.result_preview",
                    &[("preview", &preview)],
                ))
                .into_any_element(),
        );
    }
    if !debug.declared_phases.is_empty() || !debug.phases.is_empty() {
        let mut phase_lines: Vec<AnyElement> = Vec::new();
        let mut emitted: Vec<String> = Vec::new();
        for declared in &debug.declared_phases {
            let rounds = debug
                .phases
                .iter()
                .find(|phase| phase.name == *declared)
                .map(|phase| phase.rounds);
            let mut text = match rounds {
                Some(rounds) => {
                    let rounds_str = rounds.to_string();
                    format!(
                        "- {declared} · {}",
                        tr_art_fmt(
                            locale,
                            "artifacts.debug.phase_rounds",
                            &[("rounds", &rounds_str)]
                        )
                    )
                }
                None => format!(
                    "- {declared} · {}",
                    tr_art(locale, "artifacts.debug.phase_not_entered")
                ),
            };
            if debug.current_phase.as_deref() == Some(declared.as_str()) {
                text.push_str(" · ");
                text.push_str(tr_art(locale, "artifacts.debug.phase_current"));
            }
            emitted.push(declared.clone());
            phase_lines.push(div().text_size(ui_px(10.)).child(text).into_any_element());
        }
        for phase in &debug.phases {
            if emitted.contains(&phase.name) {
                continue;
            }
            let rounds_str = phase.rounds.to_string();
            let mut text = format!(
                "- {} · {}",
                phase.name,
                tr_art_fmt(
                    locale,
                    "artifacts.debug.phase_rounds",
                    &[("rounds", &rounds_str)]
                )
            );
            if debug.current_phase.as_deref() == Some(phase.name.as_str()) {
                text.push_str(" · ");
                text.push_str(tr_art(locale, "artifacts.debug.phase_current"));
            }
            phase_lines.push(div().text_size(ui_px(10.)).child(text).into_any_element());
        }
        lines.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(tr_art(locale, "artifacts.debug.phases"))
                .into_any_element(),
        );
        lines.push(v_flex().gap_0p5().children(phase_lines).into_any_element());
    }
    if !debug.questions.is_empty() {
        let mut question_lines: Vec<AnyElement> = Vec::new();
        for question in &debug.questions {
            let mut text = match &question.actor {
                Some(actor) => format!("- {actor}: {}", truncate_chars(&question.question, 160)),
                None => format!("- {}", truncate_chars(&question.question, 160)),
            };
            if let Some(context) = &question.context {
                text.push_str(&format!(" ({})", truncate_chars(context, 120)));
            }
            text.push_str(&format!(" · {}", question.qid));
            question_lines.push(div().text_size(ui_px(10.)).child(text).into_any_element());
        }
        let q_count = debug.questions.len().to_string();
        lines.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(tr_art_fmt(
                    locale,
                    "artifacts.debug.questions",
                    &[("count", &q_count)],
                ))
                .into_any_element(),
        );
        lines.push(
            v_flex()
                .gap_0p5()
                .children(question_lines)
                .into_any_element(),
        );
    }
    if !debug.holes.is_empty() {
        let mut hole_lines: Vec<AnyElement> = Vec::new();
        for hole in &debug.holes {
            let mut text = format!(
                "- {} ({}) · {} · {}@{}",
                hole.name,
                hole.kind.as_deref().unwrap_or("hole"),
                hole.state_label(),
                hole.site_id,
                hole.ordinal
            );
            if let Some(prompt) = &hole.prompt {
                text.push_str(&format!(" — {}", truncate_chars(prompt, 100)));
            }
            hole_lines.push(div().text_size(ui_px(10.)).child(text).into_any_element());
        }
        let h_count = debug.holes.len().to_string();
        lines.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(tr_art_fmt(
                    locale,
                    "artifacts.debug.holes",
                    &[("count", &h_count)],
                ))
                .into_any_element(),
        );
        lines.push(v_flex().gap_0p5().children(hole_lines).into_any_element());
    }
    if !debug.actors.is_empty() {
        let mut actor_lines: Vec<AnyElement> = Vec::new();
        for actor in &debug.actors {
            let mut text = format!(
                "- {} · {}",
                actor.label(),
                if actor.status.is_empty() {
                    tr_art(locale, "chat.tool.status.unknown")
                } else {
                    actor.status.as_str()
                }
            );
            if let Some(phase) = &actor.phase_name {
                text.push_str(&format!(" · {phase}"));
            }
            if let Some(model) = &actor.model {
                text.push_str(&format!(" · {model}"));
            }
            actor_lines.push(div().text_size(ui_px(10.)).child(text).into_any_element());
        }
        let a_count = debug.actors.len().to_string();
        lines.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(tr_art_fmt(
                    locale,
                    "artifacts.debug.actors",
                    &[("count", &a_count)],
                ))
                .into_any_element(),
        );
        lines.push(v_flex().gap_0p5().children(actor_lines).into_any_element());
    }
    if !debug.nodes.is_empty() {
        let mut node_lines: Vec<AnyElement> = Vec::new();
        for node in debug.nodes.iter().take(24) {
            let mut text = format!("- {} · {}", node.label(), node.status_label());
            if let Some(outcome) = node.outcome_label() {
                text.push_str(&format!(" ({outcome})"));
            }
            if node.cached {
                text.push_str(" · ");
                text.push_str(tr_art(locale, "artifacts.debug.cached"));
            }
            if let Some(phase) = &node.phase_name {
                text.push_str(&format!(" · {phase}"));
            }
            if let Some(last_tool) = &node.last_tool {
                text.push_str(&format!(" · {last_tool}"));
            }
            if let Some(head) = &node.instructions_head {
                text.push_str(&format!(" · {}", truncate_chars(head, 80)));
            }
            node_lines.push(div().text_size(ui_px(10.)).child(text).into_any_element());
        }
        if debug.nodes.len() > 24 {
            let rem = (debug.nodes.len() - 24).to_string();
            node_lines.push(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(tr_art_fmt(
                        locale,
                        "artifacts.debug.more_steps",
                        &[("count", &rem)],
                    ))
                    .into_any_element(),
            );
        }
        let n_count = debug.nodes.len().to_string();
        lines.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(tr_art_fmt(
                    locale,
                    "artifacts.debug.steps",
                    &[("count", &n_count)],
                ))
                .into_any_element(),
        );
        lines.push(v_flex().gap_0p5().children(node_lines).into_any_element());
    }
    if debug.reports_count > 0 || debug.artifacts_count > 0 || debug.truncated {
        let mut footer = Vec::new();
        if debug.reports_count > 0 {
            let count = debug.reports_count.to_string();
            footer.push(tr_art_fmt(
                locale,
                "artifacts.debug.reports",
                &[("count", &count)],
            ));
        }
        if debug.artifacts_count > 0 {
            let count = debug.artifacts_count.to_string();
            footer.push(tr_art_fmt(
                locale,
                "artifacts.debug.artifacts",
                &[("count", &count)],
            ));
        }
        if debug.truncated {
            footer.push(tr_art(locale, "artifacts.debug.truncated").to_owned());
        }
        lines.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(footer.join(" · "))
                .into_any_element(),
        );
    }
    v_flex()
        .gap_1()
        .p_2()
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.paper))
        .children(lines)
        .into_any_element()
}
