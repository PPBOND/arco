mod layout;
mod markdown;
mod preview;
mod refresh;
mod reviews;
mod source;

use super::*;
use arco_proto::rpc::{FilePreviewContent, WorkspaceFileResult};

fn trace_fixture() -> Conversation {
    let mut app = Conversation::default();
    app.product.connected = true;
    app.workspace.cwd = "C:/repo/sub".into();
    app.workspace.status = json!({"root":"C:/repo","isRepo":true});
    app.read_file("file.rs".into());
    let mut preview = file(
        "file.rs",
        FilePreviewContent::Text {
            text: "first row\nsecond row\nthird row\n".into(),
            language: Some("rust".into()),
            truncated: false,
        },
    );
    preview["resolvedPath"] = json!("C:/repo/sub/file.rs");
    preview["review"] = json!({"snapshot":"file","lastLine":3,"notes":[]});
    app.receive_reply(app.product.next, preview);
    app
}
fn trace_result() -> Value {
    json!({"path":"sub/file.rs","snapshot":"head","fileSnapshot":"file","lineCount":3,
            "ranges":[{"startLine":1,"lineCount":3,"commit":"abcdef0123456789abcdef0123456789abcdef01","sourceLine":100,"sourcePath":"old/name.rs"}],"commits":[]})
}

fn file(path: &str, content: FilePreviewContent) -> Value {
    json!(WorkspaceFileResult {
        path: path.into(),
        resolved_path: format!("C:/{path}"),
        size_bytes: 8,
        content,
        review: None
    })
}
fn text(path: &str) -> Value {
    file(
        path,
        FilePreviewContent::Text {
            text: "source".into(),
            language: Some("rust".into()),
            truncated: false,
        },
    )
}
fn last_key(app: &Conversation) -> &str {
    match &app.product.pending[&app.product.next] {
        Pending::Data(key, ..) => key,
        _ => panic!("workspace data request"),
    }
}

fn log_page(snapshot: &str, start: usize, end: usize) -> Value {
    json!({"snapshot":snapshot,"start":start,"commits":(start..end).map(|n|json!({"id":format!("{snapshot}-{n}")})).collect::<Vec<_>>(),"graph":[],"loaded":end,"complete":false,"truncated":false})
}
