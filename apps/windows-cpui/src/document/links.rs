use super::*;

/// A link to a file on this machine, as the path and the lines it points at as written:
/// `src/a.rs#L24-L27`, `src/a.rs:24-27` and `src/a.rs:24:5` point at `src/a.rs`, lines `24-L27`,
/// `24-27` and `24`; [`lines_text`] shows them alike.
/// Web, mail and in-page links are not files.
pub(crate) fn file_link(target: &str) -> Option<(&str, Option<&str>)> {
    let target = target.trim();
    let target = match target.strip_prefix("file://") {
        Some(path) => {
            let drive = path.as_bytes();
            if drive.len() > 2
                && drive[0] == b'/'
                && drive[1].is_ascii_alphabetic()
                && drive[2] == b':'
            {
                &path[1..]
            } else {
                path
            }
        }
        None => target,
    };
    let web = target.contains("://")
        || ["mailto:", "tel:", "data:"]
            .iter()
            .any(|scheme| target.starts_with(scheme));
    if target.is_empty() || target.starts_with('#') || web {
        return None;
    }
    let (path, lines) = match target.split_once('#') {
        Some((path, fragment)) => (path, fragment_lines(fragment)),
        None => colon_lines(target),
    };
    let scheme = path.split_once(':').is_some_and(|(scheme, _)| {
        scheme.len() > 1
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    (!name.is_empty() && !scheme).then_some((path, lines))
}

/// The file a local link opens, percent-decoded, and the first line it points at.
pub(crate) fn local_file(target: &str) -> Option<(String, Option<u32>)> {
    let (path, lines) = file_link(target)?;
    let path = crate::inline_images::decode(path).unwrap_or_else(|| path.to_owned());
    let line = lines
        .and_then(|lines| lines.split('-').next())
        .and_then(|first| first.parse().ok())
        .filter(|line| *line > 0);
    Some((path, line))
}

/// `L24-L27` is lines `24-L27`, and `L24C3` line `24`.
pub(super) fn fragment_lines(fragment: &str) -> Option<&str> {
    let lines = fragment.strip_prefix('L')?;
    let end = lines
        .find(|c: char| !c.is_ascii_digit() && c != '-' && c != 'L')
        .unwrap_or(lines.len());
    let lines = &lines[..end];
    let first = lines.split('-').next()?;
    (!first.is_empty() && first.bytes().all(|b| b.is_ascii_digit())).then_some(lines)
}

/// Splits `a.rs:24-27` or `a.rs:24:5` into the path and its lines; a drive letter such as `C:` is
/// part of the path.
pub(super) fn colon_lines(target: &str) -> (&str, Option<&str>) {
    let numeric = |text: &str| {
        let mut parts = text.splitn(2, '-');
        let digits = |part: Option<&str>| {
            part.is_some_and(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        };
        digits(parts.next()) && parts.next().is_none_or(|end| digits(Some(end)))
    };
    let mut path = target;
    let mut lines = None;
    for _ in 0..2 {
        match path.rsplit_once(':') {
            Some((head, tail)) if numeric(tail) && !head.is_empty() => {
                lines = Some(tail);
                path = head;
            }
            _ => break,
        }
    }
    (path, lines)
}

/// Lines as a file link shows them: `24-L27` reads `24-27`.
pub(crate) fn lines_text(lines: &str) -> String {
    lines.replace('L', "")
}

/// The lines a path-like label names itself, as `a.rs:24-27` does.
pub(crate) fn label_lines(label: &str) -> Option<&str> {
    let label = label.trim();
    if label.contains(char::is_whitespace) {
        return None;
    }
    colon_lines(label.split('#').next().unwrap_or(label)).1
}

/// What a file link shows: a label that is only a path shows the file's name; any other label
/// stays as written.
pub(crate) fn file_link_label<'a>(label: &'a str, path: &'a str) -> &'a str {
    let trimmed = label.trim();
    if trimmed.is_empty() {
        return image_name(path);
    }
    let path_like = !trimmed.contains(char::is_whitespace)
        && (trimmed.contains(['/', '\\']) || trimmed.contains('.'));
    if !path_like {
        return label;
    }
    let (named, _) = colon_lines(trimmed.split('#').next().unwrap_or(trimmed));
    named.rsplit(['/', '\\']).next().unwrap_or(named)
}
