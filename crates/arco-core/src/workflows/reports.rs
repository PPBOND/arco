//! Keep the per-round report out of the run payload sent on every status change.
//! Only the latest result per step can be a dependency. A round and preview check
//! prevents pairing a new file with an older snapshot after an interrupted save.
use super::{store, texts::Lang};
use crate::home::Home;
use arco_proto::rpc::WorkflowStepState;
use std::borrow::Cow;

pub(super) const PREVIEW: usize = 4096;
pub(super) const BUDGET: usize = 256 * 1024;
const DIRECTORY: &str = "reports";
const GAP: &str = "\n…\n";

fn key(run: &str, step: &str) -> String {
    crate::sha256_hex(format!("{run}/{step}").as_bytes())
}

fn ends(text: &str, bytes: usize, gap: &str) -> String {
    let side = bytes.saturating_sub(gap.len()) / 2;
    let head = text.floor_char_boundary(side);
    let tail = text.ceil_char_boundary(text.len() - side);
    format!("{}{gap}{}", &text[..head], &text[tail..])
}

pub(super) fn record(
    home: Option<&Home>,
    run: &str,
    state: &WorkflowStepState,
    answer: &str,
) -> String {
    if answer.len() <= PREVIEW {
        return answer.into();
    }
    let preview = ends(answer, PREVIEW, GAP);
    if let Some(home) = home {
        let clipped = answer.len() > BUDGET;
        let body = if clipped {
            Cow::Owned(ends(answer, BUDGET, GAP))
        } else {
            Cow::Borrowed(answer)
        };
        if let Err(error) = store::save(
            home,
            DIRECTORY,
            &key(run, &state.step_id),
            &(state.rounds, clipped, body),
        ) {
            home.log(&format!(
                "Workflow report unavailable, retaining the preview: {}",
                error.message
            ));
        }
    }
    preview
}

pub(super) fn read(
    home: Option<&Home>,
    run: &str,
    state: &WorkflowStepState,
) -> Option<(String, bool)> {
    let preview = state.result.as_ref()?;
    if preview.len() >= PREVIEW - 8 && preview.contains(GAP) {
        if let Some(home) = home
            && let Ok(Some((round, clipped, body))) =
                store::load::<(u32, bool, String)>(home, DIRECTORY, &key(run, &state.step_id))
            && state.rounds == round
            && body.len() > PREVIEW
            && body.len() <= BUDGET
            && ends(&body, PREVIEW, GAP) == *preview
        {
            return Some((body, clipped));
        }
        return Some((preview.clone(), true));
    }
    Some((preview.clone(), false))
}

/// Share the byte budget across all upstream bodies. Short reports leave their
/// unused space for longer ones regardless of the order in which they finished.
pub(super) fn limits(inputs: &[(String, String)]) -> Vec<usize> {
    share(inputs.iter().map(|(_, body)| body.len()).collect(), BUDGET)
}

fn share(mut lengths: Vec<usize>, mut remaining: usize) -> Vec<usize> {
    if lengths.iter().sum::<usize>() <= remaining {
        return lengths;
    }
    let mut order: Vec<_> = (0..lengths.len()).collect();
    order.sort_unstable_by_key(|&i| lengths[i]);
    for (at, i) in order.into_iter().enumerate() {
        lengths[i] = lengths[i].min(remaining / (lengths.len() - at));
        remaining -= lengths[i];
    }
    lengths
}

pub(super) fn bounded<'a>(lang: Lang, text: &'a str, limit: usize) -> Cow<'a, str> {
    if text.len() <= limit {
        return Cow::Borrowed(text);
    }
    let gap = match lang {
        Lang::Zh => "\n[…转发预算不足，中间部分已省略，保留首尾…]\n",
        Lang::En => "\n[... middle omitted to fit the report budget; start and end retained ...]\n",
    };
    Cow::Owned(ends(text, limit, gap))
}

use super::{WorkflowRun, WorkflowRunStatus, WorkflowStepKind, WorkflowStepStatus, texts};
use crate::{Core, bad_request, internal};
use arco_agent_api::Result;
use arco_proto::{
    ContentBlock,
    rpc::{
        ErrorCode, TEAM_COORDINATOR, ThreadSendMode, WorkflowDelivery, WorkflowDeliveryParams,
        WorkflowDeliveryReport,
    },
};
use std::{collections::HashMap, sync::Arc};

