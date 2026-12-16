use super::*;

/// Rows that a rewind removed from the conversation. Claude keeps them in the file and appends a
/// marker that names the first removed row.
pub(super) fn rewound_rows(path: &Path) -> io::Result<HashSet<String>> {
    let mut marked = false;
    if let Some(file) = open_optional(path)? {
        scan(file, |line| marked = marked || is_cut(line))?;
    }
    let mut links = Links::default();
    if let Some(file) = open_optional(path)?.filter(|_| marked) {
        scan(file, |line| links.add(line))?;
    }
    Ok(links.rewound)
}

pub(super) fn is_cut(line: &[u8]) -> bool {
    static CUT: std::sync::LazyLock<memmem::Finder<'static>> =
        std::sync::LazyLock::new(|| memmem::Finder::new(b"\"cutUuid\""));
    CUT.find(line).is_some()
        && has_type(line, |kind| kind == b"last-prompt")
        && serde_json::from_slice::<RowLink>(line)
            .is_ok_and(|row| row.rewound && row.kind == "last-prompt" && row.cut_uuid.is_some())
}

impl Links {
    pub(super) fn add(&mut self, line: &[u8]) {
        let Ok(row) = serde_json::from_slice::<RowLink>(line) else {
            return;
        };
        if let Some(cut) = row
            .cut_uuid
            .filter(|_| row.rewound && row.kind == "last-prompt")
        {
            self.cut(cut);
            return;
        }
        let Some(id) = row.uuid else {
            return;
        };
        let parent = row.parent_uuid.or(row.logical_parent_uuid);
        if matches!(row.kind.as_str(), "user" | "assistant") {
            // A message that builds on a removed row means the conversation went on from there.
            let mut ancestor = parent.clone();
            while let Some(id) = ancestor.filter(|id| self.rewound.remove(id)) {
                ancestor = self.rows.get(&id).and_then(|link| link.parent.clone());
            }
        }
        let position = self.rows.len();
        match self.rows.get_mut(&id) {
            Some(link) if link.parent == parent => return,
            Some(link) => link.parent.clone_from(&parent),
            None => {
                let link = Link {
                    parent: parent.clone(),
                    position,
                };
                self.rows.insert(id.clone(), link);
            }
        }
        if let Some(parent) = parent {
            self.children.entry(parent).or_default().push(id);
        }
    }

    /// Removes the cut row and the rows below it. Claude's own walk visits rows once in file
    /// order, so below the cut row a child counts only when it appeared after its parent.
    pub(super) fn cut(&mut self, cut: String) {
        let mut removed = HashSet::from([cut.clone()]);
        let mut pending = vec![cut.clone()];
        while let Some(id) = pending.pop() {
            let Some(children) = self.children.get(&id) else {
                continue;
            };
            let after = (id != cut).then(|| self.rows[&id].position);
            for child in children {
                let link = &self.rows[child];
                if link.parent.as_ref() == Some(&id)
                    && after.is_none_or(|after| link.position > after)
                    && removed.insert(child.clone())
                {
                    pending.push(child.clone());
                }
            }
        }
        self.rewound.extend(removed);
    }
}

/// The main file parsed up to its last complete line, continued from the cached state when
/// Claude Code only appended to the file since. Returns the unterminated rest, which the caller
/// parses on its own copy so the cached state always ends at a line boundary.
pub(super) fn main_transcript(
    path: &Path,
    file: &File,
    cache: &Cache,
) -> io::Result<(HistoryTranscript, Vec<u8>)> {
    let meta = file.metadata()?;
    let created = meta.created().ok();
    let mut main = match cache.take(path) {
        Some(cached) if cached.continues(file, meta.len(), created)? => cached,
        _ => MainFile::new(),
    };
    let rest = main.update(file, meta.len())?;
    main.created = created;
    if !cache.keeps(main.offset) {
        return Ok((main.transcript, rest));
    }
    let transcript = main.transcript.clone();
    cache.put(path.to_owned(), main);
    Ok((transcript, rest))
}
