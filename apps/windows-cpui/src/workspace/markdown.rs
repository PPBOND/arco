//! Resolve preview links and heading anchors independently of the file viewer.
pub(super) fn is_absolute(path: &str) -> bool {
    path.starts_with('/') || path.as_bytes().get(1) == Some(&b':')
}
/// The file a relative Markdown link in the folder `base` names, with `.` and `..` resolved
/// here as the core reads no path with `..` in it, and relative to `cwd` when inside it.
pub(super) fn markdown_target(cwd: &str, base: &str, href: &str) -> String {
    let href = href.replace('\\', "/");
    if is_absolute(&href) || href.starts_with("~/") {
        return href;
    }
    let base = base.replace('\\', "/");
    let mut parts: Vec<&str> = base.trim_end_matches('/').split('/').collect();
    for part in href.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.len() > 1 => {
                parts.pop();
            }
            ".." => {}
            other => parts.push(other),
        }
    }
    let path = parts.join("/");
    let root = format!("{}/", cwd.replace('\\', "/").trim_end_matches('/'));
    let windows = root.as_bytes().get(1) == Some(&b':');
    let inside = path
        .get(..root.len())
        .is_some_and(|head| head == root || windows && head.eq_ignore_ascii_case(&root));
    if inside {
        path[root.len()..].to_owned()
    } else {
        path
    }
}
/// A heading's anchor as GitHub writes it: lower case, spaces to `-`, other punctuation gone.
fn heading_slug(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            c if c.is_alphanumeric() => Some(c),
            _ => None,
        })
        .collect()
}
fn atx_heading(line: &str) -> Option<&str> {
    let level = line.bytes().take_while(|&b| b == b'#').count();
    let rest = &line[level..];
    ((1..=6).contains(&level) && (rest.is_empty() || rest.starts_with([' ', '\t'])))
        .then(|| rest.trim().trim_end_matches('#').trim_end())
}
fn setext_underline(line: &str) -> bool {
    let line = line.trim();
    !line.is_empty() && (line.bytes().all(|b| b == b'=') || line.bytes().all(|b| b == b'-'))
}
/// Each heading's anchor, numbered on repeats as GitHub does, and the rendered row its line
/// falls in, in one pass over the source.
pub(super) fn markdown_headings(lines: &[String], ranges: &[(u32, u32)]) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut seen: std::collections::HashMap<String, usize> = Default::default();
    let mut fence: Option<&str> = None;
    let mut row = 0;
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if let Some(open) = fence {
            if trimmed.starts_with(open) {
                fence = None;
            }
            continue;
        }
        if let Some(open) = ["```", "~~~"].into_iter().find(|f| trimmed.starts_with(*f)) {
            fence = Some(open);
            continue;
        }
        let text = match atx_heading(trimmed) {
            Some(text) => text,
            None if !trimmed.trim().is_empty()
                && lines.get(i + 1).is_some_and(|next| setext_underline(next)) =>
            {
                trimmed.trim_end()
            }
            None => continue,
        };
        let number = i as u32 + 1;
        while ranges.get(row).is_some_and(|&(_, end)| end < number) {
            row += 1;
        }
        if row == ranges.len() {
            break;
        }
        let slug = heading_slug(text);
        let repeat = seen.entry(slug.clone()).or_default();
        let anchor = match *repeat {
            0 => slug,
            n => format!("{slug}-{n}"),
        };
        *repeat += 1;
        out.push((anchor, row));
    }
    out
}
