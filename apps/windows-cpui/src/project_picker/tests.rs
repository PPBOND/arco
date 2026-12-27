use super::*;

fn project(path: &str, threads: u32, at: Option<i64>) -> Project {
    Project {
        path: path.into(),
        name: basename(path).into(),
        exists: true,
        pinned: false,
        hidden: false,
        added: true,
        thread_count: threads,
        root_thread_count: threads,
        last_activity_at: at,
        last_root_activity_at: at,
    }
}

fn names(list: &[Candidate], entries: &[Entry]) -> Vec<String> {
    entries
        .iter()
        .map(|entry| match entry {
            Entry::Quick => "quick".into(),
            Entry::Separator => "-".into(),
            Entry::Older(n) => format!("older {n}"),
            Entry::Project(at) => list[*at].name.clone(),
        })
        .collect()
}

#[test]
fn projects_split_into_recent_and_older_by_the_activity_window_and_search_every_term() {
    let now = 100 * DAY;
    let mut pinned = project("C:/old-pinned", 3, Some(DAY));
    pinned.pinned = true;
    let mut hidden = project("C:/hidden", 1, Some(now));
    hidden.hidden = true;
    let mut gone = project("C:/gone", 1, Some(now));
    gone.exists = false;
    let projects = vec![
        project("C:/Users/a/work/alpha", 1, Some(now - DAY)),
        project("C:/Users/a/work/beta", 2, Some(now - 30 * DAY)),
        project("C:/Users/a/empty", 0, None),
        project("C:/Users/a/current", 1, Some(DAY)),
        pinned,
        hidden,
        gone,
        project("C:/Users/a/.arco/worktrees/1a2b/alpha", 1, Some(now)),
        project("C:/Users/a/.arco/scratch/s1", 1, Some(now)),
        project("C:/work/.orchestra/run", 1, Some(now)),
    ];
    let info = AppInfo {
        version: String::new(),
        protocol_version: 0,
        platform: "windows".into(),
        hostname: String::new(),
        home_dir: "C:/Users/a".into(),
        data_dir: "C:/Users/a/.arco".into(),
        remote_client: false,
        full_access: true,
        content_connections: false,
        relay_actions_v1: false,
    };
    let list = candidates(&projects, Some(&info), "c:/users/a/current", 14, now);
    assert_eq!(
        names(&list, &entries(&list, "", "Quick chat")),
        [
            "quick",
            "-",
            "old-pinned",
            "alpha",
            "current",
            "empty",
            "-",
            "older 1",
            "beta"
        ]
    );
    assert_eq!(list[1].tilde, "~/work/alpha");
    let all = candidates(&projects, Some(&info), "", 0, now);
    check_project_filter(all, list)
}

fn check_project_filter(
    all: Vec<crate::chat::project_picker::Candidate>,
    list: Vec<crate::chat::project_picker::Candidate>,
) {
    assert_eq!(
        names(&all, &entries(&all, "", "Quick chat")),
        [
            "quick",
            "-",
            "old-pinned",
            "alpha",
            "beta",
            "current",
            "empty"
        ]
    );
    assert_eq!(
        names(&list, &entries(&list, "  WORK  al ", "Quick chat")),
        ["alpha"]
    );
    assert_eq!(
        names(&list, &entries(&list, "~/work", "Quick chat")),
        ["alpha", "beta"]
    );
    assert_eq!(
        names(&list, &entries(&list, "quick", "Quick chat")),
        ["quick"]
    );
    assert_eq!(names(&list, &entries(&list, "快速", "快速对话")), ["quick"]);
    assert!(entries(&list, "nothing-matches", "Quick chat").is_empty());
    let rows = entries(&list, "", "Quick chat");
    assert_eq!(step(&rows, None, true), Some(0));
    assert_eq!(step(&rows, Some(0), true), Some(2));
    assert_eq!(step(&rows, Some(5), true), Some(8));
    assert_eq!(step(&rows, Some(8), true), Some(0));
    assert_eq!(step(&rows, Some(0), false), Some(8));
    assert_eq!(step(&[], None, true), None);
}

#[test]
fn three_hundred_projects_filter_in_one_pass_over_cached_lowercase_text() {
    let now = 100 * DAY;
    let projects: Vec<_> = (0..300)
        .map(|i| project(&format!("D:/Code/Repo-{i:03}"), 1, Some(now - i * DAY)))
        .collect();
    let list = candidates(&projects, None, "", 14, now);
    assert_eq!(list.len(), 300);
    assert!(
        list.iter()
            .all(|candidate| candidate.hay.contains("d:/code/repo-"))
    );
    let started = std::time::Instant::now();
    for query in ["r", "re", "rep", "repo-2", "repo-29", "repo-299"] {
        entries(&list, query, "Quick chat");
    }
    assert!(started.elapsed() < std::time::Duration::from_millis(50));
    assert_eq!(
        names(&list, &entries(&list, "REPO-29", "Quick chat")),
        (290..300)
            .map(|i| format!("Repo-{i:03}"))
            .collect::<Vec<_>>()
    );
    assert_eq!(tilde("C:\\Users\\A\\x", "c:\\users\\a"), "~\\x");
    assert_eq!(tilde("D:/x", "C:/Users/a"), "D:/x");
    assert_eq!(tilde("C:/Users/amy/x", "C:/Users/a"), "C:/Users/amy/x");
    assert_eq!(tilde("C:/Users/a/x", "C:/Users/a/"), "~/x");
}

#[cfg(windows)]
#[test]
fn enter_chooses_the_project_matching_text_from_the_same_frame() {
    use cpui::{App, accesskit::Role};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.project_picker(ui, 480.);
        }
    }
    let mut app = Conversation::default();
    app.product.catalogue.projects = vec![
        project("D:/work/alpha", 0, None),
        project("D:/work/alpha-docs", 0, None),
    ];
    let mut d = crate::test_driver::Driver::with_size(Page(app), 640., 480.);
    d.click(Role::Button, assets::t("composer.project"));
    d.frame();
    d.type_text("alpha");
    d.frame();
    d.ctx.input.text.push_str("-docs");
    d.key(Key::Enter);
    assert_eq!(d.app.0.product.cwd, "D:/work/alpha-docs");
}
