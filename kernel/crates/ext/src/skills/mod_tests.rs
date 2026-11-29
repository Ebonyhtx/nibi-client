//! 清单：去掉禁止模型调用的与未激活的条件 skill（ext.md §2.3、§2.6）。

use std::sync::Arc;

use nibi_kernel_api::ids::{MessageId, ToolUseId};
use nibi_kernel_api::message::{
    AssistantMessage, ContentBlock, ToolResultContent, UserMessage, UserOrigin,
};
use nibi_kernel_api::testing::MemoryEnvironment;
use serde_json::json;

use super::*;
use crate::test_support::{CWD, facts, workspace};

fn read(path: &str) -> Vec<Message> {
    vec![
        Message::Assistant(AssistantMessage {
            id: MessageId::new("a1"),
            content: vec![ContentBlock::ToolUse {
                id: ToolUseId::new("t1"),
                name: "Read".to_owned(),
                input: json!({"file_path": path}),
            }],
            model: "m".to_owned(),
            stop_reason: None,
            usage: None,
        }),
        Message::User(UserMessage {
            id: MessageId::new("u1"),
            content: vec![ContentBlock::ToolResult {
                tool_use_id: ToolUseId::new("t1"),
                content: vec![ToolResultContent::Text {
                    text: "x".to_owned(),
                }],
                is_error: false,
            }],
            origin: UserOrigin::ToolResult {
                assistant: MessageId::new("a1"),
            },
        }),
    ]
}

#[tokio::test]
async fn the_listing_hides_model_disabled_and_inactive_conditional_skills() {
    let dir = format!("{CWD}/.nibi/skills");
    let env = MemoryEnvironment::new(facts())
        .with_file(
            &format!("{dir}/always/SKILL.md"),
            "---\ndescription: Always\n---\n",
        )
        .with_file(
            &format!("{dir}/hidden/SKILL.md"),
            "---\ndescription: H\ndisable-model-invocation: true\n---\n",
        )
        .with_file(
            &format!("{dir}/ts/SKILL.md"),
            "---\ndescription: TS\npaths: src/**/*.ts\n---\n",
        );
    let env = Arc::new(env);
    let catalog = SkillCatalog::new(env.clone(), env);
    // 内置的 `loop`、`init`、`security-review` 排在最后（builtin_tests.rs 里测），这里只看文件 skill。
    let lines = |entries: Vec<ListingEntry>| -> Vec<String> {
        let mut lines: Vec<String> = entries.into_iter().map(|entry| entry.line).collect();
        lines.retain(|line| {
            !["- loop: ", "- init: ", "- security-review: "]
                .iter()
                .any(|builtin| line.starts_with(builtin))
        });
        lines
    };
    assert_eq!(
        lines(catalog.listing(&workspace(), &[], "").await),
        ["- always: Always"]
    );
    let history = read(&format!("{CWD}/src/main.ts"));
    assert_eq!(
        lines(catalog.listing(&workspace(), &history, "").await),
        ["- always: Always", "- ts: TS"]
    );
}

#[tokio::test]
async fn session_plugin_roots_do_not_leak_between_sessions() {
    let env = Arc::new(
        MemoryEnvironment::new(facts())
            .with_file(
                "/Users/dev/plugins/a/skills/alpha/SKILL.md",
                "---\ndescription: Alpha\n---\n",
            )
            .with_file(
                "/Users/dev/plugins/b/skills/beta/SKILL.md",
                "---\ndescription: Beta\n---\n",
            ),
    );
    let catalog = SkillCatalog::new(env.clone(), env);
    let a = SessionId::new("session-a");
    let b = SessionId::new("session-b");
    catalog.set_session_plugin_roots(
        a.clone(),
        vec![PluginSkillRoot {
            plugin: "alpha-kit".to_owned(),
            dir: "/Users/dev/plugins/a/skills".to_owned(),
        }],
    );
    catalog.set_session_plugin_roots(
        b.clone(),
        vec![PluginSkillRoot {
            plugin: "beta-kit".to_owned(),
            dir: "/Users/dev/plugins/b/skills".to_owned(),
        }],
    );
    let names = |skills: Vec<Arc<Skill>>| -> Vec<String> {
        skills
            .into_iter()
            .map(|skill| skill.name.clone())
            .filter(|name| name.contains(':'))
            .collect()
    };
    assert_eq!(
        names(catalog.skills_for(Some(&a), &workspace()).await),
        ["alpha-kit:alpha"]
    );
    assert_eq!(
        names(catalog.skills_for(Some(&b), &workspace()).await),
        ["beta-kit:beta"]
    );
    // 没有会话快照时回落到进程级根（这里是空的）：两个会话的插件不互相泄漏。
    assert!(names(catalog.skills(&workspace()).await).is_empty());
    catalog.clear_session(&a);
    assert!(names(catalog.skills_for(Some(&a), &workspace()).await).is_empty());
}