// Loading a conversation should not require scanning every saved workflow on the host.
const ORIGINS: &str = "origins";

pub(super) fn origin_runs(home: &Home, id: &str) -> Result<Vec<String>> {
    Ok(store::load(home, ORIGINS, &crate::sha256_hex(id.as_bytes()))?.unwrap_or_default())
}

/// Called under the run book lock. The list is a hint; readers check the run itself.
pub(super) fn index_origin(home: &Home, run: &WorkflowRun) -> Result<()> {
    let Some(id) = run
        .team
        .as_ref()
        .and_then(|t| t.origin_thread_id.as_deref())
    else {
        return Ok(());
    };
    let mut ids = origin_runs(home, id)?;
    ids.push(run.id.clone());
    ids.sort_unstable_by(|a, b| b.cmp(a));
    ids.dedup();
    store::save(home, ORIGINS, &crate::sha256_hex(id.as_bytes()), &ids)
}

/// Never open or stat a reference here. Only the user's explicit click opens a
/// document. Ignore examples in code blocks, image alt text and non-document schemes.
fn document_links(body: &str, remaining: &mut usize) -> Vec<String> {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let mut links = Vec::<String>::new();
    if *remaining == 0 {
        return links;
    }
    fn allowed(s: &str, explicit: bool) -> bool {
        if s.is_empty()
            || s.len() > 2048
            || s.chars().any(char::is_control)
            || s.starts_with(['#', '?'])
            || s.starts_with("//")
            || s.starts_with("\\\\")
        {
            return false;
        }
        if s.starts_with("https://") || s.starts_with("http://") {
            return reqwest::Url::parse(s)
                .is_ok_and(|u| u.has_host() && u.username().is_empty() && u.password().is_none());
        }
        let path = s.split(['#', '?']).next().unwrap_or_default();
        if let Some((head, tail)) = path.split_once(':')
            && !(head.len() == 1
                && head.as_bytes()[0].is_ascii_alphabetic()
                && tail.starts_with(['/', '\\']))
        {
            return false;
        }
        let Some((name, ext)) = path.rsplit_once('.') else {
            return false;
        };
        !name.is_empty()
            && !ext.is_empty()
            && ext.len() <= 12
            && ext.bytes().all(|c| c.is_ascii_alphanumeric())
            && (explicit
                || matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "md" | "markdown"
                        | "pdf"
                        | "doc"
                        | "docx"
                        | "txt"
                        | "csv"
                        | "xlsx"
                        | "pptx"
                        | "html"
                        | "htm"
                        | "rst"
                ))
    }
    let mut skip = 0;
    for event in Parser::new(body) {
        if links.len() >= 16 || *remaining == 0 {
            break;
        }
        let mut add = |s: &str, explicit: bool| {
            if s.len() <= *remaining
                && links.len() < 16
                && allowed(s, explicit)
                && !links.iter().any(|v| v == s)
            {
                *remaining -= s.len();
                links.push(s.to_owned());
            }
        };
        match event {
            Event::Start(Tag::CodeBlock(_) | Tag::Image { .. }) => skip += 1,
            Event::Start(Tag::Link { dest_url, .. }) => {
                if skip == 0 {
                    add(dest_url.trim(), true);
                }
                skip += 1;
            }
            Event::End(TagEnd::CodeBlock | TagEnd::Image | TagEnd::Link) => skip -= 1,
            Event::Code(s) if skip == 0 => add(s.trim(), false),
            Event::Text(s) if skip == 0 => {
                for token in s.split(|c: char| c.is_whitespace() || "，。；：、".contains(c)) {
                    add(
                        token
                            .trim_matches(|c| "<>()[]{}\"',;!?（）【】".contains(c))
                            .trim_end_matches('.'),
                        false,
                    );
                }
            }
            _ => {}
        }
    }
    links
}

/// Preserve the document destinations that would otherwise disappear in the
/// omitted middle. Reserve at most a quarter of this report, never another
/// report's share. Do not paraphrase or send links from unrelated sessions.
fn fit_body(lang: Lang, body: String, limit: usize, links: &[String]) -> String {
    if body.len() <= limit {
        return body;
    }
    let mut suffix = String::new();
    let room = limit / 4;
    let side = limit.saturating_sub(room + 128) / 2;
    for link in links {
        // Test against the portion guaranteed to survive even if the entire
        // reference allowance is used. A path split at the boundary needs a copy.
        if suffix.len() + link.len() + 1 > room
            || body[..body.floor_char_boundary(side)].contains(link)
            || body[body.ceil_char_boundary(body.len() - side)..].contains(link)
        {
            continue;
        }
        suffix.push('\n');
        suffix.push_str(link);
    }
    let mut text = bounded(lang, &body, limit.saturating_sub(suffix.len())).into_owned();
    text.push_str(&suffix);
    text
}

