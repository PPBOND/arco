use super::*;

pub(super) fn handoff_note(note: &str, zh: bool) -> &str {
    if !zh {
        return note;
    }
    match note {
        "Older history outside loaded window" => "已省略部分较早记录",
        "Destination capacity unknown · conservative limit" => "目标余量未知，已使用保守上限",
        "Extraction window" | "Token allowance" => "已省略部分历史",
        "Sensitive values redacted" => "已隐藏敏感信息",
        "Attachments" => "未转交历史附件",
        "Failure output truncated" => "失败日志仅包含可读取的尾部",
        "History excerpt" => "较长的历史消息仅保留摘录",
        "Saved member history" if zh => "包含上次切换时保留的历史片段",
        "Earlier source unavailable" => "部分历史来源不可用",
        "Different workspace" => "已排除其他工作区",
        "Native slash command · no handoff" => "原生命令不附带上下文",
        "Deleted destination · a new session will start" => "原会话已删除，将新建会话",
        "Context size unavailable · estimate excludes unknown overhead" => "目标未报告上下文占用",
        _ => note,
    }
}

pub(super) fn review_section(
    ui: &mut Ui<'_>,
    i: usize,
    part: &mut arco_proto::conversation::Section,
    zh: bool,
) -> bool {
    ui.key(("handoff", i), |ui| {
        let kind = if zh {
            match part.kind.as_str() {
                "User" => "用户",
                "Historical attachments" => "历史附件",
                "Assistant · unverified" => "模型推断",
                "Command" => "命令",
                "Change" => "变更",
                "Failure evidence" => "失败记录",
                "Proposed next steps" => "后续建议",
                "Turn stopped" => "已停止",
                "Error notice" => "错误",
                "Past permission outcome" => "权限记录",
                v => v,
            }
        } else {
            &part.kind
        };
        ui.column().w_fill().gap(4).children(|ui| {
            ui.text(format!("{kind} · {}", part.source))
                .text_size(12.)
                .muted()
                .w_fill();
            ui.text_input(&mut part.text)
                .multiline(2)
                .max_rows(5)
                .w_fill()
                .response()
                .changed()
        })
    })
}
