//! 任务分组组织仓库（W1-05）：与 Node `TaskGroupRepository` 相同的表结构与语义。
//!
//! 分组是 tasks-index 的界面组织状态：`task_groups` / `task_group_members` /
//! `task_group_view_node_orders` / `task_group_admissions`。本模块只操作 SQLite，
//! 不触碰内核会话事实；菜单移动与拖拽移动共用同一 `move_node` 原子语义。

use std::collections::{BTreeSet, HashSet};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

use crate::task_index::{db_error, now_millis};

pub const CRON_DEFAULT_GROUP_ID: &str = "nibi-default-group-cron";
pub const GROUP_COLORS: [&str; 7] = ["gray", "red", "orange", "yellow", "green", "blue", "purple"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskGroup {
    pub id: String,
    pub title: String,
    pub color: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskGroupMember {
    pub group_id: String,
    pub workspace_key: String,
    pub workspace_path: String,
    pub workspace_identity: Option<String>,
    pub task_id: String,
    pub sort_order: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskGroupOrder {
    pub node_type: String,
    pub node_key: String,
    pub sort_order: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TaskGroupStructure {
    pub groups: Vec<TaskGroup>,
    pub members: Vec<TaskGroupMember>,
    pub order: Vec<TaskGroupOrder>,
}

impl TaskGroupStructure {
    pub fn parent_of(&self, workspace_key: &str, task_id: &str) -> Option<String> {
        self.members
            .iter()
            .find(|member| member.workspace_key == workspace_key && member.task_id == task_id)
            .map(|member| member.group_id.clone())
    }

    pub fn group(&self, id: &str) -> Option<&TaskGroup> {
        self.groups.iter().find(|group| group.id == id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupTaskRef {
    pub host_id: String,
    pub workspace_path: String,
    pub workspace_identity: Option<String>,
    pub task_id: String,
}

impl GroupTaskRef {
    pub fn workspace_key(&self) -> String {
        self.workspace_identity
            .as_deref()
            .map(str::trim)
            .filter(|identity| !identity.is_empty())
            .unwrap_or(&self.workspace_path)
            .to_owned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupTaskFact {
    pub task: GroupTaskRef,
    pub cron_automation_id: Option<String>,
    pub created_at: Option<i64>,
    pub archived: bool,
    pub deleted: bool,
}

impl GroupTaskFact {
    pub fn new(
        workspace_path: impl Into<String>,
        task_id: impl Into<String>,
        created_at: Option<i64>,
        archived: bool,
        deleted: bool,
    ) -> Self {
        Self {
            task: GroupTaskRef {
                host_id: "local".to_owned(),
                workspace_path: workspace_path.into(),
                workspace_identity: None,
                task_id: task_id.into(),
            },
            cron_automation_id: None,
            created_at,
            archived,
            deleted,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupNode {
    Group { group_id: String },
    Task { task: GroupTaskRef },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorSide {
    Before,
    After,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveGroupNode {
    pub node: GroupNode,
    pub source_group_id: Option<String>,
    pub group_id: Option<String>,
    pub anchor: Option<(GroupNode, AnchorSide)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub task: GroupTaskRef,
    pub group_id: Option<String>,
    pub creation_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OrderedNode {
    node_type: &'static str,
    key: String,
}

impl OrderedNode {
    fn is_group(&self, group_id: &str) -> bool {
        self.node_type == "group" && self.key == group_id
    }

    fn equals(&self, node_type: &str, key: &str) -> bool {
        self.node_type == node_type && self.key == key
    }
}

pub fn group_task_key(task: &GroupTaskRef) -> String {
    serde_json::to_string(&json!([task.workspace_key(), task.task_id]))
        .unwrap_or_else(|_| format!("[\"{}\",\"{}\"]", task.workspace_key(), task.task_id))
}

fn parse_task_key(key: &str) -> Option<(String, String)> {
    let value: Value = serde_json::from_str(key).ok()?;
    let array = value.as_array()?;
    Some((
        array.first()?.as_str()?.to_owned(),
        array.get(1)?.as_str()?.to_owned(),
    ))
}

fn node_key(node: &GroupNode) -> (&'static str, String) {
    match node {
        GroupNode::Group { group_id } => ("group", group_id.clone()),
        GroupNode::Task { task } => ("task", group_task_key(task)),
    }
}

pub(crate) fn read(conn: &Connection) -> Result<TaskGroupStructure, String> {
    let groups: Vec<TaskGroup> = {
        let mut statement = conn
            .prepare(
                "SELECT group_id,title,coalesce(color,'gray'),created_at,updated_at FROM task_groups ORDER BY created_at,group_id",
            )
            .map_err(db_error)?;
        let rows = statement
            .query_map([], |row| {
                Ok(TaskGroup {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    color: row.get(2)?,
                    created_at: row.get(3)?,
                    updated_at: row.get(4)?,
                })
            })
            .map_err(db_error)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(db_error)?);
        }
        out
    };
    let members: Vec<TaskGroupMember> = {
        let mut statement = conn
            .prepare(
                "SELECT group_id,workspace_key,workspace_path,workspace_identity,task_id,coalesce(sort_order,-added_at) AS sortOrder
                 FROM task_group_members ORDER BY sortOrder,workspace_key,task_id",
            )
            .map_err(db_error)?;
        let rows = statement
            .query_map([], |row| {
                Ok(TaskGroupMember {
                    group_id: row.get(0)?,
                    workspace_key: row.get(1)?,
                    workspace_path: row.get(2)?,
                    workspace_identity: row.get(3)?,
                    task_id: row.get(4)?,
                    sort_order: row.get(5)?,
                })
            })
            .map_err(db_error)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(db_error)?);
        }
        out
    };
    let order: Vec<TaskGroupOrder> = {
        let mut statement = conn
            .prepare(
                "SELECT node_type,node_key,sort_order FROM task_group_view_node_orders ORDER BY sort_order,node_type,node_key",
            )
            .map_err(db_error)?;
        let rows = statement
            .query_map([], |row| {
                Ok(TaskGroupOrder {
                    node_type: row.get(0)?,
                    node_key: row.get(1)?,
                    sort_order: row.get(2)?,
                })
            })
            .map_err(db_error)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(db_error)?);
        }
        out
    };
    Ok(TaskGroupStructure {
        groups,
        members,
        order,
    })
}

fn has_group(conn: &Connection, id: &str) -> Result<bool, String> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM task_groups WHERE group_id=?",
            params![id],
            |_| Ok(()),
        )
        .optional()
        .map_err(db_error)?
        .is_some())
}

fn parent_of(conn: &Connection, task: &GroupTaskRef) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT group_id FROM task_group_members WHERE workspace_key=? AND task_id=?",
        params![task.workspace_key(), task.task_id],
        |row| row.get(0),
    )
    .optional()
    .map_err(db_error)
}

fn children(conn: &Connection, group_id: Option<&str>) -> Result<Vec<OrderedNode>, String> {
    let structure = read(conn)?;
    if let Some(group_id) = group_id {
        return Ok(structure
            .members
            .iter()
            .filter(|member| member.group_id == group_id)
            .map(|member| OrderedNode {
                node_type: "task",
                key: serde_json::to_string(&json!([member.workspace_key, member.task_id]))
                    .unwrap_or_default(),
            })
            .collect());
    }
    let members: BTreeSet<String> = structure
        .members
        .iter()
        .map(|member| {
            serde_json::to_string(&json!([member.workspace_key, member.task_id]))
                .unwrap_or_default()
        })
        .collect();
    let groups: BTreeSet<String> = structure
        .groups
        .iter()
        .map(|group| group.id.clone())
        .collect();
    let mut nodes: Vec<OrderedNode> = structure
        .order
        .iter()
        .filter_map(|node| {
            if node.node_type == "group" && groups.contains(&node.node_key) {
                Some(OrderedNode {
                    node_type: "group",
                    key: node.node_key.clone(),
                })
            } else if node.node_type == "task" && !members.contains(&node.node_key) {
                Some(OrderedNode {
                    node_type: "task",
                    key: node.node_key.clone(),
                })
            } else {
                None
            }
        })
        .collect();
    let ordered_groups: BTreeSet<String> = nodes
        .iter()
        .filter(|node| node.node_type == "group")
        .map(|node| node.key.clone())
        .collect();
    for group in &structure.groups {
        if !ordered_groups.contains(&group.id) {
            nodes.push(OrderedNode {
                node_type: "group",
                key: group.id.clone(),
            });
        }
    }
    Ok(nodes)
}

fn write_order(
    conn: &Connection,
    nodes: &[OrderedNode],
    group_id: Option<&str>,
    now: i64,
) -> Result<(), String> {
    for (position, node) in nodes.iter().enumerate() {
        if let Some(group_id) = group_id {
            let Some((workspace_key, task_id)) = parse_task_key(&node.key) else {
                continue;
            };
            conn.execute(
                "UPDATE task_group_members SET sort_order=?,updated_at=? WHERE group_id=? AND workspace_key=? AND task_id=?",
                params![position as i64, now, group_id, workspace_key, task_id],
            )
            .map_err(db_error)?;
        } else {
            conn.execute(
                "INSERT INTO task_group_view_node_orders(node_type,node_key,sort_order,created_at,updated_at)
                 VALUES(?,?,?,?,?)
                 ON CONFLICT(node_type,node_key) DO UPDATE SET sort_order=excluded.sort_order,updated_at=excluded.updated_at",
                params![node.node_type, node.key, position as i64, now, now],
            )
            .map_err(db_error)?;
        }
    }
    Ok(())
}

fn mark_organized(conn: &Connection, workspace_key: &str, task_id: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO task_group_admissions(workspace_key,task_id,user_organized) VALUES(?,?,1)
         ON CONFLICT(workspace_key,task_id) DO UPDATE SET user_organized=1",
        params![workspace_key, task_id],
    )
    .map_err(db_error)?;
    Ok(())
}

pub(crate) fn save(
    conn: &mut Connection,
    id: Option<&str>,
    title: Option<&str>,
    color: Option<&str>,
) -> Result<TaskGroup, String> {
    let title = title.map(str::trim);
    if title.is_some_and(|title| title.is_empty()) {
        return Err("task-group.title-required".to_owned());
    }
    if title.is_some_and(|title| title.chars().count() > 200) {
        return Err("task-group.title-too-long".to_owned());
    }
    if let Some(color) = color
        && !GROUP_COLORS.contains(&color)
    {
        return Err("task-group.invalid-color".to_owned());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_error)?;
    let previous = match id {
        Some(id) => Some(
            read(&tx)?
                .groups
                .into_iter()
                .find(|group| group.id == id)
                .ok_or_else(|| "task-group.not-found".to_owned())?,
        ),
        None => None,
    };
    let now = now_millis();
    let group = TaskGroup {
        id: previous
            .as_ref()
            .map(|group| group.id.clone())
            .unwrap_or_else(crate::project_storage::new_uuid),
        title: title
            .map(str::to_owned)
            .or_else(|| previous.as_ref().map(|group| group.title.clone()))
            .unwrap_or_else(|| "New group".to_owned()),
        color: color
            .map(str::to_owned)
            .or_else(|| previous.as_ref().map(|group| group.color.clone()))
            .unwrap_or_else(|| "gray".to_owned()),
        created_at: previous
            .as_ref()
            .map(|group| group.created_at)
            .unwrap_or(now),
        updated_at: now,
    };
    if group.title.trim().is_empty() {
        return Err("task-group.title-required".to_owned());
    }
    tx.execute(
        "INSERT INTO task_groups(group_id,title,color,created_at,updated_at) VALUES(?,?,?,?,?)
         ON CONFLICT(group_id) DO UPDATE SET title=excluded.title,color=excluded.color,updated_at=excluded.updated_at",
        params![group.id, group.title, group.color, group.created_at, group.updated_at],
    )
    .map_err(db_error)?;
    if previous.is_none() {
        let mut nodes = vec![OrderedNode {
            node_type: "group",
            key: group.id.clone(),
        }];
        nodes.extend(
            children(&tx, None)?
                .into_iter()
                .filter(|node| !node.is_group(&group.id)),
        );
        write_order(&tx, &nodes, None, now)?;
    }
    tx.commit().map_err(db_error)?;
    Ok(group)
}

pub(crate) fn ungroup(conn: &mut Connection, id: &str) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_error)?;
    if !has_group(&tx, id)? {
        tx.commit().map_err(db_error)?;
        return Ok(());
    }
    let members = children(&tx, Some(id))?;
    let mut root: Vec<OrderedNode> = Vec::new();
    for node in children(&tx, None)? {
        if node.is_group(id) {
            root.extend(members.iter().cloned());
        } else {
            root.push(node);
        }
    }
    for member in &members {
        if let Some((workspace_key, task_id)) = parse_task_key(&member.key) {
            mark_organized(&tx, &workspace_key, &task_id)?;
        }
    }
    tx.execute(
        "DELETE FROM task_group_members WHERE group_id=?",
        params![id],
    )
    .map_err(db_error)?;
    tx.execute("DELETE FROM task_groups WHERE group_id=?", params![id])
        .map_err(db_error)?;
    tx.execute(
        "DELETE FROM task_group_view_node_orders WHERE node_type='group' AND node_key=?",
        params![id],
    )
    .map_err(db_error)?;
    write_order(&tx, &root, None, now_millis())?;
    tx.commit().map_err(db_error)?;
    Ok(())
}

fn move_inside(
    conn: &Connection,
    input: &MoveGroupNode,
    manual: bool,
    now: i64,
) -> Result<(), String> {
    let (node_type, node_key_value) = node_key(&input.node);
    let parent = match &input.node {
        GroupNode::Task { task } => parent_of(conn, task)?,
        GroupNode::Group { .. } => None,
    };
    if parent.as_deref() != input.source_group_id.as_deref() {
        return Err("task-group.stale-source".to_owned());
    }
    if let GroupNode::Group { group_id } = &input.node
        && (input.group_id.is_some() || !has_group(conn, group_id)?)
    {
        return Err("task-group.invalid-group".to_owned());
    }
    if let Some(group_id) = input.group_id.as_deref()
        && !has_group(conn, group_id)?
    {
        return Err("task-group.not-found".to_owned());
    }
    let mut destination: Vec<OrderedNode> = children(conn, input.group_id.as_deref())?
        .into_iter()
        .filter(|candidate| !candidate.equals(node_type, &node_key_value))
        .collect();
    let insert_index = match &input.anchor {
        Some((anchor_node, side)) => {
            let (anchor_type, anchor_key) = node_key(anchor_node);
            let index = destination
                .iter()
                .position(|candidate| candidate.equals(anchor_type, &anchor_key))
                .ok_or_else(|| "task-group.stale-anchor".to_owned())?;
            index + usize::from(*side == AnchorSide::After)
        }
        None => 0,
    };
    destination.insert(
        insert_index,
        OrderedNode {
            node_type,
            key: node_key_value,
        },
    );
    if let GroupNode::Task { task } = &input.node {
        let workspace_key = task.workspace_key();
        if manual {
            mark_organized(conn, &workspace_key, &task.task_id)?;
        }
        conn.execute(
            "DELETE FROM task_group_members WHERE workspace_key=? AND task_id=?",
            params![workspace_key, task.task_id],
        )
        .map_err(db_error)?;
        if let Some(group_id) = input.group_id.as_deref() {
            conn.execute(
                "INSERT INTO task_group_members(group_id,workspace_key,workspace_path,workspace_identity,task_id,sort_order,added_at,created_at,updated_at)
                 VALUES(?,?,?,?,?,0,?,?,?)",
                params![
                    group_id,
                    workspace_key,
                    task.workspace_path,
                    task.workspace_identity,
                    task.task_id,
                    now,
                    now,
                    now
                ],
            )
            .map_err(db_error)?;
        }
    }
    write_order(conn, &destination, input.group_id.as_deref(), now)?;
    Ok(())
}

pub(crate) fn move_node(conn: &mut Connection, input: &MoveGroupNode) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_error)?;
    move_inside(&tx, input, true, now_millis())?;
    tx.commit().map_err(db_error)?;
    Ok(())
}

