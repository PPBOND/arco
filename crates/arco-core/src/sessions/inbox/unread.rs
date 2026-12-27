use super::*;
use crate::sessions::{ChildTurnResult, new_summary};

#[test]
fn a_stopped_turn_returns_all_native_news_beyond_the_recent_echoes() {
    let mut state = Timeline::new(new_summary("codex", "parent", "Parent".into(), None));
    let end = ChildNews {
        child: "codex:worker".into(),
        turn: None,
        result: ChildTurnResult::Ended,
        answered: None,
    };
    let count = RECENT + 2;
    let text = |id: usize| format!("Child ended{}", delivery_mark(id as i64));
    for id in 0..count {
        let sent = Sent {
            digest: digest(&text(id)),
            from: MessageSource::Arco {
                children: vec![end.clone().turn()],
            },
            news: vec![KeptNews {
                news: end.clone(),
                at: Some(id as i64),
            }],
            item: None,
            unread: false,
        };
        state.inbox.remember(sent, Some("busy".into()));
        if id == 0 {
            let shown = [ContentBlock::Text { text: text(id) }];
            assert!(state.inbox.arrived("0", &shown).is_some());
        }
    }
    // The first echo arrived before eviction. The second one is still in the event queue.
    for id in 1..count {
        let shown = [ContentBlock::Text { text: text(id) }];
        assert!(state.inbox.arrived(&id.to_string(), &shown).is_some());
    }
    for id in (0..count).rev() {
        let item = id.to_string();
        let news = state.inbox.never_read(&item).unwrap();
        assert_eq!(news[0].at, Some(id as i64));
        assert!(state.inbox.never_read(&item).is_none());
        assert!(state.return_news(news, None).is_some());
    }
    assert_eq!(state.inbox.news(), vec![end; count]);
    assert!(state.inbox.kept().iter().all(|news| news.at.is_none()));
}
