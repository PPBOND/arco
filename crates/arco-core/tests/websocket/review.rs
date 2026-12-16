use super::*;

pub(super) fn workspace_review_fixture(cwd: &Path) {
    let git = |args: &[&str]| {
        let result = std::process::Command::new("git")
            .current_dir(cwd)
            .args(["-c", "core.autocrlf=false", "-c", "core.fsmonitor=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    };
    git(&["init", "-q"]);
    let syntax = (1..=650)
        .map(|line| format!("pub fn sample_{line:04}() -> u32 {{ 42 }}\n"))
        .collect::<String>();
    fs::write(cwd.join("file.rs"), syntax).unwrap();
    fs::create_dir(cwd.join("nested")).unwrap();
    fs::write(cwd.join("nested/notes.txt"), "one\r\ntwo\r\nthree\r\nfour").unwrap();
    fs::write(cwd.join("README.md"), "# Heading\r\n\r\nFirst paragraph\r\n\r\n- Alpha\r\n- Beta\r\n\r\n```txt\r\nFenced block\r\n```").unwrap();
    fs::write(cwd.join("short-review.md"), "# Heading\r\n\r\nBefore the list\r\n\r\n- Alpha\r\n- Beta\r\n\r\n```txt\r\nFenced block\r\n```\r\n\r\nAfter the fence").unwrap();
    fs::create_dir_all(cwd.join("sub/deep")).unwrap();
    fs::write(cwd.join("sub/café.md"), "# Café\r\nSecond line").unwrap();
    fs::write(cwd.join("sub/deep/changed.rs"), "fn old() {}\n").unwrap();
    let context = (1..=1000)
        .map(|line| format!("context row {line:04}\n"))
        .collect::<String>();
    fs::write(cwd.join("sub/deep/context.txt"), &context).unwrap();
    let reopen_text = (1..=80)
        .map(|line| format!("review row {line:02}\n"))
        .collect::<String>();
    fs::write(cwd.join("reopen.txt"), &reopen_text).unwrap();
    let deep_context = (1..=28_000)
        .map(|line| format!("context line {line:05}\n"))
        .collect::<String>();
    fs::write(cwd.join("deep-context.txt"), &deep_context).unwrap();
    let baseline = baseline_repository(cwd);
    git(&["add", "."]);
    git(&[
        "-c",
        "user.email=review@example.test",
        "-c",
        "user.name=Review fixture",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-qm",
        "Review fixture",
    ]);
    git(&["mv", "rename-old.txt", "rename-new.txt"]);
    git(&["rm", "-q", "replace.txt"]);
    write_review_changes(cwd, reopen_text, deep_context, context, baseline)
}

fn baseline_repository(cwd: &Path) -> String {
    fs::write(cwd.join("gone.txt"), "deleted\n").unwrap();
    fs::write(cwd.join("replace.txt"), "before\nold last").unwrap();
    fs::write(
        cwd.join("big-list.md"),
        (1..=20_000)
            .map(|line| format!("- item{line:05}\n"))
            .collect::<String>(),
    )
    .unwrap();
    fs::write(
        cwd.join("big-fence.md"),
        format!(
            "```rust\n{}```",
            (1..=12_000)
                .map(|line| format!("let n = {line:05};\n"))
                .collect::<String>()
        ),
    )
    .unwrap();
    fs::write(
        cwd.join("big-table.md"),
        format!(
            "| Name | Size |\n| --- | --- |\n{}",
            (1..=5000)
                .map(|line| format!("| row{line:05} | {line} |\n"))
                .collect::<String>()
        ),
    )
    .unwrap();
    let baseline = (1..=20_000)
        .map(|line| format!("original {line:05}\n"))
        .collect::<String>();
    fs::write(cwd.join("large.txt"), &baseline).unwrap();
    fs::write(
        cwd.join("rename-old.txt"),
        (1..=50)
            .map(|line| format!("previous {line:02}\n"))
            .collect::<String>(),
    )
    .unwrap();
    baseline
}

fn write_review_changes(
    cwd: &Path,
    reopen_text: String,
    deep_context: String,
    context: String,
    baseline: String,
) {
    fs::write(cwd.join("replace.txt"), "after\nnew last").unwrap();
    fs::remove_file(cwd.join("gone.txt")).unwrap();
    fs::write(cwd.join("brand-new.txt"), "untracked").unwrap();
    fs::write(cwd.join("sub/deep/changed.rs"), "fn new() {}\n").unwrap();
    fs::write(
        cwd.join("reopen.txt"),
        reopen_text.replace("review row 20", "initial change"),
    )
    .unwrap();
    fs::write(
        cwd.join("deep-context.txt"),
        deep_context.replace("context line 27000", "deep context change"),
    )
    .unwrap();
    fs::write(
        cwd.join("sub/deep/context.txt"),
        context
            .replace("context row 0170", "first change")
            .replace("context row 0600", "second change"),
    )
    .unwrap();
    let rename = fs::read_to_string(cwd.join("rename-new.txt")).unwrap();
    fs::write(
        cwd.join("rename-new.txt"),
        format!("inserted\n{}", rename.replace("previous 25", "changed 25")),
    )
    .unwrap();
    fs::write(
        cwd.join("large.txt"),
        baseline.replace("original", "modified"),
    )
    .unwrap();
}
