use super::*;

/// Which CLI conversations were created by which kind of `agy` run, from the CLI's own logs.
pub(super) fn cli_modes(root: &Path) -> HashMap<String, CliMode> {
    let mut out = HashMap::new();
    let Ok(dir) = fs::read_dir(root.join("log")) else {
        return out;
    };
    for entry in dir.flatten() {
        if arco_agent_api::blocking::cancelled() {
            return out;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".log") {
            continue;
        }
        let Ok(file) = fs::File::open(entry.path()) else {
            continue;
        };
        let mut bytes = Vec::new();
        if arco_agent_api::blocking::Reader(file)
            .read_to_end(&mut bytes)
            .is_err()
        {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let mode = if name.starts_with("acp-server") {
            CliMode::Acp
        } else if text.contains("printmode.go") || text.contains("Print mode:") {
            CliMode::Print
        } else {
            CliMode::Interactive
        };
        for (pos, _) in text.match_indices("Created conversation ") {
            if arco_agent_api::blocking::cancelled() {
                return out;
            }
            let id: String = text[pos + 21..]
                .chars()
                .take_while(|c| c.is_ascii_hexdigit() || *c == '-')
                .collect();
            if !id.is_empty() {
                out.entry(id).or_insert(mode);
            }
        }
    }
    out
}

/// The decoded items and the number of saved steps they came from.
pub(super) fn read_steps(path: &Path) -> rusqlite::Result<(Vec<arco_agent_api::ItemDraft>, usize)> {
    let conn = open_readonly(path)?;
    let mut builder = steps::Builder::default();
    let mut saved = 0;
    batches(
        &conn,
        "SELECT idx, step_type, status, step_payload, error_details FROM steps
         WHERE idx > ?1 ORDER BY idx LIMIT ?2",
        i64::MIN,
        |row| {
            Ok((
                row.get(0)?,
                (
                    row.get(1)?,
                    row.get(2)?,
                    row.get::<_, Option<Vec<u8>>>(3)
                        .unwrap_or_default()
                        .unwrap_or_default(),
                    row.get::<_, Option<Vec<u8>>>(4).unwrap_or_default(),
                ),
            ))
        },
        |idx, (kind, status, payload, error)| {
            saved += 1;
            builder.step(idx, kind, status, &payload, error.as_deref());
        },
    )?;
    Ok((builder.finish(), saved))
}

/// The saved transcript of a conversation from whichever root has it, preferring one with items.
/// A conversation without saved steps is empty rather than unknown. `None` when no root has the
/// conversation or any root has saved steps that could not be decoded: only the agent's own
/// replay can show it then, even if another root holds an empty copy.
pub fn read_saved(roots: &[PathBuf], conversation_id: &str) -> Result<Option<Transcript>> {
    let mut empty = None;
    let mut undecoded = false;
    let mut failure = None;
    for root in roots {
        match Store::open(root).read_counting_steps(conversation_id) {
            Ok((transcript, _)) if !transcript.items.is_empty() => return Ok(Some(transcript)),
            Ok((transcript, 0)) => {
                empty.get_or_insert(transcript);
            }
            Ok(_) => undecoded = true,
            Err(error) if matches!(error.code, ErrorCode::NotFound | ErrorCode::BadRequest) => {}
            Err(error) => {
                failure.get_or_insert(error);
            }
        }
    }
    match failure {
        Some(error) => Err(error),
        None if undecoded => Ok(None),
        None => Ok(empty),
    }
}

pub(super) fn shorten(s: &str, max: usize) -> String {
    let line = s
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    match line.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line.to_owned(),
    }
}