fn admit_inside(
    conn: &Connection,
    facts: &[GroupTaskFact],
    placement: Option<&Placement>,
    now: i64,
) -> Result<(), String> {
    let mut ordered: Vec<&GroupTaskFact> = facts.iter().collect();
    ordered.sort_by_key(|fact| fact.created_at.unwrap_or(0));
    for fact in ordered {
        let task = &fact.task;
        let workspace_key = task.workspace_key();
        let key = group_task_key(task);
        if fact.deleted {
            conn.execute(
                "DELETE FROM task_group_members WHERE workspace_key=? AND task_id=?",
                params![workspace_key, task.task_id],
            )
            .map_err(db_error)?;
            conn.execute(
                "DELETE FROM task_group_view_node_orders WHERE node_type='task' AND node_key=?",
                params![key],
            )
            .map_err(db_error)?;
            mark_organized(conn, &workspace_key, &task.task_id)?;
            continue;
        }
        let admission: Option<(Option<String>, i64, Option<String>)> = conn
            .query_row(
                "SELECT system_kind,user_organized,creation_id FROM task_group_admissions WHERE workspace_key=? AND task_id=?",
                params![workspace_key, task.task_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(db_error)?;
        let (mut system_kind, user_organized, creation_id) = match admission {
            Some((system_kind, user_organized, creation_id)) => {
                (system_kind, user_organized != 0, creation_id)
            }
            None => {
                let has_member = parent_of(conn, task)?.is_some();
                let has_order = conn
                    .query_row(
                        "SELECT 1 FROM task_group_view_node_orders WHERE node_type='task' AND node_key=?",
                        params![key],
                        |_| Ok(()),
                    )
                    .optional()
                    .map_err(db_error)?
                    .is_some();
                let legacy = has_member || has_order;
                conn.execute(
                    "INSERT INTO task_group_admissions(workspace_key,task_id,user_organized) VALUES(?,?,?)",
                    params![workspace_key, task.task_id, legacy as i64],
                )
                .map_err(db_error)?;
                if !legacy {
                    let order: i64 = conn
                        .query_row(
                            "SELECT coalesce(min(sort_order),0)-1 FROM task_group_view_node_orders",
                            [],
                            |row| row.get(0),
                        )
                        .map_err(db_error)?;
                    conn.execute(
                        "INSERT INTO task_group_view_node_orders(node_type,node_key,sort_order,created_at,updated_at) VALUES('task',?,?,?,?)",
                        params![key, order, now, now],
                    )
                    .map_err(db_error)?;
                }
                (None, legacy, None)
            }
        };
        let next_system_kind = if fact.cron_automation_id.is_some() {
            Some("cron".to_owned())
        } else {
            None
        };
        if let Some(kind) = next_system_kind
            && system_kind.is_none()
        {
            conn.execute(
                "UPDATE task_group_admissions SET system_kind=? WHERE workspace_key=? AND task_id=?",
                params![kind, workspace_key, task.task_id],
            )
            .map_err(db_error)?;
            system_kind = Some(kind.clone());
            let _ = system_kind;
            if !user_organized && !fact.archived && parent_of(conn, task)?.is_none() {
                if !has_group(conn, CRON_DEFAULT_GROUP_ID)? {
                    conn.execute(
                        "INSERT INTO task_groups VALUES(?,?,?,?,?)",
                        params![CRON_DEFAULT_GROUP_ID, "cron", "blue", now, now],
                    )
                    .map_err(db_error)?;
                    let mut nodes = vec![OrderedNode {
                        node_type: "group",
                        key: CRON_DEFAULT_GROUP_ID.to_owned(),
                    }];
                    nodes.extend(
                        children(conn, None)?
                            .into_iter()
                            .filter(|node| !node.is_group(CRON_DEFAULT_GROUP_ID)),
                    );
                    write_order(conn, &nodes, None, now)?;
                }
                move_inside(
                    conn,
                    &MoveGroupNode {
                        node: GroupNode::Task { task: task.clone() },
                        source_group_id: None,
                        group_id: Some(CRON_DEFAULT_GROUP_ID.to_owned()),
                        anchor: None,
                    },
                    false,
                    now,
                )?;
            }
        }
        if let Some(placement) = placement
            && group_task_key(&placement.task) == key
            && creation_id.is_none()
        {
            if !user_organized {
                let source_group_id = parent_of(conn, task)?;
                let target_group_id = placement
                    .group_id
                    .as_deref()
                    .filter(|group_id| has_group(conn, group_id).unwrap_or(false))
                    .map(str::to_owned);
                move_inside(
                    conn,
                    &MoveGroupNode {
                        node: GroupNode::Task { task: task.clone() },
                        source_group_id,
                        group_id: target_group_id,
                        anchor: None,
                    },
                    true,
                    now,
                )?;
            }
            conn.execute(
                "UPDATE task_group_admissions SET creation_id=? WHERE workspace_key=? AND task_id=?",
                params![placement.creation_id, workspace_key, task.task_id],
            )
            .map_err(db_error)?;
            let _ = creation_id;
        }
    }
    Ok(())
}

pub(crate) fn admit(
    conn: &mut Connection,
    facts: &[GroupTaskFact],
    placement: Option<&Placement>,
) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_error)?;
    admit_inside(&tx, facts, placement, now_millis())?;
    tx.commit().map_err(db_error)?;
    Ok(())
}