/// Share ordering, round checks and byte allocation between inspection and
/// submission. Reading the completed view must never reserve a send.
fn report(
    home: &Home,
    run: &WorkflowRun,
    lang: Lang,
    mut details: Option<&mut Vec<WorkflowDeliveryReport>>,
) -> Result<String> {
    let team = run
        .team
        .as_ref()
        .ok_or_else(|| bad_request("Not a team run"))?;
    let (label, task, project) = match lang {
        Lang::Zh => ("团队任务结果", "原任务", "项目"),
        Lang::En => ("Team task result", "Original task", "Project"),
    };
    // Consume each state once, in delivery order first and then template order.
    let mut states: HashMap<_, _> = run.steps.iter().map(|s| (s.step_id.as_str(), s)).collect();
    let mut inputs = Vec::new();
    let terminals = run.delivery_steps();
    let terminal_count = terminals.len();
    for (index, def) in terminals.into_iter().chain(&run.template.steps).enumerate() {
        let Some(state) = states.remove(def.id.as_str()) else {
            continue;
        };
        if def.kind != WorkflowStepKind::Agent
            || state.status != WorkflowStepStatus::Done
            || (def.id == TEAM_COORDINATOR && team.result_step.as_deref() != Some(TEAM_COORDINATOR))
        {
            continue;
        }
        let Some((body, missing)) = read(Some(home), &run.id, state) else {
            continue;
        };
        if body.trim().is_empty() {
            continue;
        }
        let title = match &state.cwd {
            Some(path) if path != &run.cwd => Cow::Owned(format!("{} · {path}", def.title)),
            _ => Cow::Borrowed(def.title.as_str()),
        };
        let truncated = missing || (body.len() <= PREVIEW + 3 && team.truncated.contains(&def.id));
        inputs.push((
            texts::report_label(lang, &title, truncated),
            body,
            def,
            index < terminal_count,
            truncated,
        ));
    }
    if inputs.is_empty() {
        return Err(bad_request("No completed agent report to send"));
    }
    // Count all framing before allocating body space. Even a very long task
    // or title must leave room for a labelled excerpt of every report.
    let intro = [
        (format!("# Arco · {label} · "), run.template.name.as_str()),
        (format!("\n\n{project} · "), run.cwd.as_str()),
        (
            format!("\n\n## {task}\n\n"),
            run.task.as_deref().unwrap_or_default(),
        ),
    ];
    const BEFORE: &str = "\n\n## ";
    const AFTER: &str = "\n\n";
    let framing = intro.iter().map(|(prefix, _)| prefix.len()).sum::<usize>()
        + inputs.len() * (BEFORE.len() + AFTER.len());
    let reserved = inputs
        .iter()
        .map(|(_, body, ..)| body.len().min(PREVIEW))
        .sum::<usize>();
    let fields = intro
        .iter()
        .map(|(_, value)| value.len())
        .chain(inputs.iter().map(|(label, ..)| label.len()))
        .collect();
    let fields = share(fields, BUDGET - framing - reserved.min(BUDGET / 2));
    let overhead = framing + fields.iter().sum::<usize>();
    let bodies = share(
        inputs.iter().map(|(_, body, ..)| body.len()).collect(),
        BUDGET - overhead,
    );
    let mut text = String::new();
    let (header_limits, label_limits) = fields.split_at(intro.len());
    if details.is_none() {
        text.reserve(overhead + bodies.iter().sum::<usize>());
        for ((prefix, value), &limit) in intro.into_iter().zip(header_limits) {
            text.push_str(&prefix);
            text.push_str(&bounded(lang, value, limit));
        }
    }
    // A send that fits already includes every link. Skip the Markdown pass
    // unless the caller wants the document index or we need to preserve links.
    let index_links = details.is_some()
        || inputs
            .iter()
            .zip(&bodies)
            .any(|((_, body, ..), limit)| body.len() > *limit);
    let mut link_budget = if index_links { 64 * 1024 } else { 0 };
    for (((label, body, step, terminal, missing), &label_limit), limit) in
        inputs.into_iter().zip(label_limits).zip(bodies)
    {
        // Both paths consume the same total link budget and produce the same
        // text, even when a large report needs a link from its middle.
        let links = document_links(&body, &mut link_budget);
        let truncated = missing || body.len() > limit;
        let body = fit_body(lang, body, limit, &links);
        if let Some(out) = &mut details {
            out.push(WorkflowDeliveryReport {
                step_id: step.id.clone(),
                title: bounded(lang, &step.title, 512).into_owned(),
                terminal,
                truncated,
                links,
                body,
            });
        } else {
            text.push_str(BEFORE);
            text.push_str(&bounded(lang, &label, label_limit));
            text.push_str(AFTER);
            text.push_str(&body);
        }
    }
    Ok(text)
}

