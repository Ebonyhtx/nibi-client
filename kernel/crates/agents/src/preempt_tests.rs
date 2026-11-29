//! 立即发送抢占把前台子代理转后台（agents.md §4.1.1）：运行中提交新输入的中断（`Submit`）在
//! 前台等待里认领——认领判断是一段无 await 的同步代码，读原因、查注册表（agents 表为准）、
//! 选分支。认领后父调用回“已启动”（`async_launched`），子代理继续跑，终态经通知送回顶层会话；
//! 用户中断（`User`）、先结算与已结束都照旧取消。

use std::time::Duration;

use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use nibi_kernel_api::abort::AbortReason;
use nibi_kernel_api::agents::{AgentNotice, AgentSignal, DISPLAY_KEY};
use nibi_kernel_api::ids::{AgentId, SessionId};
use serde_json::Value;
use serde_json::json;

use crate::live::{AgentState, LiveAgent};
use crate::report::Ending;
use crate::test_support::{Gates, Harness, PreemptibleCall, held, harness, text};

const ROOT: &str = "sess_parent";

async fn next_notice(stream: &mut BoxStream<'static, AgentSignal>) -> AgentNotice {
    loop {
        if let Some(AgentSignal::Notice(notice)) = stream.next().await {
            return notice;
        }
    }
}

/// 前台子代理（`run_in_background: false`）在放行闸门上等：子循环已开始，父调用还没回。
async fn held_foreground(harness: &Harness) -> PreemptibleCall {
    let call = harness.call_preemptible(
        ROOT,
        "Agent",
        json!({"description": "Dig", "prompt": "Dig.", "run_in_background": false}),
    );
    call.registered().await;
    harness.started(1).await;
    call
}

/// “已启动”结果里的 agentId（ID 生成器是顺序的，但测试不猜）。
fn launched_id(output: &Value) -> String {
    output[DISPLAY_KEY]["agentId"]
        .as_str()
        .expect("the launched output carries the agent id")
        .to_owned()
}

/// 等条目结束（收尾任务在自己的任务里推进）。
async fn finished_entry(harness: &Harness, agent: &str) -> LiveAgent {
    for _ in 0..10_000 {
        if let Some(entry) = harness.agents.core.live.get(&AgentId::new(agent))
            && matches!(entry.state, AgentState::Finished(_))
        {
            return entry;
        }
        tokio::task::yield_now().await;
    }
    panic!("the agent {agent} did not finish");
}

/// 前台运行中的抢占（Submit）：认领——父调用立即回 async_launched，条目在结果返回之前已登记成
/// 后台；子代理放行后跑完，终态通知送顶层会话，条目以后台身份结束。
#[tokio::test]
async fn a_send_now_preemption_claims_the_running_foreground_agent() {
    let gates = Gates::default();
    let fixture = held(&gates, true);
    let mut root = fixture.agents.signals().signals(&SessionId::new(ROOT));
    let call = held_foreground(&fixture).await;

    call.abort(AbortReason::Submit);
    let output = call
        .task
        .await
        .expect("the parent run finished")
        .expect("the tool result");
    let id = launched_id(&output.display);
    // 工具结果是“已启动”（与 run_in_background 的启动结果同文字），不是子代理的报告。
    assert!(text(&output).contains(&format!("agentId: {id}")), "{}", text(&output));
    // 条目在工具结果返回之前已经登记成后台（登记在先）。
    let claimed = fixture
        .agents
        .core
        .live
        .get(&AgentId::new(&id))
        .expect("the agent is registered");
    assert!(claimed.background, "the claimed agent is background");
    assert!(matches!(claimed.state, AgentState::Running { .. }));

    // 子代理继续跑：放行后完成，终态经通知回顶层会话（前台调用没有拿走结果）。
    gates.release(&format!("sess_subagent_{id}"));
    let notice = next_notice(&mut root).await;
    assert_eq!(notice.agent.as_str(), id);
    assert_eq!(notice.status, "completed");
    let finished = finished_entry(&fixture, &id).await;
    assert!(finished.background);
    assert!(matches!(finished.state, AgentState::Finished(Ending::Completed)));
}

/// 用户中断（Stop，`User`）照旧取消：子代理被杀、条目以 Killed 结束、不发通知（不是后台工作）。
#[tokio::test]
async fn a_user_interruption_still_cancels_the_running_foreground_agent() {
    let gates = Gates::default();
    let fixture = held(&gates, true);
    let mut root = fixture.agents.signals().signals(&SessionId::new(ROOT));
    let call = held_foreground(&fixture).await;

    call.abort(AbortReason::User);
    let output = call.task.await.expect("the parent run finished");
    // 工具调用以取消结束（与修前一致）。
    assert!(output.is_none(), "the tool call was cancelled");
    let failure = call
        .failure
        .lock()
        .unwrap()
        .clone()
        .expect("the tool call failed as cancelled");
    assert!(failure.contains("cancel"), "{failure}");

    // 子代理被杀：条目以 Killed 结束，不是后台。
    let finished = finished_entry(&fixture, "agent_1").await;
    assert!(!finished.background, "a cancelled agent is not background");
    assert!(matches!(finished.state, AgentState::Finished(Ending::Killed)));
    // 通知不送顶层会话：前台结果已经随工具调用走（取消）。
    assert!(
        tokio::time::timeout(Duration::from_millis(100), next_notice(&mut root))
            .await
            .is_err(),
        "a cancelled foreground agent sends no notice"
    );
}

/// 认领的登记纪律（agents 表为准）：任务先结束的不认领；已登记后台的不重复认领；已结束的
/// 条目不认领——「先结算后抢占」的竞态以这张表为最终裁决。
#[tokio::test]
async fn the_claim_only_takes_a_running_not_yet_backgrounded_agent() {
    let gates = Gates::default();
    let interactive = held(&gates, true);
    let call = held_foreground(&interactive).await;
    let agent = AgentId::new("agent_1");

    // 任务还在跑：说它先结束了，认领拒绝。
    assert!(
        !interactive.agents.core.live.claim_background(&agent, true),
        "a finished run is not claimable"
    );
    // 前台等待里的认领：登记成后台。第二次认领拒绝（已是后台）。
    assert!(interactive.agents.core.live.claim_background(&agent, false));
    assert!(!interactive.agents.core.live.claim_background(&agent, false));

    // 放行收尾：让子代理以后台身份结束，父调用随之返回（顺序收尾）。
    gates.release("sess_subagent_agent_1");
    call.task.await.expect("the parent run finished");
    // 已结束的条目不认领。
    let finished = finished_entry(&interactive, "agent_1").await;
    assert!(finished.background);
    assert!(!interactive.agents.core.live.claim_background(&agent, false));

    // 自然跑完的前台子代理：条目已结束，同样不认领。
    let plain = harness(None);
    let output = plain
        .call(
            ROOT,
            "Agent",
            json!({"description": "Quick", "prompt": "Go.", "run_in_background": false}),
        )
        .await;
    assert!(text(&output).contains("agentId: agent_1"), "{}", text(&output));
    assert!(
        !plain.agents.core.live.claim_background(&agent, false),
        "a finished agent is not claimable"
    );
}