pub(crate) fn admit_tx(
    conn: &Connection,
    facts: &[GroupTaskFact],
    placement: Option<&Placement>,
) -> Result<(), String> {
    admit_inside(conn, facts, placement, now_millis())
}

/// 按 Node `projectGroupedNodes` 投影规则，把当前工作区的任务按分组结构铺平。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupedRow<T> {
    Group { group: TaskGroup, tasks: Vec<T> },
    Task { task: T },
}

pub fn project_grouped_rows<T, F, K>(
    tasks: &[T],
    structure: &TaskGroupStructure,
    mut task_key: F,
    mut include: K,
) -> Vec<GroupedRow<T>>
where
    T: Clone,
    F: FnMut(&T) -> String,
    K: FnMut(&T) -> bool,
{
    use std::collections::HashMap;
    let mut visible: HashMap<String, T> = HashMap::new();
    let mut visible_order = Vec::new();
    for task in tasks {
        if !include(task) {
            continue;
        }
        let key = task_key(task);
        if let std::collections::hash_map::Entry::Vacant(entry) = visible.entry(key.clone()) {
            visible_order.push(key);
            entry.insert(task.clone());
        }
    }
    let groups: HashMap<&str, &TaskGroup> = structure
        .groups
        .iter()
        .map(|group| (group.id.as_str(), group))
        .collect();
    let mut member_keys = HashSet::new();
    let mut members: Vec<(String, Vec<T>)> = structure
        .groups
        .iter()
        .map(|group| (group.id.clone(), Vec::new()))
        .collect();
    let member_positions: HashMap<String, usize> = structure
        .groups
        .iter()
        .enumerate()
        .map(|(index, group)| (group.id.clone(), index))
        .collect();
    let mut sorted_members = structure.members.clone();
    sorted_members.sort_by_key(|member| member.sort_order);
    for member in sorted_members {
        if !groups.contains_key(member.group_id.as_str()) {
            continue;
        }
        let key = serde_json::to_string(&json!([member.workspace_key, member.task_id]))
            .unwrap_or_default();
        member_keys.insert(key.clone());
        if let Some(task) = visible.get(&key)
            && let Some(index) = member_positions.get(&member.group_id).copied()
        {
            members[index].1.push(task.clone());
        }
    }
    let mut root: Vec<(String, String)> = structure
        .order
        .iter()
        .filter(|node| node.node_type == "group" || node.node_type == "task")
        .map(|node| (node.node_type.clone(), node.node_key.clone()))
        .collect();
    let ordered: HashSet<(String, String)> = root.iter().cloned().collect();
    for group in &structure.groups {
        let pair = ("group".to_owned(), group.id.clone());
        if !ordered.contains(&pair) {
            root.push(pair);
        }
    }
    for key in &visible_order {
        let pair = ("task".to_owned(), key.clone());
        if !ordered.contains(&pair) && !member_keys.contains(key) {
            root.push(pair);
        }
    }
    let mut rows = Vec::new();
    for (node_type, key) in root {
        if node_type == "task" {
            if let Some(task) = visible.get(&key)
                && !member_keys.contains(&key)
            {
                rows.push(GroupedRow::Task { task: task.clone() });
            }
        } else if let Some(group) = groups.get(key.as_str())
            && let Some(index) = member_positions.get(&key).copied()
        {
            let group = (*group).clone();
            let group_tasks = std::mem::take(&mut members[index].1);
            rows.push(GroupedRow::Group {
                group,
                tasks: group_tasks,
            });
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_db() -> Connection {
        let conn = Connection::open_in_memory().expect("memory db");
        conn.execute_batch(
            "CREATE TABLE task_groups (
               group_id TEXT PRIMARY KEY, title TEXT NOT NULL, color TEXT NOT NULL DEFAULT 'gray',
               created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
             CREATE TABLE task_group_members (
               group_id TEXT NOT NULL, workspace_key TEXT NOT NULL, workspace_path TEXT NOT NULL,
               workspace_identity TEXT, task_id TEXT NOT NULL, sort_order INTEGER,
               added_at INTEGER NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
               PRIMARY KEY (workspace_key, task_id));
             CREATE TABLE task_group_view_node_orders (
               node_type TEXT NOT NULL, node_key TEXT NOT NULL, sort_order INTEGER NOT NULL,
               created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
               PRIMARY KEY (node_type, node_key));
             CREATE TABLE task_group_admissions (
               workspace_key TEXT NOT NULL, task_id TEXT NOT NULL, system_kind TEXT,
               user_organized INTEGER NOT NULL DEFAULT 0, creation_id TEXT,
               PRIMARY KEY (workspace_key, task_id));",
        )
        .expect("schema");
        conn
    }

    #[test]
    fn group_crud_move_and_ungroup_match_node_semantics() {
        let mut conn = open_db();
        let group = save(&mut conn, None, Some("工作"), Some("blue")).expect("create");
        let mut structure = read(&conn).expect("read");
        assert_eq!(structure.groups.len(), 1);
        assert_eq!(structure.order[0].node_key, group.id);

        let task = GroupTaskRef {
            host_id: "local".to_owned(),
            workspace_path: "/work".to_owned(),
            workspace_identity: None,
            task_id: "t1".to_owned(),
        };
        admit(
            &mut conn,
            &[GroupTaskFact::new("/work", "t1", Some(1), false, false)],
            None,
        )
        .expect("admit");
        structure = read(&conn).expect("read2");
        assert_eq!(structure.members.len(), 0);
        assert!(
            structure
                .order
                .iter()
                .any(|node| node.node_type == "task" && node.node_key == group_task_key(&task))
        );

        move_node(
            &mut conn,
            &MoveGroupNode {
                node: GroupNode::Task { task: task.clone() },
                source_group_id: None,
                group_id: Some(group.id.clone()),
                anchor: None,
            },
        )
        .expect("move into group");
        structure = read(&conn).expect("read3");
        assert_eq!(structure.members.len(), 1);
        assert_eq!(structure.members[0].group_id, group.id);

        let renamed =
            save(&mut conn, Some(&group.id), Some("新分组"), Some("red")).expect("rename");
        assert_eq!(renamed.title, "新分组");
        assert_eq!(renamed.created_at, group.created_at);

        ungroup(&mut conn, &group.id).expect("ungroup");
        structure = read(&conn).expect("read4");
        assert!(structure.groups.is_empty());
        assert!(structure.members.is_empty());
        assert!(
            structure
                .order
                .iter()
                .any(|node| node.node_type == "task" && node.node_key == group_task_key(&task))
        );
    }

    #[test]
    fn admit_cron_task_creates_default_group_once_and_respects_ungroup() {
        let mut conn = open_db();
        let mut fact = GroupTaskFact::new("/w", "cron-task", Some(2), false, false);
        fact.task.workspace_identity = None;
        fact.cron_automation_id = Some("a1".to_owned());
        admit(&mut conn, &[fact.clone()], None).expect("admit");
        let structure = read(&conn).expect("read");
        assert_eq!(structure.groups.len(), 1);
        assert_eq!(structure.groups[0].id, CRON_DEFAULT_GROUP_ID);
        assert_eq!(structure.members.len(), 1);
        ungroup(&mut conn, CRON_DEFAULT_GROUP_ID).expect("ungroup");
        admit(&mut conn, &[fact], None).expect("admit again");
        let structure = read(&conn).expect("read2");
        assert_eq!(structure.groups.len(), 0);
        assert_eq!(structure.members.len(), 0);
    }
}
