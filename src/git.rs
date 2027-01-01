//! Runs the `git` program.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub type Result<T> = std::result::Result<T, String>;

/// Git, as run from one folder.
pub struct Git {
    dir: Option<PathBuf>,
}

impl Git {
    /// Git in the current folder.
    pub fn here() -> Self {
        Git { dir: None }
    }

    /// Git in another worktree of the repository.
    pub fn at(dir: &Path) -> Self {
        Git {
            dir: Some(dir.to_path_buf()),
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new("git");
        if let Some(dir) = &self.dir {
            command.arg("-C").arg(dir);
            // These name the worktree we started in, and win over `-C`.
            for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
                command.env_remove(name);
            }
        }
        // Without this, `git status` can write to the index.
        command.env("GIT_OPTIONAL_LOCKS", "0");
        command.args(args).stdin(Stdio::null());
        command
    }

    /// The output of a git command, without the last newline.
    pub fn run(&self, args: &[&str]) -> Result<String> {
        output(self.command(args)).map_err(|error| format!("git {}: {error}", args[0]))
    }

    /// Whether a git command succeeds.
    pub fn ok(&self, args: &[&str]) -> bool {
        self.run(args).is_ok()
    }

    /// Whether we are in a folder with checked-out files. A bare repository has
    /// none, and some git commands stop there.
    pub fn in_work_tree(&self) -> bool {
        self.run(&["rev-parse", "--is-inside-work-tree"])
            .is_ok_and(|answer| answer == "true")
    }

    /// Update what we know about origin. Errors from git go to the terminal.
    pub fn fetch_origin(&self) -> bool {
        // With the config `fetch.pruneTags`, a prune deletes tags that are
        // only here. The option wins over it.
        self.command(&["fetch", "--quiet", "--prune", "--no-prune-tags", "origin"])
            .status()
            .is_ok_and(|status| status.success())
    }

    /// Whether a remote answers before the time limit.
    pub fn can_reach(&self, remote: &str, limit: Duration) -> bool {
        let child = self
            .command(&["ls-remote", "--quiet", remote, "HEAD"])
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else { return false };
        let start = Instant::now();
        while start.elapsed() < limit {
            match child.try_wait() {
                Ok(Some(status)) => return status.success(),
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(_) => break,
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        false
    }

    /// A commit with the files of `tree` and one parent. No branch gets it, so
    /// git removes it later. Name and dates are fixed: the same question
    /// always makes the same commit, and needs no git user.
    pub fn loose_commit(&self, tree: &str, parent: &str) -> Result<String> {
        let mut command = self.command(&["commit-tree", tree, "-p", parent, "-m", "git-groom"]);
        for role in ["AUTHOR", "COMMITTER"] {
            command.env(format!("GIT_{role}_NAME"), "git-groom");
            command.env(format!("GIT_{role}_EMAIL"), "git-groom@localhost");
            command.env(format!("GIT_{role}_DATE"), "2000-01-01T00:00:00Z");
        }
        output(command).map_err(|error| format!("git commit-tree: {error}"))
    }
}

/// Run a command and return what it prints, or its error text.
pub fn output(mut command: Command) -> Result<String> {
    let out = command.output().map_err(|error| error.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text.trim_end_matches('\n').to_string())
}
