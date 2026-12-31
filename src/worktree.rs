//! The worktrees of the repository, and what is in progress in each one.

use std::fs;
use std::path::{Path, PathBuf};

use crate::git::{Git, Result};
use crate::text::count;

/// How many ignored files we name for each worktree.
const MAX_IGNORED: usize = 5;

/// A git operation that somebody started and did not finish.
pub struct Operation {
    pub name: &'static str,
    /// The branch that it holds. Git shows the worktree as detached.
    pub branch: Option<String>,
}

pub struct Worktree {
    pub path: PathBuf,
    /// The commit that is checked out. Empty in a bare repository.
    pub head: String,
    /// The branch that is checked out, or `None` if HEAD is detached.
    pub branch: Option<String>,
    /// The first worktree. Git cannot remove it.
    pub main: bool,
    /// The folder does not exist.
    pub missing: bool,
    pub locked: bool,
    pub operation: Option<Operation>,
    /// The number of files that are not committed, or the error from git.
    pub files: Result<usize>,
}

impl Worktree {
    pub fn all(git: &Git) -> Result<Vec<Worktree>> {
        let text = git.run(&["worktree", "list", "--porcelain", "-z"])?;
        let entries = text.split("\0\0").filter(|entry| !entry.is_empty());
        Ok(entries
            .enumerate()
            .map(|(index, entry)| Worktree::parse(entry, index == 0))
            .collect())
    }

    fn parse(entry: &str, main: bool) -> Worktree {
        let value = |key: &str| {
            entry.split('\0').find_map(|line| {
                let (name, value) = line.split_once(' ').unwrap_or((line, ""));
                (name == key).then(|| value.to_string())
            })
        };
        let path = PathBuf::from(value("worktree").unwrap_or_default());
        let missing = !path.exists();
        let usable = !missing && value("bare").is_none();
        Worktree {
            head: value("HEAD").unwrap_or_default(),
            branch: value("branch").map(|b| b.trim_start_matches("refs/heads/").to_string()),
            main,
            missing,
            locked: value("locked").is_some(),
            operation: usable.then(|| operation(&path)).flatten(),
            files: if usable { changed_files(&path) } else { Ok(0) },
            path,
        }
    }

    /// The branch that this worktree needs, checked out or not.
    pub fn holds(&self) -> Option<&str> {
        let held = self.operation.as_ref().and_then(|op| op.branch.as_deref());
        held.or(self.branch.as_deref())
    }

    /// Why this worktree must stay as it is, if there is a reason.
    pub fn blocker(&self) -> Option<String> {
        if let Some(operation) = &self.operation {
            return Some(format!("a {} is not finished", operation.name));
        }
        if self.locked {
            return Some("it is locked".to_string());
        }
        self.changes()
    }

    /// The ignored files and folders, in words. `git worktree remove` deletes
    /// them and does not ask.
    pub fn ignored(&self) -> Result<Option<String>> {
        // The last option wins over a config that hides these files.
        let status = Git::at(&self.path).run(&[
            "status",
            "--porcelain",
            "--ignored",
            "--untracked-files=normal",
        ])?;
        let names = status.lines().filter_map(|line| line.strip_prefix("!! "));
        // Folders are usually build output, so a cut list shows the files first.
        let (folders, mut names): (Vec<_>, Vec<_>) = names.partition(|name| name.ends_with('/'));
        names.extend(folders);
        let hidden = names.len().saturating_sub(MAX_IGNORED);
        names.truncate(MAX_IGNORED);
        let mut text = names.join(", ");
        if hidden > 0 {
            text += &format!(", and {hidden} more");
        }
        Ok((!text.is_empty()).then_some(text))
    }

    /// What is not committed, in words.
    pub fn changes(&self) -> Option<String> {
        match &self.files {
            Ok(0) => None,
            Ok(files) => Some(format!("{} not committed", count(*files, "file"))),
            Err(_) => Some("git cannot read its status".to_string()),
        }
    }
}

fn changed_files(path: &Path) -> Result<usize> {
    // The option wins over a config that hides untracked files.
    let status = Git::at(path).run(&["status", "--porcelain", "--untracked-files=normal"])?;
    Ok(status.lines().count())
}

fn operation(path: &Path) -> Option<Operation> {
    let dir = Git::at(path)
        .run(&["rev-parse", "--absolute-git-dir"])
        .ok()?;
    let dir = Path::new(&dir);
    let read = |name: &str| {
        let text = fs::read_to_string(dir.join(name)).ok()?;
        Some(text.trim().trim_start_matches("refs/heads/").to_string())
    };
    let found = |name, branch| Some(Operation { name, branch });
    if dir.join("rebase-merge").exists() {
        found("rebase", read("rebase-merge/head-name"))
    } else if dir.join("rebase-apply/applying").exists() {
        found("git am", None)
    } else if dir.join("rebase-apply").exists() {
        found("rebase", read("rebase-apply/head-name"))
    } else if dir.join("MERGE_HEAD").exists() {
        found("merge", None)
    } else if dir.join("REVERT_HEAD").exists() {
        found("revert", None)
    } else if dir.join("CHERRY_PICK_HEAD").exists() || dir.join("sequencer/todo").exists() {
        found("cherry-pick", None)
    } else if dir.join("BISECT_LOG").exists() {
        found("bisect", read("BISECT_START"))
    } else {
        None
    }
}