impl Core {
    pub(crate) fn workflow_delivery(
        &self,
        params: WorkflowDeliveryParams,
    ) -> Result<WorkflowDelivery> {
        let run = self.workflow_run(&params.run_id)?;
        if run.status != WorkflowRunStatus::Done || run.updated_at != params.run_version {
            return Err(bad_request(
                "Open the latest completed team run to view its reports",
            ));
        }
        let mut reports = Vec::new();
        report(
            &self.home,
            &run,
            self.interface_language(),
            Some(&mut reports),
        )?;
        Ok(WorkflowDelivery {
            run_id: run.id,
            run_version: run.updated_at,
            reports,
        })
    }

    pub(super) async fn team_origin(
        self: &Arc<Self>,
        id: &str,
        cwd: &str,
    ) -> Result<Arc<crate::sessions::Thread>> {
        let thread = self.thread(id).await?;
        let summary = thread.header().thread;
        let path = summary.cwd;
        let project = tokio::task::spawn_blocking(move || {
            path.map(|dir| crate::files::normalize(std::path::Path::new(&dir)))
        })
        .await
        .map_err(internal)?;
        if summary.id != id
            || !summary.resumable
            || project.as_deref() != Some(std::path::Path::new(cwd))
        {
            return Err(bad_request(
                "The original conversation is no longer available in this project",
            ));
        }
        Ok(thread)
    }

    /// Only the explicit send action calls this. The caller cannot substitute a destination.
    pub(crate) async fn send_team_result(self: &Arc<Self>, id: String) -> Result<WorkflowRun> {
        let core = self.clone();
        let (run, origin, text) = tokio::task::spawn_blocking(move || -> Result<_> {
            let run = core.workflow_run(&id)?;
            let team = run
                .team
                .as_ref()
                .ok_or_else(|| bad_request("Not a team run"))?;
            let origin = team
                .origin_thread_id
                .clone()
                .ok_or_else(|| bad_request("No original conversation"))?;
            if run.status != WorkflowRunStatus::Done || team.result_sent.is_some() {
                return Err(bad_request(
                    "Only an unsent, completed result can be submitted",
                ));
            }
            let text = report(&core.home, &run, core.interface_language(), None)?;
            Ok((run, origin, text))
        })
        .await
        .map_err(internal)??;
        let thread = self.team_origin(&origin, &run.cwd).await?;
        let core = self.clone();
        let id = run.id.clone();
        // Reserve before touching the session. A crash or lost reply must never replay a turn.
        tokio::task::spawn_blocking(move || {
            core.apply(&id, |m| {
                if m.run.updated_at != run.updated_at || m.run.status != WorkflowRunStatus::Done {
                    return Err(bad_request("The team result changed. Check the run again."));
                }
                m.run.team.as_mut().expect("completed team").result_sent = Some(false);
                Ok(())
            })
        })
        .await
        .map_err(internal)??;
        let sent = thread
            .send(
                vec![ContentBlock::Text { text }],
                Some(ThreadSendMode::Queue),
                Some(("arco-team".into(), run.id.clone())),
            )
            .await;
        if let Err(error) = &sent
            && error.code == ErrorCode::DeliveryUnknown
        {
            return sent.map(|_| run);
        }
        if sent.is_ok() {
            self.wake_archived_thread(&origin);
        }
        let core = self.clone();
        let accepted = sent.is_ok();
        let updated = tokio::task::spawn_blocking(move || {
            core.apply(&run.id, |m| {
                m.run.team.as_mut().expect("completed team").result_sent = accepted.then_some(true);
                Ok(())
            })
        })
        .await
        .map_err(internal)??;
        sent.map(|_| updated)
    }
}

