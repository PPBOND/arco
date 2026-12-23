use super::*;

/// The decoded transcript and the number of saved steps it came from.
pub(super) fn read_steps(path: &Path) -> rusqlite::Result<(Transcript, usize)> {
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
    let transcript = Transcript {
        refused: builder.refused(),
        items: builder.finish(),
        store_ids: true,
        ..Transcript::default()
    };
    Ok((transcript, saved))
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
