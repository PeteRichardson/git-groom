//! The commands that we suggest. We never run them.

use std::path::Path;

use crate::git::{Git, Result};
use crate::merge::{Checker, Verdict};
use crate::text::{git_command, quote};
use crate::worktree::Worktree;

pub struct Plan<'a> {
    git: &'a Git,
    checker: &'a Checker<'a>,
    trees: &'a [Worktree],
    /// Whether `git worktree prune` loses no commits. It forgets every
    /// missing worktree at the same time.
    pub can_prune: bool,
    prune: bool,
    /// Whether we are in a worktree that goes away.
    go_to_main: bool,
    /// The ignored files that go away with each worktree.
    pub ignored: Vec<String>,
    /// The merged remote branches that must stay, and why.
    pub kept: Vec<String>,
    commands: Vec<String>,
}

impl<'a> Plan<'a> {
    pub fn new(git: &'a Git, checker: &'a Checker, trees: &'a [Worktree]) -> Result<Self> {
        let mut can_prune = true;
        for tree in trees.iter().filter(|tree| tree.missing) {
            can_prune &= !has_lost_commits(git, checker, tree)?;
        }
        Ok(Plan {
            git,
            checker,
            trees,
            can_prune,
            prune: false,
            go_to_main: false,
            ignored: Vec::new(),
            kept: Vec::new(),
            commands: Vec::new(),
        })
    }

    /// The worktree that needs a branch.
    pub fn tree_of(&self, branch: &str) -> Option<&'a Worktree> {
        self.trees.iter().find(|tree| tree.holds() == Some(branch))
    }

    /// Why a merged branch must stay, if there is a reason.
    pub fn blocker(&self, branch: &str) -> Option<String> {
        let tree = self.tree_of(branch)?;
        if tree.missing && !tree.locked && !self.can_prune {
            return Some("another missing worktree has commits that prune would lose".into());
        }
        let reason = tree.blocker()?;
        Some(format!("{reason} (worktree {})", tree.path.display()))
    }

    /// Delete a merged local branch, and its remote branch if that is merged.
    pub fn delete_branch(&mut self, branch: &str) -> Result<()> {
        if let Some(tree) = self.tree_of(branch) {
            self.leave_worktree(tree)?;
        }
        self.add(&["branch", "-D", branch]);
        let remote = format!("refs/remotes/origin/{branch}");
        if self.git.ok(&["show-ref", "--quiet", "--verify", &remote])
            && let Verdict::Merged(_) = self.checker.check(&remote, branch)?
        {
            self.delete_remote_branch(branch);
        }
        Ok(())
    }

    /// Delete a merged remote branch. False if it stays: GitHub can close an
    /// open PR when its head or its base goes away.
    pub fn delete_remote_branch(&mut self, branch: &str) -> bool {
        if let Some(number) = self.checker.open_pr(branch) {
            self.kept
                .push(format!("origin/{branch}: PR #{number} is open and uses it"));
            return false;
        }
        self.add(&["push", "origin", "--delete", branch]);
        true
    }

    /// Drop a stash. False if the command would run in a bare repository,
    /// where git refuses it.
    pub fn drop_stash(&mut self, index: usize) -> bool {
        let ends_in_bare = self.go_to_main && self.trees[0].head.is_empty();
        if ends_in_bare || !self.git.in_work_tree() {
            return false;
        }
        self.add(&["stash", "drop", &index.to_string()]);
        true
    }

    /// Remove a worktree, or switch the main one to the base branch.
    pub fn leave_worktree(&mut self, tree: &Worktree) -> Result<()> {
        let path = tree.path.to_string_lossy();
        if tree.missing {
            self.prune = true;
        } else if tree.main {
            let base = &self.checker.base;
            // Git refuses to check out one branch in two worktrees.
            if self.tree_of(&base.name).is_some() {
                self.add(&["-C", &path, "switch", "--detach", &base.reference]);
            } else {
                self.add(&["-C", &path, "switch", &base.name]);
            }
        } else {
            self.go_to_main |= is_inside(&tree.path);
            if let Some(ignored) = tree.ignored()? {
                self.ignored.push(format!("{path}: {ignored}"));
            }
            self.add(&["worktree", "remove", &path]);
        }
        Ok(())
    }

    fn add(&mut self, args: &[&str]) {
        self.commands.push(git_command(args));
    }

    /// The commands, in an order that works.
    pub fn commands(self) -> Vec<String> {
        let mut commands = Vec::new();
        if self.go_to_main {
            // The next commands need a folder that still exists.
            let main = self.trees[0].path.to_string_lossy();
            commands.push(format!("cd {}", quote(&main)));
        }
        if self.prune {
            commands.push("git worktree prune".to_string());
        }
        commands.extend(self.commands);
        commands
    }
}

fn is_inside(folder: &Path) -> bool {
    std::env::current_dir().is_ok_and(|here| here.starts_with(folder))
}

/// Whether only this worktree knows its commits, and they are not merged.
pub fn has_lost_commits(git: &Git, checker: &Checker, tree: &Worktree) -> Result<bool> {
    if tree.holds().is_some() || tree.head.is_empty() {
        return Ok(false);
    }
    let refs = git.run(&[
        "for-each-ref",
        "--count=1",
        "--contains",
        &tree.head,
        "refs/heads",
        "refs/remotes",
        "refs/tags",
    ])?;
    Ok(refs.is_empty() && matches!(checker.check(&tree.head, "")?, Verdict::Unmerged(_)))
}