const CHAT_BYTES: usize = 64 * 1024;
const CHAT_TURNS: usize = 6;
const CONTEXTS: &str = "team-context";

/// Work backwards from the last exchange. Keep each question with its replies.
/// Exclude background notices, private reasoning, tool calls and attachments.
pub(super) fn conversation(items: &[arco_proto::Item], lang: Lang) -> (String, u32, bool) {
    use arco_proto::ItemKind;
    let (user, agent, gap) = match lang {
        Lang::Zh => ("用户", "智能体", "\n[…正文过长，已省略中间部分…]\n"),
        Lang::En => (
            "User",
            "Agent",
            "\n[... middle of long message omitted ...]\n",
        ),
    };
    let mut messages = Vec::new();
    let mut turns = 0;
    let mut used = 0;
    let mut clipped = false;
    // Leave space for the question even if its answer alone exhausts the budget.
    let mut need_question = false;
    for item in items.iter().rev() {
        let (speaker, text, question) = match &item.kind {
            ItemKind::UserMessage {
                content,
                from: None,
            } => (user, crate::transcript::user_text(content), true),
            ItemKind::AgentMessage {
                text,
                streaming: false,
            } => (agent, Cow::Borrowed(text.as_str()), false),
            _ => continue,
        };
        if text.trim().is_empty() {
            continue;
        }
        if turns >= CHAT_TURNS || used + 256 >= CHAT_BYTES || (clipped && !need_question) {
            clipped = true;
            break;
        }
        let remaining = CHAT_BYTES - used - speaker.len() - 8;
        let room = if question {
            remaining
        } else {
            remaining.saturating_sub(remaining.min(4096) / 2)
        };
        if room < 128 || (clipped && !question) {
            clipped = true;
            continue;
        }
        let body = if text.len() > room {
            clipped = true;
            Cow::Owned(ends(&text, room, gap))
        } else {
            text
        };
        let line = format!("[{speaker}]\n{body}");
        used += line.len() + 2;
        messages.push(line);
        if question {
            turns += 1;
        }
        need_question = !question;
    }
    messages.reverse();
    (messages.join("\n\n"), messages.len() as u32, clipped)
}

pub(super) fn freeze_context(
    home: &Home,
    run: &str,
    items: &[arco_proto::Item],
    lang: Lang,
) -> Result<(u32, bool)> {
    let (body, count, clipped) = conversation(items, lang);
    if count > 0 {
        let title = match lang {
            Lang::Zh => "原会话记录（仅作背景，以下是过往对话）",
            Lang::En => "Original chat transcript (historical context only)",
        };
        let note = match (lang, clipped) {
            (_, false) => "",
            (Lang::Zh, true) => "（部分历史已省略）",
            (Lang::En, true) => " (some history omitted)",
        };
        store::save(home, CONTEXTS, run, &format!("{title}{note}\n\n{body}"))?;
    }
    Ok((count, clipped))
}

pub(super) fn attach_context(home: &Home, run: &str, text: &mut String) -> Result<()> {
    let body = store::load::<String>(home, CONTEXTS, run)?
        .filter(|s| !s.is_empty() && s.len() <= CHAT_BYTES + 512)
        .ok_or_else(|| bad_request("The saved conversation context is unavailable"))?;
    // Leave the workflow label first and the task, dependencies and output format last.
    let at = text.find('\n').map_or(0, |i| i + 1);
    text.insert_str(at, &format!("{body}\n\n---\n\n"));
    Ok(())
}

#[test]
fn report_links_skip_samples_and_unsafe_schemes_and_respect_a_byte_budget() {
    let data = "[Guide](docs/plan.md) `docs/plan.md` [Remote](https://example.org/path)\n\n`成果 文件.pdf`\n\n~~~\n[ignore](script.md)\n~~~\n\n![example](ignore.png) [ignore](javascript:run) [ignore](//remote/share.md) [ignore](https://user@example.org/)\n";
    let mut room = 1024;
    let links = document_links(data, &mut room);
    assert_eq!(
        links,
        ["docs/plan.md", "https://example.org/path", "成果 文件.pdf"]
    );
    let mut small = "docs/plan.md".len();
    assert_eq!(document_links(data, &mut small), ["docs/plan.md"]);
    assert_eq!(small, 0);
}
