use super::*;

pub(super) fn pending_writes(
    root: &Path,
    pending: &mut HashMap<String, Patch>,
    journal: &mut Journal,
) -> Vec<Reply> {
    let mut replies = Vec::with_capacity(pending.len());
    let mut recovered = Vec::new();
    let mut failed = Vec::new();
    let mut released = false;
    for (key, mut patch) in pending.drain() {
        let protected = recover_draft(root, journal, &key, &mut recovered);
        let result = protected.map_or_else(
            || {
                journal.preserve(&key, &mut patch.draft)?;
                save(root, &key, &patch.draft, patch.revision)
            },
            Err,
        );
        match result {
            Ok(hashes) => {
                if let Some(old) = journal.images.insert(key.clone(), hashes)
                    && !released
                    && !old.is_empty()
                    && old != journal.images[&key]
                {
                    let kept: BTreeSet<_> = journal.images[&key].iter().collect();
                    released = old.iter().any(|hash| !kept.contains(hash));
                }
                replies.push(Reply::Written {
                    key,
                    revision: patch.revision,
                });
            }
            Err(error) => {
                replies.push(Reply::Failed {
                    key: key.clone(),
                    revision: patch.revision,
                    error,
                });
                failed.push((key, patch));
            }
        }
    }
    pending.extend(failed);
    if released {
        collect_images(root, journal);
    }
    if !recovered.is_empty() {
        replies.insert(0, Reply::Recovered(recovered));
    }
    replies
}

fn recover_draft(
    root: &Path,
    journal: &mut Journal,
    key: &str,
    recovered: &mut Vec<(String, Option<Saved>)>,
) -> Option<String> {
    let name = filename(key);
    if let std::collections::btree_map::Entry::Occupied(mut blocked) = journal.blocked.entry(name) {
        let name = blocked.key();
        match root.join(name).symlink_metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                blocked.remove();
                recovered.push((key.to_owned(), None));
                None
            }
            _ => match record(root, name) {
                Ok(file) => {
                    blocked.remove();
                    journal.observe(key, &file.draft);
                    journal
                        .images
                        .insert(key.to_owned(), image_hashes(&file.draft));
                    recovered.push((key.to_owned(), Some(file.draft)));
                    None
                }
                Err(error) => {
                    blocked.insert(error.clone());
                    Some(error)
                }
            },
        }
    } else {
        None
    }
}

pub(super) fn announce_load(
    root: &Path,
    journal: &mut Journal,
    replies: &mpsc::Sender<Reply>,
) -> bool {
    match load(root) {
        Ok(snapshot) => {
            journal.blocked = snapshot.blocked.clone();
            journal
                .claimed
                .retain(|key| !journal.blocked.contains_key(&filename(key)));
            journal.images.clear();
            for (key, draft) in &snapshot.drafts {
                journal.observe(key, draft);
                journal.images.insert(key.clone(), image_hashes(draft));
            }
            collect_images(root, journal);
            let _ = replies.send(Reply::Loaded(snapshot));
            true
        }
        Err(error) => {
            let _ = replies.send(Reply::LoadStatus(error));
            false
        }
    }
}

impl Worker {
    pub(crate) fn start(root: PathBuf, waker: cpui::Waker) -> Self {
        let (tx, commands) = mpsc::channel();
        let (replies, rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name("arco-drafts".into())
            .spawn(move || {
                let mut journal = Journal::default();
                let mut writable = announce_load(&root, &mut journal, &replies);
                waker.wake();
                let mut pending: HashMap<String, Patch> = HashMap::new();
                while let Ok(command) = commands.recv() {
                    let mut stop = false;
                    let mut reload = false;
                    // A Claim must not overtake a pre-restore Write carrying only newer text.
                    let mut barrier = None;
                    match command {
                        Command::Write(items) => pending.extend(items),
                        Command::RememberThread(id) => {
                            if let Err(error) = save_last_thread(&root, &id) {
                                eprintln!("Unable to remember the last conversation: {error}");
                            }
                            continue;
                        }
                        Command::RememberSplit(layout) => {
                            if let Err(error) = save_split(&root, layout.as_ref()) {
                                eprintln!("Unable to remember the split window: {error}");
                            }
                            continue;
                        }
                        Command::RememberPlaces(places) => {
                            let kept = (!places.is_empty()).then_some(&places);
                            if let Err(error) = save_marker(&root, PLACES, kept) {
                                eprintln!("Unable to remember the reading places: {error}");
                            }
                            continue;
                        }
                        Command::Claim(keys) => journal.claim(keys),
                        Command::Retry => reload = true,
                        Command::Barrier(id) => barrier = Some(id),
                        Command::StopQuiet => stop = true,
                        Command::Stop => {
                            stop = true;
                            reload = true;
                        }
                    }
                    if reload || (!writable && !stop) {
                        writable = announce_load(&root, &mut journal, &replies);
                    }
                    if writable {
                        for reply in pending_writes(&root, &mut pending, &mut journal) {
                            let _ = replies.send(reply);
                        }
                    }
                    if let Some(id) = barrier {
                        let _ = replies.send(Reply::Barrier(id));
                    }
                    waker.wake();
                    if stop {
                        break;
                    }
                }
            })
            .expect("Could not start native draft writer thread");
        Self {
            tx,
            rx,
            join: Some(join),
            stopping: false,
        }
    }
}
