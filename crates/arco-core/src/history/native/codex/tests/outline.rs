use super::*;
use std::sync::Mutex;

/// How much was read of each file and of the items in each store. Other cases run at the same time.
static READ: Mutex<Option<HashMap<PathBuf, u64>>> = Mutex::new(None);

pub(crate) fn count(file: Option<&str>, bytes: &[u8]) {
    add(Path::new(file.unwrap_or_default()), bytes.len());
}

fn add(file: &Path, bytes: usize) {
    let mut read = READ.lock().unwrap();
    let read = read.get_or_insert_default();
    *read.entry(file.to_owned()).or_default() += bytes as u64;
}

/// What was read so far below a folder.
pub(crate) fn bytes_read(folder: &Path) -> u64 {
    let read = READ.lock().unwrap();
    let read = read.iter().flatten();
    read.filter(|(file, _)| file.starts_with(folder))
        .map(|(_, bytes)| bytes)
        .sum()
}

pub(crate) struct Counted<R>(pub PathBuf, pub R);

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.1.read(buffer)?;
        add(&self.0, read);
        Ok(read)
    }
}

/// A core that a client goes back in.
#[derive(Default)]
pub(super) struct Paged {
    cache: ProjectionCache,
    store: StoreCache,
}

impl Paged {
    fn page(&self, root: &Path, id: &str, place: (u64, usize), defer: bool) -> ThreadItemsResult {
        let files = rollout_parts(root, id, None).unwrap();
        let read = |open| {
            let (before, limit) = place;
            let at = PageAt {
                before,
                limit,
                defer,
                open,
            };
            let page = self
                .cache
                .numbered_page(root, (id, false), &files, &self.store, at);
            page.unwrap()
        };
        let page = read(false).unwrap();
        // An open conversation has the same numbers, if it can be read by pages.
        if let Some(open) = read(true) {
            assert_eq!(
                (open.items, open.has_more),
                (page.items.clone(), page.has_more)
            );
        }
        page
    }

    /// Whether the pages from the end to the start are together what a whole read gives. That one
    /// begins with nothing known.
    pub fn is_like_whole(&self, root: &Path, id: &str, limit: usize) -> bool {
        let whole = whole(root, id);
        for defer in [true, false] {
            let expected = whole.iter().map(|item| match defer {
                true => crate::transcript::page::page_item(item),
                false => item.clone(),
            });
            let expected: Vec<_> = expected.collect();
            let mut end = expected.len();
            let mut before = u64::MAX;
            loop {
                let page = self.page(root, id, (before, limit), defer);
                let start = end.saturating_sub(limit);
                assert_eq!(page.items, expected[start..end], "before {before} of {id}");
                assert_eq!(page.has_more, start > 0);
                if start == 0 {
                    break;
                }
                (end, before) = (start, page.items[0].ordinal);
            }
        }
        !whole.is_empty()
    }
}

/// All items with the numbers that the core gives them.
fn whole(root: &Path, id: &str) -> Vec<Item> {
    let read = fallback(root, id, None, false).unwrap().unwrap();
    let mut items: Vec<Item> = Vec::new();
    for draft in read.items {
        let known = items.iter().position(|item| item.id == draft.id);
        let at = known.unwrap_or(items.len());
        let item = Item {
            id: draft.id,
            ordinal: at as u64 + 1,
            ts: draft.ts,
            turn_id: draft.turn_id,
            kind: draft.kind,
        };
        match known {
            Some(at) => items[at] = item,
            None => items.push(item),
        }
    }
    items
}

const ONE: &str = "01a20000-0000-7000-8000-000000000001";
const LATER: &str = "01a20000-0000-7000-8000-0000000000b1";

fn event(second: usize, payload: Value) -> String {
    let time = format!("2026-12-24T00:00:{second:02}Z");
    json!({"timestamp":time,"type":"event_msg","payload":payload}).to_string() + "\n"
}

