use super::*;

impl MainFile {
    pub(super) fn new() -> Self {
        Self {
            offset: 0,
            created: None,
            head: Vec::new(),
            tail: Vec::new(),
            links: None,
            transcript: HistoryTranscript::new(),
            #[cfg(test)]
            parsed_from: 0,
        }
    }

    pub(super) fn continues(
        &self,
        file: &File,
        len: u64,
        created: Option<SystemTime>,
    ) -> io::Result<bool> {
        if len < self.offset || created != self.created {
            return Ok(false);
        }
        let tail = self.offset - self.tail.len() as u64;
        Ok(read_at(file, 0, self.head.len() as u64)? == self.head
            && read_at(file, tail, self.tail.len() as u64)? == self.tail)
    }

    /// Parses the complete lines in `[offset, end)`. Rewind markers can remove rows above them,
    /// so the links come first; when the removed set changes for a row already parsed, the
    /// rows are parsed again from the start.
    pub(super) fn update(&mut self, file: &File, end: u64) -> io::Result<Vec<u8>> {
        let start = self.offset;
        let mut from = start;
        // Most histories contain no rewinds. Apply those rows in the same pass
        // that checks for a cut. The first cut switches to link-aware replay.
        let (complete, rest) = if let Some(links) = &mut self.links {
            scan_range(file, start, end, |line| links.add(line))?
        } else {
            // An append can rewind a previous row. Inspect its small suffix
            // before mutating the cached prefix so unrelated cuts keep it intact.
            let mut events = Vec::new();
            let mut marked = false;
            let (complete, rest) = scan_range(file, start, end, |line| {
                marked |= is_cut(line);
                if start == 0 && !marked {
                    self.transcript.row(line, None, &mut events);
                }
            })?;
            if !marked && !is_cut(&rest) {
                if start != 0 {
                    scan_range(file, start, complete, |line| {
                        self.transcript.row(line, None, &mut events)
                    })?;
                }
                return self.commit_boundary(file, complete, rest, start);
            }
            if start == 0 {
                self.transcript = HistoryTranscript::new();
            }
            let mut links = Links::default();
            let scanned = scan_range(file, 0, end, |line| links.add(line))?;
            self.links = Some(links);
            scanned
        };
        let rewound = match &self.links {
            None => HashSet::new(),
            Some(links) if rest.is_empty() => links.rewound.clone(),
            Some(links) => {
                let mut links = links.clone();
                links.add(&rest);
                links.rewound
            }
        };
        let transcript = &mut self.transcript;
        if transcript
            .rewound
            .symmetric_difference(&rewound)
            .any(|id| transcript.seen.contains(id))
        {
            *transcript = HistoryTranscript::new();
            from = 0;
        }
        transcript.rewound = rewound;
        let mut events = Vec::new();
        scan_range(file, from, complete, |line| {
            transcript.row(line, None, &mut events)
        })?;
        self.commit_boundary(file, complete, rest, from)
    }

    fn commit_boundary(
        &mut self,
        file: &File,
        complete: u64,
        rest: Vec<u8>,
        _from: u64,
    ) -> io::Result<Vec<u8>> {
        #[cfg(test)]
        {
            self.parsed_from = _from;
        }
        let anchor = complete.min(ANCHOR);
        self.head = read_at(file, 0, anchor)?;
        self.tail = read_at(file, complete - anchor, anchor)?;
        self.offset = complete;
        Ok(rest)
    }
}

impl Default for Cache {
    fn default() -> Self {
        // The core owns materialized timelines. Avoid a second full copy of a
        // transcript too large to fit its dormant session budget. Background
        // append indexing has its own cache and admission policy.
        Self::with_limits(3, 16 << 20, 1 << 20)
    }
}

impl Cache {
    pub(super) fn with_limits(max_files: usize, max_bytes: u64, min_bytes: u64) -> Self {
        Self {
            files: Mutex::default(),
            max_files,
            max_bytes,
            min_bytes,
        }
    }

    /// Keeps nothing: for reads whose parsed state should not stay in memory afterwards.
    pub(crate) fn disabled() -> Self {
        Self::with_limits(0, 0, 1)
    }

    pub(super) fn take(&self, path: &Path) -> Option<MainFile> {
        let mut files = self.files.lock().unwrap_or_else(PoisonError::into_inner);
        let index = files.iter().position(|(cached, _)| cached == path)?;
        Some(files.remove(index).1)
    }

    pub(super) fn keeps(&self, bytes: u64) -> bool {
        (self.min_bytes..=self.max_bytes).contains(&bytes)
    }

    pub(super) fn put(&self, path: PathBuf, file: MainFile) {
        let mut evicted = Vec::new();
        let mut files = self.files.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = files.iter().position(|(cached, _)| *cached == path) {
            evicted.push(files.remove(index));
        }
        files.push((path, file));
        let mut bytes: u64 = files.iter().map(|(_, file)| file.offset).sum();
        while files.len() > self.max_files || bytes > self.max_bytes {
            let oldest = files.remove(0);
            bytes -= oldest.1.offset;
            evicted.push(oldest);
        }
        drop(files);
        drop(evicted);
    }
}

pub(super) fn read_at(file: &File, at: u64, len: u64) -> io::Result<Vec<u8>> {
    let mut reader = file;
    reader.seek(SeekFrom::Start(at))?;
    let mut bytes = Vec::with_capacity(len as usize);
    arco_agent_api::blocking::Reader(reader.take(len)).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Candidates for the latest user row a rewind request has seen, best first.
pub(crate) fn latest_user_rows(root: &Path, id: &str) -> Result<Vec<String>> {
    let path = locate(root, id)?.ok_or_else(not_found)?;
    let rewound = rewound_rows(&path).map_err(io_error)?;
    let file = open_optional(&path)
        .map_err(io_error)?
        .ok_or_else(not_found)?;
    let mut message = None;
    let mut any = None;
    scan(file, |line| {
        if !has_type(line, |kind| kind == b"user") {
            return;
        }
        let Ok(row) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let Some(id) = string(&row, "uuid").filter(|id| {
            row["type"] == "user" && row["isSidechain"] != true && !rewound.contains(*id)
        }) else {
            return;
        };
        any = Some(id.to_owned());
        let content = &row["message"]["content"];
        let result = content
            .as_array()
            .is_some_and(|blocks| blocks.iter().any(|block| block["type"] == "tool_result"));
        if !result && !synthetic_user(&row) {
            let blocks = user_content(content);
            if !blocks.is_empty() && injected_user(content, &blocks).is_none() {
                message = Some(id.to_owned());
            }
        }
    })
    .map_err(io_error)?;
    let mut candidates: Vec<_> = message.into_iter().chain(any).collect();
    candidates.dedup();
    Ok(candidates)
}

pub(crate) fn was_rewound(root: &Path, id: &str, target: &str) -> Result<bool> {
    let Some(path) = locate(root, id)? else {
        return Ok(false);
    };
    Ok(rewound_rows(&path).map_err(io_error)?.contains(target))
}

pub(super) fn read_sidechain_meta(path: &Path) -> io::Result<Value> {
    let Some(file) = open_optional(path)? else {
        return Ok(Value::Null);
    };
    let meta = serde_json::from_reader(BufReader::new(arco_agent_api::blocking::Reader(file)))
        .unwrap_or(Value::Null);
    arco_agent_api::blocking::check_io()?;
    Ok(meta)
}
