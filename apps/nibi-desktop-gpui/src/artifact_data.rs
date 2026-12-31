//! 工作流预置产物（chart / table / metrics / board）的 spec 解析、条目折叠与取数。

use std::collections::BTreeMap;

use serde_json::Value;

use crate::kernel::KernelClient;
use crate::workflows::WorkflowArtifact;

const ARTIFACT_DATA_PAGE_LIMIT: u64 = 200;
const ARTIFACT_DATA_MAX_ITEMS: usize = 2_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactField {
    pub field: String,
    pub label: Option<String>,
    pub unit: Option<String>,
}

impl ArtifactField {
    pub fn display_label(&self) -> &str {
        self.label
            .as_deref()
            .filter(|label| !label.trim().is_empty())
            .unwrap_or(self.field.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartType {
    Line,
    Bar,
    Scatter,
}

impl ChartType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Line => "折线图",
            Self::Bar => "柱状图",
            Self::Scatter => "散点图",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartScale {
    Linear,
    Log,
}

impl ChartScale {
    pub fn label(self) -> &'static str {
        match self {
            Self::Linear => "线性",
            Self::Log => "对数",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChartSpec {
    pub title: Option<String>,
    pub description: Option<String>,
    pub chart_type: ChartType,
    pub x: ArtifactField,
    pub y: Vec<ArtifactField>,
    pub scale: ChartScale,
    pub baseline: Option<ArtifactField>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableSpec {
    pub title: Option<String>,
    pub description: Option<String>,
    pub columns: Vec<ArtifactField>,
    pub key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetricsSpec {
    pub title: Option<String>,
    pub description: Option<String>,
    pub metrics: Vec<ArtifactField>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardSpec {
    pub title: Option<String>,
    pub description: Option<String>,
    pub key: String,
    pub status: String,
    pub columns: Vec<String>,
    pub card_title: Option<String>,
    pub detail: Vec<ArtifactField>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactPresetSpec {
    Chart(ChartSpec),
    Table(TableSpec),
    Metrics(MetricsSpec),
    Board(BoardSpec),
}

pub fn is_preset_kind(kind: &str) -> bool {
    matches!(kind, "chart" | "table" | "metrics" | "board")
}

fn non_empty_string(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn parse_field(value: &Value) -> Option<ArtifactField> {
    if let Some(shorthand) = non_empty_string(value) {
        return Some(ArtifactField {
            field: shorthand,
            label: None,
            unit: None,
        });
    }
    let object = value.as_object()?;
    let field = non_empty_string(object.get("field")?)?;
    Some(ArtifactField {
        field,
        label: object.get("label").and_then(non_empty_string),
        unit: object.get("unit").and_then(non_empty_string),
    })
}

fn parse_field_list(value: &Value) -> Option<Vec<ArtifactField>> {
    let fields: Vec<ArtifactField> = value.as_array()?.iter().filter_map(parse_field).collect();
    if fields.is_empty() {
        None
    } else {
        Some(fields)
    }
}

fn parse_options(object: &serde_json::Map<String, Value>) -> (Option<String>, Option<String>) {
    (
        object.get("title").and_then(non_empty_string),
        object.get("description").and_then(non_empty_string),
    )
}

pub fn parse_artifact_preset_spec(kind: &str, spec: &Value) -> Option<ArtifactPresetSpec> {
    let object = spec.as_object()?;
    let (title, description) = parse_options(object);
    match kind {
        "chart" => {
            let x = parse_field(object.get("x")?)?;
            let y = match object.get("y")? {
                Value::Array(_) => parse_field_list(&object["y"])?,
                single => vec![parse_field(single)?],
            };
            let chart_type = match object.get("type").and_then(Value::as_str) {
                Some("bar") => ChartType::Bar,
                Some("scatter") => ChartType::Scatter,
                _ => ChartType::Line,
            };
            let scale = match object.get("scale").and_then(Value::as_str) {
                Some("log") => ChartScale::Log,
                _ => ChartScale::Linear,
            };
            Some(ArtifactPresetSpec::Chart(ChartSpec {
                title,
                description,
                chart_type,
                x,
                y,
                scale,
                baseline: object.get("baseline").and_then(parse_field),
            }))
        }
        "table" => {
            let columns = parse_field_list(object.get("columns")?)?;
            Some(ArtifactPresetSpec::Table(TableSpec {
                title,
                description,
                columns,
                key: object.get("key").and_then(non_empty_string),
            }))
        }
        "metrics" => {
            let metrics = parse_field_list(object.get("metrics")?)?;
            Some(ArtifactPresetSpec::Metrics(MetricsSpec {
                title,
                description,
                metrics,
            }))
        }
        "board" => {
            let key = non_empty_string(object.get("key")?)?;
            let status = non_empty_string(object.get("status")?)?;
            let columns: Vec<String> = object
                .get("columns")?
                .as_array()?
                .iter()
                .filter_map(non_empty_string)
                .collect();
            if columns.is_empty() {
                return None;
            }
            Some(ArtifactPresetSpec::Board(BoardSpec {
                title,
                description,
                key,
                status,
                columns,
                card_title: object.get("cardTitle").and_then(non_empty_string),
                detail: object
                    .get("detail")
                    .and_then(parse_field_list)
                    .unwrap_or_default(),
            }))
        }
        _ => None,
    }
}

fn push_unique(paths: &mut Vec<String>, path: &str) {
    if !paths.iter().any(|existing| existing == path) {
        paths.push(path.to_owned());
    }
}

pub fn artifact_preset_field_paths(spec: &ArtifactPresetSpec) -> Vec<String> {
    let mut paths = Vec::new();
    match spec {
        ArtifactPresetSpec::Chart(spec) => {
            push_unique(&mut paths, &spec.x.field);
            for field in &spec.y {
                push_unique(&mut paths, &field.field);
            }
            if let Some(baseline) = &spec.baseline {
                push_unique(&mut paths, &baseline.field);
            }
        }
        ArtifactPresetSpec::Table(spec) => {
            if let Some(key) = &spec.key {
                push_unique(&mut paths, key);
            }
            for column in &spec.columns {
                push_unique(&mut paths, &column.field);
            }
        }
        ArtifactPresetSpec::Metrics(spec) => {
            for metric in &spec.metrics {
                push_unique(&mut paths, &metric.field);
            }
        }
        ArtifactPresetSpec::Board(spec) => {
            push_unique(&mut paths, &spec.key);
            push_unique(&mut paths, &spec.status);
            if let Some(card_title) = &spec.card_title {
                push_unique(&mut paths, card_title);
            }
            for field in &spec.detail {
                push_unique(&mut paths, &field.field);
            }
        }
    }
    paths
}

pub fn read_artifact_field(item: &Value, path: &str) -> Option<Value> {
    let mut cursor = item;
    for segment in path.split('.') {
        match cursor {
            Value::Array(items) => {
                let index = segment.parse::<i64>().ok().filter(|index| *index >= 0)?;
                cursor = items.get(usize::try_from(index).ok()?)?;
            }
            Value::Object(fields) => cursor = fields.get(segment)?,
            _ => return None,
        }
    }
    Some(cursor.clone())
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactItem {
    pub sequence: u64,
    pub site_id: String,
    pub ordinal: u64,
    pub item: Option<Value>,
    pub fields: Option<BTreeMap<String, Value>>,
}

pub fn parse_artifact_items(value: &Value) -> Vec<ArtifactItem> {
    value["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|entry| {
                    let sequence = entry["sequence"].as_u64()?;
                    let site_id = entry["siteId"].as_str()?.trim();
                    if site_id.is_empty() {
                        return None;
                    }
                    let ordinal = entry["ordinal"].as_u64()?;
                    let fields = entry["fields"].as_object().map(|fields| {
                        fields
                            .iter()
                            .map(|(key, value)| (key.clone(), value.clone()))
                            .collect::<BTreeMap<_, _>>()
                    });
                    let item = entry.get("item").filter(|item| !item.is_null()).cloned();
                    Some(ArtifactItem {
                        sequence,
                        site_id: site_id.to_owned(),
                        ordinal,
                        item,
                        fields,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn read_entry_field(entry: &ArtifactItem, path: &str) -> Option<Value> {
    if let Some(fields) = &entry.fields {
        return fields.get(path).cloned();
    }
    entry
        .item
        .as_ref()
        .and_then(|item| read_artifact_field(item, path))
}

pub fn format_artifact_value(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn to_finite_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64().filter(|value| value.is_finite()),
        Value::String(text) if !text.trim().is_empty() => text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite()),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChartSeriesModel {
    pub field: String,
    pub label: String,
    pub unit: Option<String>,
    pub color_index: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChartPointModel {
    pub sequence: u64,
    pub x: f64,
    pub x_label: String,
    pub values: Vec<Option<f64>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChartBaseline {
    pub value: f64,
    pub label: String,
    pub unit: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChartDomain {
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChartModel {
    pub title: Option<String>,
    pub description: Option<String>,
    pub chart_type: ChartType,
    pub scale: ChartScale,
    pub series: Vec<ChartSeriesModel>,
    pub points: Vec<ChartPointModel>,
    pub x_label: String,
    pub x_unit: Option<String>,
    pub x_numeric: bool,
    pub baseline: Option<ChartBaseline>,
    pub domain: Option<ChartDomain>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableColumnModel {
    pub field: String,
    pub label: String,
    pub unit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRowModel {
    pub id: String,
    pub sequence: u64,
    pub cells: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableModel {
    pub title: Option<String>,
    pub description: Option<String>,
    pub columns: Vec<TableColumnModel>,
    pub rows: Vec<TableRowModel>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MetricTileModel {
    pub field: String,
    pub label: String,
    pub unit: Option<String>,
    pub value: Option<String>,
    pub raw: Option<Value>,
    pub sequence: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MetricsModel {
    pub title: Option<String>,
    pub description: Option<String>,
    pub metrics: Vec<MetricTileModel>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardCardDetail {
    pub label: String,
    pub value: String,
    pub unit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardCardModel {
    pub id: String,
    pub sequence: u64,
    pub title: String,
    pub status: String,
    pub details: Vec<BoardCardDetail>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardColumnModel {
    pub id: String,
    pub other: bool,
    pub cards: Vec<BoardCardModel>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardModel {
    pub title: Option<String>,
    pub description: Option<String>,
    pub columns: Vec<BoardColumnModel>,
    pub card_count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ArtifactPresetModel {
    Chart(ChartModel),
    Table(TableModel),
    Metrics(MetricsModel),
    Board(BoardModel),
}

fn apply_chart(spec: &ChartSpec, items: &[ArtifactItem]) -> ChartModel {
    let series: Vec<ChartSeriesModel> = spec
        .y
        .iter()
        .enumerate()
        .map(|(index, field)| ChartSeriesModel {
            field: field.field.clone(),
            label: field.display_label().to_owned(),
            unit: field.unit.clone(),
            color_index: index,
        })
        .collect();
    struct RawPoint {
        sequence: u64,
        x: Value,
        values: Vec<Option<f64>>,
    }
    let mut raws: Vec<RawPoint> = Vec::new();
    let mut baseline: Option<ChartBaseline> = None;
    for entry in items {
        let Some(raw_x) = read_entry_field(entry, &spec.x.field) else {
            continue;
        };
        if raw_x.is_null() {
            continue;
        }
        let values: Vec<Option<f64>> = spec
            .y
            .iter()
            .map(|field| {
                let raw = read_entry_field(entry, &field.field)?;
                let value = to_finite_number(&raw)?;
                if spec.scale == ChartScale::Log && value <= 0.0 {
                    None
                } else {
                    Some(value)
                }
            })
            .collect();
        if baseline.is_none()
            && let Some(field) = &spec.baseline
            && let Some(raw) = read_entry_field(entry, &field.field)
            && let Some(value) = to_finite_number(&raw)
            && !(spec.scale == ChartScale::Log && value <= 0.0)
        {
            baseline = Some(ChartBaseline {
                value,
                label: field.display_label().to_owned(),
                unit: field.unit.clone(),
            });
        }
        raws.push(RawPoint {
            sequence: entry.sequence,
            x: raw_x,
            values,
        });
    }
    let numeric_x = !raws.is_empty() && raws.iter().all(|raw| to_finite_number(&raw.x).is_some());
    if numeric_x {
        raws.sort_by(|left, right| {
            let left_x = to_finite_number(&left.x).unwrap_or(0.0);
            let right_x = to_finite_number(&right.x).unwrap_or(0.0);
            left_x
                .partial_cmp(&right_x)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.sequence.cmp(&right.sequence))
        });
    }
    let points: Vec<ChartPointModel> = raws
        .into_iter()
        .enumerate()
        .map(|(index, raw)| ChartPointModel {
            sequence: raw.sequence,
            x: if numeric_x {
                to_finite_number(&raw.x).unwrap_or(index as f64)
            } else {
                index as f64
            },
            x_label: format_artifact_value(&raw.x),
            values: raw.values,
        })
        .collect();
    let y_values: Vec<f64> = points
        .iter()
        .flat_map(|point| point.values.iter().flatten().copied())
        .collect();
    let domain = if !points.is_empty() && !y_values.is_empty() {
        let x_min = points
            .iter()
            .map(|point| point.x)
            .fold(f64::INFINITY, f64::min);
        let x_max = points
            .iter()
            .map(|point| point.x)
            .fold(f64::NEG_INFINITY, f64::max);
        let y_min = y_values.iter().copied().fold(f64::INFINITY, f64::min);
        let y_max = y_values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        Some(ChartDomain {
            x_min,
            x_max,
            y_min,
            y_max,
        })
    } else {
        None
    };
    ChartModel {
        title: spec.title.clone(),
        description: spec.description.clone(),
        chart_type: spec.chart_type,
        scale: spec.scale,
        series,
        points,
        x_label: spec.x.display_label().to_owned(),
        x_unit: spec.x.unit.clone(),
        x_numeric: numeric_x,
        baseline,
        domain,
    }
}

fn apply_table(spec: &TableSpec, items: &[ArtifactItem]) -> TableModel {
    let columns: Vec<TableColumnModel> = spec
        .columns
        .iter()
        .map(|column| TableColumnModel {
            field: column.field.clone(),
            label: column.display_label().to_owned(),
            unit: column.unit.clone(),
        })
        .collect();
    let mut rows: Vec<TableRowModel> = Vec::new();
    let mut index_by_id: BTreeMap<String, usize> = BTreeMap::new();
    for entry in items {
        let key_value = spec
            .key
            .as_deref()
            .and_then(|key| read_entry_field(entry, key));
        let id = if let Some(value) = key_value.as_ref().filter(|value| !value.is_null()) {
            format_artifact_value(value)
        } else {
            format!("{}@{}", entry.site_id, entry.ordinal)
        };
        let cells = spec
            .columns
            .iter()
            .map(|column| {
                read_entry_field(entry, &column.field)
                    .map(|value| format_artifact_value(&value))
                    .unwrap_or_default()
            })
            .collect();
        let row = TableRowModel {
            id: id.clone(),
            sequence: entry.sequence,
            cells,
        };
        if let Some(index) = index_by_id.get(&id).copied() {
            rows[index] = row;
        } else {
            index_by_id.insert(id, rows.len());
            rows.push(row);
        }
    }
    TableModel {
        title: spec.title.clone(),
        description: spec.description.clone(),
        columns,
        rows,
    }
}

fn apply_metrics(spec: &MetricsSpec, items: &[ArtifactItem]) -> MetricsModel {
    let mut metrics: Vec<MetricTileModel> = spec
        .metrics
        .iter()
        .map(|metric| MetricTileModel {
            field: metric.field.clone(),
            label: metric.display_label().to_owned(),
            unit: metric.unit.clone(),
            value: None,
            raw: None,
            sequence: None,
        })
        .collect();
    for entry in items {
        for tile in metrics.iter_mut() {
            let Some(raw) = read_entry_field(entry, &tile.field) else {
                continue;
            };
            if raw.is_null() {
                continue;
            }
            tile.value = Some(format_artifact_value(&raw));
            tile.raw = Some(raw);
            tile.sequence = Some(entry.sequence);
        }
    }
    MetricsModel {
        title: spec.title.clone(),
        description: spec.description.clone(),
        metrics,
    }
}

fn apply_board(spec: &BoardSpec, items: &[ArtifactItem]) -> BoardModel {
    let mut cards: Vec<BoardCardModel> = Vec::new();
    let mut index_by_id: BTreeMap<String, usize> = BTreeMap::new();
    for entry in items {
        let Some(key_raw) = read_entry_field(entry, &spec.key) else {
            continue;
        };
        if key_raw.is_null() {
            continue;
        }
        let id = format_artifact_value(&key_raw);
        let status = read_entry_field(entry, &spec.status)
            .map(|value| format_artifact_value(&value))
            .unwrap_or_default();
        let title = spec
            .card_title
            .as_deref()
            .and_then(|field| read_entry_field(entry, field))
            .filter(|value| !value.is_null())
            .map(|value| format_artifact_value(&value))
            .unwrap_or_else(|| id.clone());
        let details = spec
            .detail
            .iter()
            .map(|field| BoardCardDetail {
                label: field.display_label().to_owned(),
                value: read_entry_field(entry, &field.field)
                    .map(|value| format_artifact_value(&value))
                    .unwrap_or_default(),
                unit: field.unit.clone(),
            })
            .collect();
        let card = BoardCardModel {
            id: id.clone(),
            sequence: entry.sequence,
            title,
            status,
            details,
        };
        if let Some(index) = index_by_id.get(&id).copied() {
            cards[index] = card;
        } else {
            index_by_id.insert(id, cards.len());
            cards.push(card);
        }
    }
    let mut columns: Vec<BoardColumnModel> = spec
        .columns
        .iter()
        .map(|column| BoardColumnModel {
            id: column.clone(),
            other: false,
            cards: Vec::new(),
        })
        .collect();
    let mut other = BoardColumnModel {
        id: "__other__".to_owned(),
        other: true,
        cards: Vec::new(),
    };
    for card in &cards {
        if let Some(column) = columns.iter_mut().find(|column| column.id == card.status) {
            column.cards.push(card.clone());
        } else {
            other.cards.push(card.clone());
        }
    }
    if !other.cards.is_empty() {
        columns.push(other);
    }
    BoardModel {
        title: spec.title.clone(),
        description: spec.description.clone(),
        columns,
        card_count: cards.len(),
    }
}

pub fn apply_artifact_items(
    spec: &ArtifactPresetSpec,
    items: &[ArtifactItem],
) -> ArtifactPresetModel {
    match spec {
        ArtifactPresetSpec::Chart(spec) => ArtifactPresetModel::Chart(apply_chart(spec, items)),
        ArtifactPresetSpec::Table(spec) => ArtifactPresetModel::Table(apply_table(spec, items)),
        ArtifactPresetSpec::Metrics(spec) => {
            ArtifactPresetModel::Metrics(apply_metrics(spec, items))
        }
        ArtifactPresetSpec::Board(spec) => ArtifactPresetModel::Board(apply_board(spec, items)),
    }
}

pub fn load_preset_artifact_model(
    client: &KernelClient,
    session_id: &str,
    run_id: &str,
    artifact: &WorkflowArtifact,
) -> Result<ArtifactPresetModel, String> {
    if !is_preset_kind(&artifact.kind) {
        return Err("该产物不是预置看板。".to_owned());
    }
    let raw_spec = artifact
        .spec
        .as_ref()
        .ok_or_else(|| "产物缺少看板规格，无法渲染。".to_owned())?;
    let spec = parse_artifact_preset_spec(&artifact.kind, raw_spec)
        .ok_or_else(|| "产物看板规格无效，无法渲染。".to_owned())?;
    let fields = artifact_preset_field_paths(&spec);
    let mut after_sequence: Option<u64> = None;
    let mut items: Vec<ArtifactItem> = Vec::new();
    loop {
        let value = client.workflow_run_artifact_data(
            session_id,
            run_id,
            &artifact.id,
            after_sequence,
            ARTIFACT_DATA_PAGE_LIMIT,
            if fields.is_empty() {
                None
            } else {
                Some(fields.as_slice())
            },
        )?;
        let page_items = parse_artifact_items(&value);
        let last_sequence = page_items.last().map(|item| item.sequence);
        items.extend(page_items);
        let has_more = value["hasMore"].as_bool() == Some(true);
        if !has_more
            || items.len() >= ARTIFACT_DATA_MAX_ITEMS
            || last_sequence.is_none()
            || last_sequence == after_sequence
        {
            break;
        }
        after_sequence = last_sequence;
    }
    if items.len() > ARTIFACT_DATA_MAX_ITEMS {
        items.truncate(ARTIFACT_DATA_MAX_ITEMS);
    }
    Ok(apply_artifact_items(&spec, &items))
}

#[cfg(test)]
mod tests {
    use super::{
        ArtifactPresetModel, apply_artifact_items, artifact_preset_field_paths,
        parse_artifact_items, parse_artifact_preset_spec, read_artifact_field,
    };
    use serde_json::json;

    #[test]
    fn parses_preset_specs_and_field_paths() {
        let chart = parse_artifact_preset_spec(
            "chart",
            &json!({
                "title": "耗时",
                "type": "bar",
                "x": {"field": "step", "label": "步骤"},
                "y": ["ms", {"field": "p95", "label": "P95", "unit": "s"}],
                "scale": "log",
                "baseline": {"field": "limit", "label": "上限"}
            }),
        )
        .expect("chart spec");
        assert_eq!(
            artifact_preset_field_paths(&chart),
            vec!["step", "ms", "p95", "limit"]
        );
        match chart {
            super::ArtifactPresetSpec::Chart(spec) => {
                assert_eq!(spec.chart_type, super::ChartType::Bar);
                assert_eq!(spec.scale, super::ChartScale::Log);
                assert_eq!(spec.y.len(), 2);
                assert_eq!(spec.y[1].display_label(), "P95");
                assert_eq!(spec.y[1].unit.as_deref(), Some("s"));
            }
            _ => panic!("expected chart"),
        }

        let table = parse_artifact_preset_spec(
            "table",
            &json!({
                "key": "id",
                "columns": ["id", {"field": "score", "unit": "分"}]
            }),
        )
        .expect("table spec");
        assert_eq!(artifact_preset_field_paths(&table), vec!["id", "score"]);

        let metrics = parse_artifact_preset_spec("metrics", &json!({"metrics": ["acc"]}))
            .expect("metrics spec");
        assert_eq!(artifact_preset_field_paths(&metrics), vec!["acc"]);

        let board = parse_artifact_preset_spec(
            "board",
            &json!({
                "key": "id",
                "status": "state",
                "columns": ["todo", "done"],
                "cardTitle": "name",
                "detail": ["owner"]
            }),
        )
        .expect("board spec");
        assert_eq!(
            artifact_preset_field_paths(&board),
            vec!["id", "state", "name", "owner"]
        );

        assert!(parse_artifact_preset_spec("chart", &json!({"x": "a"})).is_none());
        assert!(
            parse_artifact_preset_spec(
                "board",
                &json!({"key": "id", "status": "s", "columns": []})
            )
            .is_none()
        );
        assert!(parse_artifact_preset_spec("other", &json!({})).is_none());
    }

    #[test]
    fn applies_table_metrics_and_board_items() {
        let items = parse_artifact_items(&json!({
            "items": [
                {"sequence": 1, "siteId": "a", "ordinal": 0, "fields": {"id": "r1", "score": 1}},
                {"sequence": 2, "siteId": "a", "ordinal": 1, "fields": {"id": "r2", "score": "2"}},
                {"sequence": 3, "siteId": "a", "ordinal": 2, "fields": {"id": "r1", "score": 3}},
                {"sequence": 4, "siteId": "b", "ordinal": 0, "item": {"id": "r3", "score": 9}},
                {"siteId": "missing-sequence", "ordinal": 0}
            ]
        }));
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].fields.as_ref().map(|fields| fields.len()), Some(2));
        assert_eq!(
            read_artifact_field(&json!({"a": {"b": [10, 20]}}), "a.b.1"),
            Some(json!(20))
        );
        assert_eq!(read_artifact_field(&json!({"a": {"b": 1}}), "a.c"), None);

        let table_spec =
            parse_artifact_preset_spec("table", &json!({"key": "id", "columns": ["id", "score"]}))
                .expect("table spec");
        match apply_artifact_items(&table_spec, &items) {
            ArtifactPresetModel::Table(model) => {
                assert_eq!(model.columns.len(), 2);
                assert_eq!(model.rows.len(), 3);
                assert_eq!(model.rows[0].id, "r1");
                assert_eq!(model.rows[0].sequence, 3);
                assert_eq!(model.rows[0].cells, vec!["r1", "3"]);
                assert_eq!(model.rows[1].cells, vec!["r2", "2"]);
                assert_eq!(model.rows[2].id, "r3");
            }
            other => panic!("unexpected model: {other:?}"),
        }

        let metrics_spec = parse_artifact_preset_spec(
            "metrics",
            &json!({"metrics": [{"field": "score", "label": "得分"}, "missing"]}),
        )
        .expect("metrics spec");
        match apply_artifact_items(&metrics_spec, &items) {
            ArtifactPresetModel::Metrics(model) => {
                assert_eq!(model.metrics[0].value.as_deref(), Some("9"));
                assert_eq!(model.metrics[0].sequence, Some(4));
                assert!(model.metrics[1].value.is_none());
            }
            other => panic!("unexpected model: {other:?}"),
        }

        let board_items = vec![
            super::ArtifactItem {
                sequence: 10,
                site_id: "a".to_owned(),
                ordinal: 0,
                item: None,
                fields: Some(
                    [
                        ("id".to_owned(), json!("t1")),
                        ("state".to_owned(), json!("todo")),
                        ("name".to_owned(), json!("任务一")),
                        ("owner".to_owned(), json!("甲")),
                    ]
                    .into_iter()
                    .collect(),
                ),
            },
            super::ArtifactItem {
                sequence: 11,
                site_id: "a".to_owned(),
                ordinal: 1,
                item: None,
                fields: Some(
                    [
                        ("id".to_owned(), json!("t1")),
                        ("state".to_owned(), json!("done")),
                        ("name".to_owned(), json!("任务一")),
                        ("owner".to_owned(), json!("乙")),
                    ]
                    .into_iter()
                    .collect(),
                ),
            },
            super::ArtifactItem {
                sequence: 12,
                site_id: "a".to_owned(),
                ordinal: 2,
                item: None,
                fields: Some(
                    [
                        ("id".to_owned(), json!("t2")),
                        ("state".to_owned(), json!("blocked")),
                        ("name".to_owned(), json!("任务二")),
                    ]
                    .into_iter()
                    .collect(),
                ),
            },
        ];
        let board_spec = parse_artifact_preset_spec(
            "board",
            &json!({
                "key": "id",
                "status": "state",
                "columns": ["todo", "done"],
                "cardTitle": "name",
                "detail": ["owner"]
            }),
        )
        .expect("board spec");
        match apply_artifact_items(&board_spec, &board_items) {
            ArtifactPresetModel::Board(model) => {
                assert_eq!(model.card_count, 2);
                assert_eq!(model.columns.len(), 3);
                assert!(model.columns[0].cards.is_empty());
                assert_eq!(model.columns[1].cards[0].id, "t1");
                assert_eq!(model.columns[1].cards[0].details[0].value, "乙");
                assert!(model.columns[2].other);
                assert_eq!(model.columns[2].cards[0].id, "t2");
            }
            other => panic!("unexpected model: {other:?}"),
        }
    }

    #[test]
    fn applies_chart_numeric_ordering_log_filter_and_baseline() {
        let spec = parse_artifact_preset_spec(
            "chart",
            &json!({
                "type": "line",
                "x": "step",
                "y": ["ms", "p95"],
                "scale": "log",
                "baseline": "limit"
            }),
        )
        .expect("chart spec");
        let items = parse_artifact_items(&json!({
            "items": [
                {"sequence": 1, "siteId": "a", "ordinal": 0, "fields": {"step": 2, "ms": 200, "p95": 0}},
                {"sequence": 2, "siteId": "a", "ordinal": 1, "fields": {"step": 1, "ms": 100, "p95": 50, "limit": 80}},
                {"sequence": 3, "siteId": "a", "ordinal": 2, "fields": {"step": 3, "ms": 300}}
            ]
        }));
        match apply_artifact_items(&spec, &items) {
            ArtifactPresetModel::Chart(model) => {
                assert!(model.x_numeric);
                assert_eq!(model.points.len(), 3);
                assert_eq!(model.points[0].x, 1.0);
                assert_eq!(model.points[2].x, 3.0);
                assert_eq!(model.points[0].values, vec![Some(100.0), Some(50.0)]);
                assert_eq!(model.points[2].values, vec![Some(300.0), None]);
                assert_eq!(model.baseline.as_ref().map(|line| line.value), Some(80.0));
                let domain = model.domain.expect("domain");
                assert_eq!((domain.x_min, domain.x_max), (1.0, 3.0));
                assert_eq!((domain.y_min, domain.y_max), (50.0, 300.0));
            }
            other => panic!("unexpected model: {other:?}"),
        }

        let string_x_spec =
            parse_artifact_preset_spec("chart", &json!({"x": "label", "y": "value"}))
                .expect("chart spec");
        let string_items = parse_artifact_items(&json!({
            "items": [
                {"sequence": 1, "siteId": "a", "ordinal": 0, "item": {"label": "b", "value": 2}},
                {"sequence": 2, "siteId": "a", "ordinal": 1, "item": {"label": "a", "value": 1}}
            ]
        }));
        match apply_artifact_items(&string_x_spec, &string_items) {
            ArtifactPresetModel::Chart(model) => {
                assert!(!model.x_numeric);
                assert_eq!(model.points[0].x_label, "b");
                assert_eq!(model.points[1].x, 1.0);
            }
            other => panic!("unexpected model: {other:?}"),
        }
    }
}