/// What older versions of Codex wrote: only events, some of which go on from others.
fn older_events() -> Vec<String> {
    let long = "a line of text\n".repeat(2000);
    let picture = format!("data:image/png;base64,{}", "A".repeat(40_000));
    let lines = [
        json!({"type":"task_started","turn_id":"1"}),
        json!({"type":"user_message","message":"first","images":[picture]}),
        json!({"type":"exec_command_begin","call_id":"a","turn_id":"1","command":["ls","-R"],"cwd":"/work"}),
        json!({"type":"exec_command_begin","call_id":"b","command":["cat"],"cwd":"/work"}),
        json!({"type":"exec_command_end","call_id":"b","aggregated_output":long,"exit_code":1}),
        json!({"type":"agent_message","message":"half way"}),
        json!({"type":"exec_command_end","call_id":"a","aggregated_output":"short","exit_code":0}),
        json!({"type":"patch_apply_end","call_id":"p","success":true,
            "changes":{"a.txt":{"type":"add","content":long}}}),
        json!({"type":"token_count","info":{"total_token_usage":{"output_tokens":9},
            "last_token_usage":{"input_tokens":5,"output_tokens":4}}}),
        json!({"type":"token_count","info":null}),
        json!({"type":"agent_message","message":"done"}),
        json!({"type":"task_complete","turn_id":"1","duration_ms":10}),
        json!({"type":"task_started","turn_id":"2"}),
        json!({"type":"user_message","message":"second"}),
        json!({"type":"turn_failed","error":{"message":"Overloaded"}}),
        json!({"type":"image_generation_end","call_id":"g","status":"completed","saved_path":"/work/g.png"}),
        json!({"type":"task_started","turn_id":"3"}),
        json!({"type":"turn_aborted","turn_id":"3"}),
    ];
    let mut lines: Vec<_> = lines
        .into_iter()
        .enumerate()
        .map(|(second, line)| event(second, line))
        .collect();
    // The model's own copy of the same things, a picture among it and a line that is no JSON.
    let copy = |payload: Value| {
        json!({"timestamp":"2026-12-24T00:00:30Z","type":"response_item","payload":payload})
            .to_string()
            + "\n"
    };
    lines.insert(
        3,
        copy(json!({"type":"function_call_output","call_id":"a","output":long})),
    );
    lines.insert(
        9,
        copy(
            json!({"type":"image_generation_call","id":"h","result":"","saved_path":"/work/h.png"}),
        ),
    );
    lines.insert(9, "\n".into());
    lines.insert(9, "{\"type\":\n".into());
    lines
}

fn older_file(root: &Path, own: Option<&str>) -> PathBuf {
    let folder = root.join("sessions");
    fs::create_dir_all(&folder).unwrap();
    let name = own.map_or(ONE.to_owned(), |own| format!("{ONE}_{own}"));
    folder.join(format!("rollout-2026-12-24T09-00-00-{name}.jsonl"))
}

#[test]
fn pages_of_an_older_file_are_those_of_a_whole_read() {
    let root = tempfile::tempdir().unwrap();
    let paged = Paged::default();
    let file = older_file(root.path(), None);
    let lines = older_events();
    // Codex is still writing. Then the user goes back, which gives the conversation another file.
    for count in 2..=lines.len() {
        fs::write(&file, lines[..count].concat()).unwrap();
        assert!(paged.is_like_whole(root.path(), ONE, 3), "{count} lines");
    }
    let later = older_file(root.path(), Some(LATER));
    let going_on = [
        event(
            40,
            json!({"type":"exec_command_end","call_id":"b","aggregated_output":"again"}),
        ),
        event(41, json!({"type":"user_message","message":"third"})),
    ];
    fs::write(&later, going_on.concat()).unwrap();
    assert!(paged.is_like_whole(root.path(), ONE, 3));
    for file in [file, later] {
        let packed = zstd::bulk::compress(&fs::read(&file).unwrap(), 1).unwrap();
        fs::write(file.with_extension("jsonl.zst"), packed).unwrap();
        fs::remove_file(file).unwrap();
    }
    for limit in [1, 3, 50] {
        assert!(paged.is_like_whole(root.path(), ONE, limit));
    }
}

/// Another text of the same length in the same file, and then another file in its place.
#[test]
fn a_page_never_shows_what_a_file_held_before() {
    let root = tempfile::tempdir().unwrap();
    let paged = Paged::default();
    let file = older_file(root.path(), None);
    let text = older_events().concat();
    let texts = [
        text.clone(),
        text.replace("second", "sEcond"),
        text.replace("half way", "a longer way"),
        event(1, json!({"type":"user_message","message":"other"})),
    ];
    for (at, text) in texts.iter().enumerate() {
        // Some file systems note the time of a change only so exactly.
        std::thread::sleep(std::time::Duration::from_millis(20));
        if at == 3 {
            fs::remove_file(&file).unwrap();
        }
        fs::write(&file, text).unwrap();
        for limit in [2, 50] {
            assert!(paged.is_like_whole(root.path(), ONE, limit), "text {at}");
        }
    }
}
