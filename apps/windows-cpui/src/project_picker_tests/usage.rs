use super::*;

#[test]
fn closed_usage_never_requests_a_ledger_or_follows_a_late_health_reply() {
    let (mut d, mut rx) = existing_picker(true);
    for _ in 0..32 {
        d.frame();
    }
    assert!(
        !rpcs(&mut rx)
            .iter()
            .any(|(_, m, _)| matches!(*m, "conversations.capabilities" | "conversations.usage"))
    );
    d.click(Role::Button, "用量");
    settle(&mut d);
    let old = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.capabilities")
        .unwrap()
        .0;
    d.key(Key::Escape);
    settle(&mut d);
    d.click(Role::Button, "用量");
    settle(&mut d);
    d.app.0.receive_reply(old, json!({"status":"ready"}));
    assert!(
        !rpcs(&mut rx)
            .iter()
            .any(|(_, m, _)| *m == "conversations.usage")
    );
    assert!(d.app.0.product.continuity.usage.is_none());
}

#[test]
fn usage_popover_dismisses_without_changing_the_draft() {
    let (mut d, mut rx) = existing_picker(true);
    let id = d.app.0.selected.clone();
    for action in 0..4 {
        d.click(Role::Button, "用量");
        settle(&mut d);
        let health = rpcs(&mut rx)
            .into_iter()
            .find(|(_, m, _)| *m == "conversations.capabilities")
            .unwrap()
            .0;
        d.app.0.receive_reply(health, json!({"status":"ready"}));
        let query = rpcs(&mut rx)
            .into_iter()
            .find(|(_, m, _)| *m == "conversations.usage")
            .unwrap()
            .0;
        let usage = if action == 1 {
            json!({"active":id,"exposure":34260,"limit":60000,"measured":{"input":28920,"output":5340},"models":{"codex / example":{"input":28920,"output":5340}},"policies":[{"agent":"codex","model":"example","spent":34260,"warning":30000,"limit":90000}]})
        } else {
            json!({"active":id,"managed":false,"exposure":0,"turns":[],"segments":[],"estimated":0,"reserved":0})
        };
        if action != 3 {
            d.app.0.receive_reply(query, usage.clone());
        }
        settle(&mut d);
        assert!(has(&d, Role::Button, "关闭用量"));
        assert!(!has(&d, Role::Button, "保存预算"));
        match action {
            0 => {
                save(&mut d, "usage-summary");
                d.click(Role::Button, "设置预算");
                settle(&mut d);
                save(&mut d, "usage-budget");
                assert!(d.nodes().iter().any(|(_, n)| {
                    n.label()
                        .or(n.value())
                        .is_some_and(|v| v.contains("清空预算也不会退出"))
                }));
                assert!(has(&d, Role::Button, "保存预算"));
                d.click(Role::Button, "关闭用量");
            }
            1 => {
                dismiss_usage(&mut d, &mut rx);
            }
            2 => {
                d.key(Key::Escape);
            }
            _ => {
                d.click_at((200., 170.));
                d.app.0.receive_reply(query, usage);
            }
        }
        settle(&mut d);
        assert!(!has(&d, Role::Button, "关闭用量"), "dismissal {action}");
        assert!(d.app.0.product.continuity.usage.is_none());
        assert_eq!(d.app.0.drafts[&id], "  继续上一步  ");
    }
}

fn dismiss_usage(
    d: &mut crate::test_driver::Driver<crate::project_picker_tests::Page>,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::backend::Command>,
) {
    save(d, "usage-recorded");
    d.click(Role::Button, "模型预算");
    settle(d);
    save(d, "usage-models");
    d.click(Role::Button, "codex / example");
    settle(d);
    save(d, "usage-edit-model");
    d.click(Role::Button, "保存预算");
    let (_, _, p) = rpcs(rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.setModelBudget")
        .unwrap();
    assert_eq!(p["warning"], 30000);
    assert_eq!(p["limit"], 90000);
    assert_eq!(p["model"], "example");
    d.click(Role::Button, "用量");
}

pub(super) fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

pub(super) fn project(path: &str, name: &str, threads: u32, days_ago: i64, pinned: bool) -> Value {
    let at = now() - days_ago * DAY;
    json!({"path":path,"name":name,"exists":true,"pinned":pinned,"hidden":false,"added":true,
        "threadCount":threads,"rootThreadCount":threads,"lastActivityAt":at,"lastRootActivityAt":at})
}
