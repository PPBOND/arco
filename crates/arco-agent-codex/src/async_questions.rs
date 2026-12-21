//! Codex delivers these questions as notifications, without a JSON-RPC request to answer.
use arco_agent_api::{CODEX_ASYNC_QUESTION, ItemDraft, Result};
use arco_proto::{
    InteractionRequest, ItemKind, Question, QuestionChoice, RequestBody, RequestResolution,
};
use serde_json::{Value, json};

use crate::bad_request;

pub(crate) fn request(raw: &Value, turn: Option<&str>) -> Option<ItemDraft> {
    if raw["type"] != "agentMessage" || raw["delivery"] != "async" {
        return None;
    }
    let id = raw["id"].as_str().filter(|s| !s.is_empty())?;
    let rows = raw["questions"]
        .as_array()
        .filter(|v| (1..=64).contains(&v.len()))?;
    let mut questions = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        if row["isSecret"] == true {
            return None;
        }
        let title = row["title"].as_str().filter(|s| !s.trim().is_empty())?;
        let options = match &row["options"] {
            Value::Null => &[][..],
            Value::Array(options) => options.as_slice(),
            _ => return None,
        };
        let mut choices = Vec::with_capacity(options.len());
        for option in options {
            choices.push(QuestionChoice {
                label: option.as_str().filter(|s| !s.trim().is_empty())?.into(),
                description: None,
            });
        }
        questions.push(Question {
            id: index.to_string(),
            header: None,
            text: title.into(),
            choices,
            multi_select: false,
            allow_free_text: true,
            optional: false,
        });
    }
    Some(ItemDraft {
        id: id.into(),
        ts: raw["startedAtMs"]
            .as_i64()
            .or_else(|| raw["completedAtMs"].as_i64()),
        turn_id: turn.map(str::to_owned),
        kind: ItemKind::Request(InteractionRequest {
            request_id: format!("{CODEX_ASYNC_QUESTION}{id}"),
            call_id: Some(id.into()),
            title: "Codex has a question".into(),
            detail: None,
            body: RequestBody::Questions { questions },
            resolution: None,
        }),
    })
}

pub(crate) fn private_question(raw: &Value) -> bool {
    raw["questions"]
        .as_array()
        .is_some_and(|rows| rows.iter().any(|row| row["isSecret"] == true))
}

pub fn reply(
    request: &InteractionRequest,
    resolution: &RequestResolution,
) -> Result<Option<String>> {
    let invalid = || bad_request("Invalid Codex question answer");
    let RequestBody::Questions { questions } = &request.body else {
        return Err(invalid());
    };
    let id = request
        .request_id
        .strip_prefix(CODEX_ASYNC_QUESTION)
        .ok_or_else(invalid)?;
    if request.call_id.as_deref() != Some(id) || request.resolution.is_some() {
        return Err(invalid());
    }
    let answers = match resolution {
        RequestResolution::Cancelled => return Ok(None),
        RequestResolution::Answered { answers }
            if !answers.is_empty() && answers.len() == questions.len() =>
        {
            answers
        }
        _ => return Err(invalid()),
    };
    let mut rows = Vec::with_capacity(questions.len());
    for (index, question) in questions.iter().enumerate() {
        let Some([answer]) = answers.get(&question.id).map(Vec::as_slice) else {
            return Err(invalid());
        };
        if answer.trim().is_empty() {
            return Err(invalid());
        }
        rows.push(json!({
            "questionItemId": json!(["request_user_input_async", id, index]).to_string(),
            "question": question.text,
            "answer": answer,
        }));
    }
    let body = Value::Array(rows);
    let text =
        format!("<send_user_message_question_reply>\n{body}\n</send_user_message_question_reply>");
    if text.len() > 256 * 1024 {
        return Err(bad_request("Codex question reply too long"));
    }
    Ok(Some(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_async_questions_are_interactive() {
        let mut item = json!({"type":"agentMessage","id":"call_1","text":"Choose\n- A\n- B",
            "questions":[{"title":"Choose","options":["A","B"]}]});
        assert!(request(&item, None).is_none());
        item["delivery"] = json!("async");
        assert!(request(&item, None).is_some());
        assert!(!private_question(&item));
        item["text"] = json!("请选择：\n1. 甲\n2. 乙");
        item["questions"][0]["isSecret"] = json!(true);
        assert!(private_question(&item));
        assert!(request(&item, None).is_none());
        for invalid in [
            json!(null),
            json!([]),
            json!([{"title":""}]),
            json!([{"title":"Private","isSecret":true}]),
            json!([{"title":"Choose","options":[{"label":"A"}]}]),
        ] {
            item["questions"] = invalid;
            assert!(request(&item, None).is_none());
        }
    }

    #[test]
    fn reply_preserves_order_and_free_text_and_can_be_dismissed() {
        let item = request(
            &json!({"type":"agentMessage","id":"call_1","delivery":"async",
            "questions":[{"title":"Choose","options":["A","B"]},{"title":"Explain"}]}),
            Some("turn"),
        )
        .unwrap();
        let ItemKind::Request(r) = item.kind else {
            panic!()
        };
        let mut answers = std::collections::BTreeMap::from([(
            "1".to_owned(),
            vec!["  说明\nline 2  ".to_owned()],
        )]);
        assert!(
            reply(
                &r,
                &RequestResolution::Answered {
                    answers: answers.clone()
                }
            )
            .is_err()
        );
        answers.insert("0".into(), vec!["C".into()]);
        let text = reply(&r, &RequestResolution::Answered { answers })
            .unwrap()
            .unwrap();
        let rows: Value = serde_json::from_str(text.lines().nth(1).unwrap()).unwrap();
        assert_eq!(rows[0]["answer"], "C");
        assert_eq!(rows[1]["question"], "Explain");
        assert_eq!(rows[1]["answer"], "  说明\nline 2  ");
        assert_eq!(
            rows[1]["questionItemId"],
            r#"["request_user_input_async","call_1",1]"#
        );
        assert!(reply(&r, &RequestResolution::Cancelled).unwrap().is_none());
    }
}
