//! A folder of its own for a child that edits while others do. It is a worktree of the repository
//! that its parent works in, and by default it has what is not committed there.
use super::super::child_access::Caller;
use super::super::{Core, Path, Result, bad_request, internal};
use crate::{access::Access, files, workspace};
use arco_agent_api::{AgentError, children::WORKTREE};
use arco_proto::rpc::ErrorCode;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::BTreeMap, fs, path::PathBuf, sync::LazyLock};

/// Stands in the folder of a worktree until it is complete.
const UNFINISHED: &str = ".unfinished";
/// Names in one answer.
const NAMED: usize = 20;

/// This run of Arco. Only one at a time has the folder with the worktrees.
static RUN: LazyLock<String> =
    LazyLock::new(|| crate::home::secret(8).unwrap_or_else(|_| "unknown".into()));

#[derive(Deserialize, Serialize)]
struct Unfinished {
    run: String,
    /// The checkout beside which it is made.
    beside: PathBuf,
}

/// The folder that Arco made for a child.
#[derive(Clone)]
pub(in crate::sessions) struct ChildFolder {
    /// Where the child starts: as deep in the worktree as its parent is in its own checkout.
    pub cwd: String,
    root: PathBuf,
    beside: PathBuf,
}

impl ChildFolder {
    /// Whether a child that was asked for with this folder may start in `cwd`.
    pub(in crate::sessions) fn is(&self, cwd: &Path) -> bool {
        Path::new(&self.cwd) == cwd
    }

    /// Takes the folder away again because the child did not start, unless it may have.
    pub(in crate::sessions) async fn give_up(self, error: &AgentError) {
        if error.code != ErrorCode::DeliveryUnknown {
            workspace::discard_worktree(&self.beside, &self.root).await;
        }
    }
}

/// What a call asks for. `None` for the folder of the parent.
fn with_changes(choice: Option<String>) -> Result<Option<bool>> {
    Ok(match choice.as_deref() {
        None | Some("none" | "default") => None,
        Some("changes") => Some(true),
        Some("clean") => Some(false),
        Some(other) => {
            return Err(bad_request(format!(
                "worktree is one of none, changes and clean, not {other}"
            )));
        }
    })
}

impl Core {
    /// Makes the folder that the choices for a child ask for, and takes that choice out of them.
    pub(in crate::sessions) async fn child_folder(
        &self,
        caller: &Caller,
        beside: Option<&str>,
        choices: &mut BTreeMap<String, String>,
    ) -> Result<Option<ChildFolder>> {
        let Some(changes) = with_changes(choices.remove(WORKTREE))? else {
            return Ok(None);
        };
        if caller.access() == Access::Read {
            return Err(bad_request(
                "This conversation may only read and plan, so Arco makes no worktree for it",
            ));
        }
        let beside = beside.ok_or_else(|| bad_request("The parent has no project"))?;
        let beside = files::directory(Path::new(beside))?;
        self.clear_unfinished_worktrees().await;
        let repo = workspace::Repository::discover(&beside)
            .await?
            .ok_or_else(|| {
                bad_request("This project is not in a Git repository, so a child cannot have a worktree of it. Leave worktree out")
            })?;
        let head = repo.commit_of(None).await?;
        let uncommitted = if changes {
            repo.uncommitted(&head).await?
        } else {
            workspace::Uncommitted::default()
        };
        let mut marker = None;
        let made = workspace::create_worktree(&beside, Some(&head), || {
            let slot = self.home.create_worktree_slot()?;
            let mark = slot.join(UNFINISHED);
            let unfinished = Unfinished {
                run: RUN.clone(),
                beside: beside.clone(),
            };
            fs::write(&mark, json!(unfinished).to_string()).map_err(internal)?;
            marker = Some(mark);
            Ok(slot)
        })
        .await?;
        let root = PathBuf::from(&made.path);
        let folder = async {
            uncommitted.put_into(&root).await?;
            // A folder without anything that Git knows is not there.
            let inside = beside.strip_prefix(repo.root()).unwrap_or(Path::new(""));
            let cwd = files::directory(&root.join(inside)).or_else(|_| files::directory(&root))?;
            if let Some(marker) = marker {
                fs::remove_file(marker).map_err(internal)?;
            }
            Ok(cwd.to_string_lossy().into_owned())
        };
        let cwd = match folder.await {
            Ok(cwd) => cwd,
            Err(error) => {
                workspace::discard_worktree(&beside, &root).await;
                return Err(error);
            }
        };
        if let Some(start) = &caller.start {
            start.say("worktree", describe(&made, &uncommitted, changes));
        }
        Ok(Some(ChildFolder { cwd, root, beside }))
    }

    /// Takes away what Arco was making when it ended. Nobody has worked there.
    pub(crate) async fn clear_unfinished_worktrees(&self) {
        let root = self.home.root().join("worktrees");
        let find = tokio::task::spawn_blocking(move || {
            let slots = fs::read_dir(root).into_iter().flatten().flatten();
            let unfinished = slots.filter_map(|slot| {
                let mark = fs::read_to_string(slot.path().join(UNFINISHED)).ok()?;
                let mark: Unfinished = serde_json::from_str(&mark).ok()?;
                (mark.run != *RUN).then(|| (slot.path(), mark.beside))
            });
            unfinished.collect::<Vec<_>>()
        });
        for (slot, beside) in find.await.unwrap_or_default() {
            let made = fs::read_dir(&slot).into_iter().flatten().flatten();
            let made = made.map(|entry| entry.path()).find(|path| path.is_dir());
            let made = made.unwrap_or_else(|| slot.join("repository"));
            workspace::discard_worktree(&beside, &made).await;
            self.home.log(&format!(
                "Removed the unfinished worktree {}",
                slot.display()
            ));
        }
    }
}

fn describe(
    made: &arco_proto::rpc::CreateWorktreeResult,
    taken: &workspace::Uncommitted,
    changes: bool,
) -> serde_json::Value {
    let mut about = json!({
        "path": made.path,
        "commit": made.head,
        "uncommitted_files": taken.files,
    });
    let mut notes = Vec::new();
    if taken.files > 0 {
        notes.push("What is not committed here is staged there, so `git diff` there shows only what the child changes.");
    } else if !changes {
        notes.push("What is not committed here is not there.");
    }
    if !taken.submodules.is_empty() {
        about["empty_submodules"] = json!(taken.submodules);
        notes.push("Submodules are empty there, and changes inside them were not taken along.");
    }
    if !taken.left_out.is_empty() {
        let names: Vec<_> = taken.left_out.iter().take(NAMED).collect();
        about["left_out"] = json!(names);
        if taken.left_out.len() > NAMED {
            about["left_out_more"] = (taken.left_out.len() - NAMED).into();
        }
        notes.push("Files that are too large or cannot be read, and repositories inside this one, were left out.");
    }
    notes.push("Arco does not bring the changes back.");
    about["note"] = notes.join(" ").into();
    about
}
