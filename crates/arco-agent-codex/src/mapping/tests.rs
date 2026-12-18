use serde_json::json;

use super::*;

#[test]
fn enabled_skills_insert_codex_mentions() {
    let result = json!({ "data": [{ "cwd": "/repo", "errors": [], "skills": [
        { "name": "pdf:pdf", "path": "/a/pdf/SKILL.md", "enabled": true,
          "description": "Long text", "interface": { "shortDescription": "Read PDFs\nmore" } },
        { "name": "review", "path": "/repo/.agents/skills/review/SKILL.md", "enabled": true, "scope": "repo",
          "description": "Review code" },
        { "name": "review", "path": "/home/.codex/skills/review/SKILL.md", "enabled": true,
          "description": "" },
        { "name": "off", "path": "/a/off/SKILL.md", "enabled": false, "description": "x" },
        { "name": "has space", "path": "/a/s/SKILL.md", "enabled": true, "description": "x" },
        { "name": "Path", "path": "/a/p/SKILL.md", "enabled": true, "description": "x" },
        { "name": "pdf:pdf", "path": "/a/pdf/SKILL.md", "enabled": true, "description": "dup" },
        { "name": "review", "path": "/odd (x)/SKILL.md", "enabled": true, "description": "x" },
        { "name": "paren", "path": "/a (b)/SKILL.md", "enabled": true, "description": "x" },
    ]}]});
    let targets = skill_mentions(&result);
    let inserts: Vec<_> = targets
        .iter()
        .map(|target| target.insert.as_str())
        .collect();
    assert_eq!(
        inserts,
        [
            "$pdf:pdf",
            "[$review](/repo/.agents/skills/review/SKILL.md)",
            "[$review](/home/.codex/skills/review/SKILL.md)",
            "$paren",
        ]
    );
    assert_eq!(targets[0].description.as_deref(), Some("Read PDFs"));
    assert_eq!(
        targets[1].description.as_deref(),
        Some("repo · /repo/.agents/skills/review")
    );
    assert_eq!(
        targets[2].description.as_deref(),
        Some("/home/.codex/skills/review")
    );
    assert!(
        targets
            .iter()
            .all(|target| target.kind == MentionKind::Skill)
    );
}

#[test]
fn file_hints_stay_in_the_text() {
    let input = input(vec![
        ContentBlock::Text {
            text: "Read @skills/x/SKILL.md".into(),
        },
        ContentBlock::File {
            path: "skills/x/SKILL.md".into(),
            name: None,
        },
    ])
    .unwrap();
    assert_eq!(
        input,
        json!([{ "type": "text", "text": "Read @skills/x/SKILL.md", "text_elements": [] }])
    );
}
#[test]
fn hook_notices_require_output_or_an_exceptional_status() {
    let mut params = json!({"run": {
        "eventName": "preToolUse", "status": "running",
        "statusMessage": "Checking a policy", "entries": []
    }});
    assert!(notification_notice("hook/started", &params).is_none());
    params["run"]["status"] = json!("completed");
    assert!(notification_notice("hook/completed", &params).is_none());
    params["run"]["entries"] = json!([{"kind": "context", "text": "  \n"}]);
    assert!(notification_notice("hook/completed", &params).is_none());

    for kind in ["context", "feedback", "warning", "error", "stop"] {
        params["run"]["entries"] = json!([{"kind": kind, "text": "Policy output"}]);
        assert!(matches!(
            notification_notice("hook/completed", &params),
            Some(ItemKind::Notice { detail: Some(detail), .. }) if detail == params
        ));
    }
    params["run"]["entries"] = json!([]);
    for status in ["failed", "blocked", "stopped"] {
        params["run"]["status"] = json!(status);
        assert!(notification_notice("hook/completed", &params).is_some());
    }
}

#[test]
fn downgrades_startup_config_notices_to_info_only() {
    let level =
        |method: &str, text: &str| match notification_notice(method, &json!({ "message": text })) {
            Some(ItemKind::Notice { level, .. }) => level,
            other => panic!("unexpected notice for {method}: {other:?}"),
        };

    assert_eq!(
        level(
            "warning",
            "Codex is ignoring 1 unrecognized configuration setting."
        ),
        NoticeLevel::Info
    );
    assert_eq!(
        level(
            "warning",
            "Under-development features enabled: async_compaction."
        ),
        NoticeLevel::Info
    );
    assert_eq!(
        level("configWarning", "Deprecated setting"),
        NoticeLevel::Info
    );
    assert_eq!(level("deprecationNotice", "Old flag"), NoticeLevel::Info);
    assert_eq!(
        level(
            "warning",
            "Codex compacted the conversation to stay within the context window."
        ),
        NoticeLevel::Warning
    );
    assert_eq!(
        level("guardianWarning", "Blocked shell action"),
        NoticeLevel::Warning
    );
}

#[test]
fn generated_images_prefer_saved_files_and_never_copy_prompts_or_raw_results() {
    let raw = json!({"type":"imageGeneration","id":"ig","status":"completed","savedPath":"C:/generated/one.png","revisedPrompt":"ignored","result":"A".repeat(1_000_000)});
    let ItemKind::ToolCall(tool) = item(&raw, Some("turn"), false).unwrap().kind else {
        panic!()
    };
    assert_eq!(tool.name.as_deref(), Some("imageGeneration"));
    assert_eq!(tool.locations[0].path, "C:/generated/one.png");
    assert!(tool.content.is_empty() && tool.output.is_none() && tool.input.is_none());
    let inline = json!({"type":"imageGeneration","id":"ig","status":"completed","result":"data:image/jpeg;base64,/9j/AA=="});
    let ItemKind::ToolCall(tool) = item(&inline, None, false).unwrap().kind else {
        panic!()
    };
    assert!(
        matches!(&tool.content[..],[ToolContent::Image{mime_type,data}] if mime_type=="image/jpeg" && data=="/9j/AA==")
    );
    let view = json!({"type":"imageView","id":"view","path":"C:/work/diagram.png"});
    let ItemKind::ToolCall(tool) = item(&view, None, false).unwrap().kind else {
        panic!()
    };
    assert_eq!(tool.name.as_deref(), Some("imageView"));
    assert_eq!(tool.locations[0].path, "C:/work/diagram.png");
}
