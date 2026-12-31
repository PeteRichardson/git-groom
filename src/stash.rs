//! The stashes, and whether their changes are on the base branch.

use crate::git::{Git, Result};

pub struct Stash {
    /// Its position now. A drop renumbers every stash above it.
    pub index: usize,
    pub age: String,
    /// For example `WIP on topic: 1a2b3c4 subject`.
    pub subject: String,
    /// Whether all of its changes are on the base branch.
    pub merged: bool,
}

impl Stash {
    pub fn all(git: &Git, base: &str) -> Result<Vec<Stash>> {
        // `%gd` is not the position if `log.date` is set, so count.
        let list = git.run(&["stash", "list", "--format=%H%x09%cr%x09%gs"])?;
        let stashes = list.lines().enumerate().filter_map(|(index, line)| {
            let mut fields = line.splitn(3, '\t');
            let commit = fields.next()?;
            Some(Stash {
                index,
                age: fields.next()?.to_string(),
                subject: fields.next()?.to_string(),
                // If git cannot tell, keep it.
                merged: is_merged(git, commit, base).unwrap_or(false),
            })
        });
        Ok(stashes.collect())
    }

    /// The branch that was checked out, or `None` if HEAD was detached.
    pub fn branch(&self) -> Option<&str> {
        let (place, _) = self.subject.split_once(':')?;
        let branch = place
            .strip_prefix("WIP on ")
            .or(place.strip_prefix("On "))?;
        (branch != "(no branch)").then_some(branch)
    }
}

/// A stash is a commit of the changed files. Its parents are the commit it
/// started from, the staged files, and sometimes the untracked files.
fn is_merged(git: &Git, stash: &str, base: &str) -> Result<bool> {
    let tree = |commit: &str| git.run(&["rev-parse", &format!("{commit}^{{tree}}")]);
    let start = format!("{stash}^1");
    let files = tree(stash)?;
    let staged = tree(&format!("{stash}^2"))?;
    // Staged changes that differ from the changed files are a third version.
    // Only a person can tell if that version matters.
    if staged != files && staged != tree(&start)? {
        return Ok(false);
    }

    let paths = git.run(&["diff", "--name-only", "--no-renames", "-z", &start, stash])?;
    if !same_on_base(git, stash, base, &paths)? {
        let commit = git.loose_commit(&files, &start)?;
        let cherry = git.run(&["cherry", base, &commit, &start])?;
        if !cherry.starts_with('-') {
            return Ok(false);
        }
    }

    let untracked = format!("{stash}^3");
    if !git.ok(&["rev-parse", "--quiet", "--verify", &untracked]) {
        return Ok(true);
    }
    let paths = git.run(&[
        "ls-tree",
        "-r",
        "-z",
        "--name-only",
        "--full-tree",
        &untracked,
    ])?;
    same_on_base(git, &untracked, base, &paths)
}

/// Whether every path is the same in `commit` and on the base.
fn same_on_base(git: &Git, commit: &str, base: &str, paths: &str) -> Result<bool> {
    let paths: Vec<&str> = paths.split('\0').filter(|path| !path.is_empty()).collect();
    if paths.is_empty() {
        return Ok(true);
    }
    // The paths start at the top folder, but git reads them from this one.
    let top = git.run(&["rev-parse", "--show-toplevel"])?;
    let mut args = vec![
        "--literal-pathspecs",
        "diff",
        "--name-only",
        base,
        commit,
        "--",
    ];
    args.extend(paths);
    Ok(Git::at(top.as_ref()).run(&args)?.is_empty())
}