#[tokio::test]
async fn bundled_skill_roots_are_discovered_after_plugin_roots() {
    let env = Arc::new(
        MemoryEnvironment::new(facts())
            .with_file(
                "/Users/dev/bundled/skills/dynamic-workflows/SKILL.md",
                "---\ndescription: Workflow authoring\n---\nBody.\n",
            )
            .with_file(
                "/Users/dev/plugins/a/skills/dynamic-workflows/SKILL.md",
                "---\ndescription: Plugin copy\n---\nPlugin body.\n",
            ),
    );
    let catalog = SkillCatalog::new(env.clone(), env);
    catalog.set_extra_roots(vec!["/Users/dev/bundled/skills".to_owned()]);
    // 没有插件时 bundled 根可见。
    let skill = catalog
        .find(&workspace(), "dynamic-workflows")
        .await
        .expect("bundled skill");
    assert_eq!(skill.source, SkillSource::Bundled);
    assert_eq!(skill.description, "Workflow authoring");

    // 插件同名时插件在前（Node：bundled 追加在插件根之后）。
    catalog.set_plugin_roots(vec![PluginSkillRoot {
        plugin: "kit".to_owned(),
        dir: "/Users/dev/plugins/a/skills".to_owned(),
    }]);
    let skill = catalog
        .find(&workspace(), "kit:dynamic-workflows")
        .await
        .expect("plugin skill");
    assert_eq!(
        skill.source,
        SkillSource::Plugin {
            plugin: "kit".to_owned()
        }
    );
}

#[tokio::test]
async fn disabled_skills_and_the_global_switch_hide_skills() {
    let env = Arc::new(MemoryEnvironment::new(facts()).with_file(
        "/Users/dev/project/.nibi/skills/greet/SKILL.md",
        "---\ndescription: Greet\n---\nBody.\n",
    ));
    let catalog = SkillCatalog::new(env.clone(), env);
    assert!(catalog.find(&workspace(), "greet").await.is_some());

    catalog.set_disabled_paths(vec![
        "/Users/dev/project/.nibi/skills/greet/SKILL.md".to_owned(),
    ]);
    assert!(catalog.find(&workspace(), "greet").await.is_none());

    catalog.set_disabled_paths(Vec::new());
    catalog.set_enabled(false);
    assert!(catalog.find(&workspace(), "greet").await.is_none());
}

/// 探针与根集合都可控的实时来源：`set` 模拟入口侧的插件启停/安装/卸载，`resolves` 给
/// memoize 断言用（指纹没变时目录不做全量解析）。
struct FakeSource {
    state: std::sync::Mutex<FakeState>,
    resolves: std::sync::atomic::AtomicUsize,
}

#[derive(Default)]
struct FakeState {
    identity: Option<String>,
    roots: Vec<PluginSkillRoot>,
    fail: bool,
}

