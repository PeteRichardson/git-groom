//! `git groom`: say what is left in a repository, and what is safe to delete.

mod git;
mod merge;
mod plan;
mod report;
mod stash;
mod tags;
mod text;
mod upstream;
mod worktree;

use std::process::ExitCode;

use clap::Parser;

use git::{Git, Result};
use merge::{Base, Checker};

/// Say what is left in a git repository, and what is safe to delete.
///
/// It prints the commands for the cleanup, but never runs them.
///
/// Exit status for one branch: 0 safe to delete, 1 not safe, 2 error.
#[derive(Parser)]
#[command(name = "git-groom", bin_name = "git groom", version)]
struct Options {
    /// The branch to check [default: the current branch]
    branch: Option<String>,

    /// Check the full repository, and suggest a cleanup
    #[arg(short, long, conflicts_with = "branch")]
    all: bool,

    /// Compare with this branch, not with origin's default branch
    #[arg(short, long, value_name = "BRANCH")]
    into: Option<String>,

    /// Do not contact the remotes with git first
    #[arg(short, long)]
    no_fetch: bool,
}

fn main() -> ExitCode {
    match run(&Options::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => {
            eprintln!("git groom: {error}");
            ExitCode::from(2)
        }
    }
}

fn run(options: &Options) -> Result<bool> {
    let git = Git::here();
    if !git.ok(&["rev-parse", "--git-dir"]) {
        return Err("not in a git repository".to_string());
    }
    let remotes = git.run(&["remote"])?;
    let mut dead = Vec::new();
    let has_origin = remotes.lines().any(|remote| remote == "origin");
    let fetched = !options.no_fetch && has_origin && git.fetch_origin();
    if !options.no_fetch && has_origin && !fetched {
        eprintln!("warning: fetch failed; the result can be out of date");
        dead.push("origin".to_string());
    }
    let base = Base::find(&git, options.into.as_deref())?;

    if options.all {
        if !options.no_fetch {
            dead.extend(report::unreachable(&git, &remotes));
        }
        report::repository(&git, &Checker::new(&git, base, None), &dead, fetched)?;
        return Ok(true);
    }
    let branch = match &options.branch {
        Some(branch) => branch.clone(),
        None => git
            .run(&["symbolic-ref", "--quiet", "--short", "HEAD"])
            .map_err(|_| "no branch is checked out; name one")?,
    };
    report::branch(&git, &Checker::new(&git, base, Some(&branch)), &branch)
}