impl FakeSource {
    fn new(identity: &str, roots: Vec<PluginSkillRoot>) -> Self {
        Self {
            state: std::sync::Mutex::new(FakeState {
                identity: Some(identity.to_owned()),
                roots,
                fail: false,
            }),
            resolves: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn set(&self, identity: &str, roots: Vec<PluginSkillRoot>) {
        let mut state = self.state.lock().unwrap();
        state.identity = Some(identity.to_owned());
        state.roots = roots;
    }

    fn fail_resolutions(&self) {
        self.state.lock().unwrap().fail = true;
    }

    fn resolve_count(&self) -> usize {
        self.resolves.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl SessionSkillRootSource for FakeSource {
    async fn identity(&self, _workspace: &WorkspaceRef) -> Option<String> {
        self.state.lock().unwrap().identity.clone()
    }

    async fn skill_roots(&self, _workspace: &WorkspaceRef) -> Result<Vec<PluginSkillRoot>, String> {
        self.resolves
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let state = self.state.lock().unwrap();
        if state.fail {
            return Err("fake source failure".to_owned());
        }
        Ok(state.roots.clone())
    }
}

fn root(plugin: &str, dir: &str) -> PluginSkillRoot {
    PluginSkillRoot {
        plugin: plugin.to_owned(),
        dir: dir.to_owned(),
    }
}

const ALPHA_DIR: &str = "/Users/dev/plugins/a/skills";
const BETA_DIR: &str = "/Users/dev/plugins/b/skills";

/// 会话运行中插件根集合变化：探针翻指纹后，下一次 `skills_for` 直接反映插件启停
/// （新增插件的技能出现、撤下插件的技能消失），不需要新会话（上游 skills-live-catalog.md）。
#[tokio::test]
async fn session_skill_roots_follow_plugin_changes_without_a_new_session() {
    let env = Arc::new(
        MemoryEnvironment::new(facts())
            .with_file(
                &format!("{ALPHA_DIR}/alpha/SKILL.md"),
                "---\ndescription: Alpha\n---\n",
            )
            .with_file(
                &format!("{BETA_DIR}/beta/SKILL.md"),
                "---\ndescription: Beta\n---\n",
            ),
    );
    let catalog = SkillCatalog::new(env.clone(), env);
    let source = Arc::new(FakeSource::new("v1", vec![root("alpha-kit", ALPHA_DIR)]));
    catalog.set_session_skill_root_source(source.clone());
    let session = SessionId::new("session-a");
    catalog.set_session_plugin_roots(session.clone(), vec![root("alpha-kit", ALPHA_DIR)]);

    let names = |skills: Vec<Arc<Skill>>| -> Vec<String> {
        skills
            .into_iter()
            .map(|skill| skill.name.clone())
            .filter(|name| name.contains(':'))
            .collect()
    };
    assert_eq!(
        names(catalog.skills_for(Some(&session), &workspace()).await),
        ["alpha-kit:alpha"]
    );

    // 启用另一个插件：探针翻指纹，下一次请求就看到它的技能。
    source.set(
        "v2",
        vec![root("alpha-kit", ALPHA_DIR), root("beta-kit", BETA_DIR)],
    );
    assert_eq!(
        names(catalog.skills_for(Some(&session), &workspace()).await),
        ["alpha-kit:alpha", "beta-kit:beta"]
    );

    // 撤下第一个插件：它的技能消失，清单不再发它的行。
    source.set("v3", vec![root("beta-kit", BETA_DIR)]);
    assert_eq!(
        names(catalog.skills_for(Some(&session), &workspace()).await),
        ["beta-kit:beta"]
    );

    // 没有会话快照的会话不经过实时来源：进程级根口径不变（这里是空的）。
    assert!(names(catalog.skills(&workspace()).await).is_empty());
    catalog.clear_session(&session);
    assert!(names(catalog.skills_for(Some(&session), &workspace()).await).is_empty());
}

/// 指纹没变就不做全量解析（普通请求路径上只有探针）；指纹变了恰好解析一次。
#[tokio::test]
async fn unchanged_probe_identity_reuses_the_last_roots() {
    let env = Arc::new(MemoryEnvironment::new(facts()).with_file(
        &format!("{ALPHA_DIR}/alpha/SKILL.md"),
        "---\ndescription: Alpha\n---\n",
    ));
    let catalog = SkillCatalog::new(env.clone(), env);
    let source = Arc::new(FakeSource::new("v1", vec![root("alpha-kit", ALPHA_DIR)]));
    catalog.set_session_skill_root_source(source.clone());
    let session = SessionId::new("session-a");
    catalog.set_session_plugin_roots(session.clone(), vec![root("alpha-kit", ALPHA_DIR)]);

    // 创建时装入的快照没有身份（None），第一次请求探针后才 memoize。
    assert_eq!(source.resolve_count(), 0);
    catalog.skills_for(Some(&session), &workspace()).await;
    assert_eq!(source.resolve_count(), 1);
    catalog.skills_for(Some(&session), &workspace()).await;
    catalog
        .listing_for(Some(&session), &workspace(), &[], "")
        .await;
    assert_eq!(source.resolve_count(), 1);

    // 指纹变化（哪怕根集合相同）恰好再解析一次。
    source.set("v2", vec![root("alpha-kit", ALPHA_DIR)]);
    catalog.skills_for(Some(&session), &workspace()).await;
    assert_eq!(source.resolve_count(), 2);
}

/// 探针不可用（None）按「有变化」处理：宁可多解析，也不把旧根冻结在会话里。
#[tokio::test]
async fn a_missing_probe_identity_resolves_every_time() {
    let env = Arc::new(MemoryEnvironment::new(facts()).with_file(
        &format!("{ALPHA_DIR}/alpha/SKILL.md"),
        "---\ndescription: Alpha\n---\n",
    ));
    let catalog = SkillCatalog::new(env.clone(), env);
    let source = Arc::new(FakeSource::new("v1", vec![root("alpha-kit", ALPHA_DIR)]));
    catalog.set_session_skill_root_source(source.clone());
    let session = SessionId::new("session-a");
    catalog.set_session_plugin_roots(session.clone(), vec![root("alpha-kit", ALPHA_DIR)]);
    catalog.skills_for(Some(&session), &workspace()).await;
    assert_eq!(source.resolve_count(), 1);

    // 探针从此返回 None：每次请求都重新解析，结果仍然正确。
    source.state.lock().unwrap().identity = None;
    catalog.skills_for(Some(&session), &workspace()).await;
    assert_eq!(source.resolve_count(), 2);
    let names: Vec<String> = catalog
        .skills_for(Some(&session), &workspace())
        .await
        .into_iter()
        .map(|skill| skill.name.clone())
        .filter(|name| name.contains(':'))
        .collect();
    assert_eq!(names, ["alpha-kit:alpha"]);
}

/// 解析失败保持上次根（技能面不断），探针身份也不前移：恢复后下一次请求拿到新根。
#[tokio::test]
async fn a_failed_resolution_keeps_the_previous_roots() {
    let env = Arc::new(
        MemoryEnvironment::new(facts())
            .with_file(
                &format!("{ALPHA_DIR}/alpha/SKILL.md"),
                "---\ndescription: Alpha\n---\n",
            )
            .with_file(
                &format!("{BETA_DIR}/beta/SKILL.md"),
                "---\ndescription: Beta\n---\n",
            ),
    );
    let catalog = SkillCatalog::new(env.clone(), env);
    let source = Arc::new(FakeSource::new("v1", vec![root("alpha-kit", ALPHA_DIR)]));
    catalog.set_session_skill_root_source(source.clone());
    let session = SessionId::new("session-a");
    catalog.set_session_plugin_roots(session.clone(), vec![root("alpha-kit", ALPHA_DIR)]);
    catalog.skills_for(Some(&session), &workspace()).await;

    source.set("v2", vec![root("beta-kit", BETA_DIR)]);
    source.fail_resolutions();
    let names: Vec<String> = catalog
        .skills_for(Some(&session), &workspace())
        .await
        .into_iter()
        .map(|skill| skill.name.clone())
        .filter(|name| name.contains(':'))
        .collect();
    assert_eq!(names, ["alpha-kit:alpha"]);

    // 来源恢复后，同一次失效窗口的下一次请求直接拿到新根。
    source.state.lock().unwrap().fail = false;
    let names: Vec<String> = catalog
        .skills_for(Some(&session), &workspace())
        .await
        .into_iter()
        .map(|skill| skill.name.clone())
        .filter(|name| name.contains(':'))
        .collect();
    assert_eq!(names, ["beta-kit:beta"]);
}

/// 热更新后的技能自然走既有清单面：新插件的技能作为一行追加，撤下插件的行不再出现。
#[tokio::test]
async fn the_listing_follows_refreshed_session_roots() {
    let env = Arc::new(
        MemoryEnvironment::new(facts())
            .with_file(
                &format!("{ALPHA_DIR}/alpha/SKILL.md"),
                "---\ndescription: Alpha\n---\n",
            )
            .with_file(
                &format!("{BETA_DIR}/beta/SKILL.md"),
                "---\ndescription: Beta\n---\n",
            ),
    );
    let catalog = SkillCatalog::new(env.clone(), env);
    let source = Arc::new(FakeSource::new("v1", vec![root("alpha-kit", ALPHA_DIR)]));
    catalog.set_session_skill_root_source(source.clone());
    let session = SessionId::new("session-a");
    catalog.set_session_plugin_roots(session.clone(), vec![root("alpha-kit", ALPHA_DIR)]);

    let lines = |entries: Vec<ListingEntry>| -> Vec<String> {
        let mut lines: Vec<String> = entries.into_iter().map(|entry| entry.line).collect();
        lines.retain(|line| {
            !["- loop: ", "- init: ", "- security-review: "]
                .iter()
                .any(|builtin| line.starts_with(builtin))
        });
        lines
    };
    assert_eq!(
        lines(
            catalog
                .listing_for(Some(&session), &workspace(), &[], "")
                .await
        ),
        ["- alpha-kit:alpha: Alpha"]
    );

    source.set(
        "v2",
        vec![root("alpha-kit", ALPHA_DIR), root("beta-kit", BETA_DIR)],
    );
    assert_eq!(
        lines(
            catalog
                .listing_for(Some(&session), &workspace(), &[], "")
                .await
        ),
        ["- alpha-kit:alpha: Alpha", "- beta-kit:beta: Beta"]
    );
}
