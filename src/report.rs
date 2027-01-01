//! Prints what we found.

use std::thread;
use std::time::Duration;

use crate::git::{Git, Result};
use crate::merge::{Checker, Verdict};
use crate::plan::{Plan, has_lost_commits};
use crate::stash::Stash;
use crate::text::{count, quote};
use crate::worktree::Worktree;

const IGNORED: &str = "⚠️  These commands also delete ignored files:";
const GONE: &str = "its remote branch is gone";

/// Report on one branch. True if it is safe to delete.
pub fn branch(git: &Git, checker: &Checker, name: &str) -> Result<bool> {
    let reference = format!("refs/heads/{name}");
    if !git.ok(&["show-ref", "--quiet", "--verify", &reference]) {
        return Err(format!("no local branch {name}"));
    }
    if checker.base.protects(name) {
        println!("{name} is a branch that others merge into. Use -a to check the others.");
        return Ok(false);
    }
    let base = &checker.base.reference;
    let how = match checker.local(name)? {
        Verdict::Merged(how) => how,
        Verdict::Unmerged(note) => {
            println!("❌ {name}: these commits are not on {base}:");
            for commit in checker.unmerged(name)?.lines() {
                println!("    {commit}");
            }
            if let Some(note) = note {
                println!("   Note: {note}.");
            }
            if checker.remote_is_gone(name)? {
                println!("   Note: {GONE}.");
            }
            return Ok(false);
        }
    };
    println!("✅ {name}: all changes are on {base} ({how}).");
    let trees = Worktree::all(git)?;
    let mut plan = Plan::new(git, checker, &trees)?;
    if let Some(reason) = plan.blocker(name) {
        println!("⚠️  But keep it for now: {reason}.");
        return Ok(false);
    }
    plan.delete_branch(name)?;
    section("Keep:", &plan.kept);
    section(IGNORED, &plan.ignored);
    section("To delete it:", &plan.commands());
    Ok(true)
}

/// Report on everything that is left in the repository.
pub fn repository(git: &Git, checker: &Checker, dead: &[String]) -> Result<()> {
    let trees = Worktree::all(git)?;
    let mut plan = Plan::new(git, checker, &trees)?;
    let mut unfinished = Vec::new();
    let mut only_here = Vec::new();
    let mut safe = Vec::new();
    let mut keep = Vec::new();
    let mut look = Vec::new();

    for tree in &trees {
        let path = tree.path.display();
        if let Some(operation) = &tree.operation {
            let branch = tree.holds().map(|b| format!(" of {b}")).unwrap_or_default();
            unfinished.push(format!("{}{branch} in {path}", operation.name));
        }
        if let Some(changes) = tree.changes() {
            only_here.push(format!("{path}: {changes}"));
        }
        let lost = has_lost_commits(git, checker, tree)?;
        if lost {
            let head = git.run(&["log", "-1", "--format=%h %s", &tree.head])?;
            only_here.push(format!("{path}: commits that are on no branch ({head})"));
        }
        if tree.missing && !tree.locked {
            if plan.can_prune {
                safe.push(format!("worktree {path} (its folder is missing)"));
                plan.leave_worktree(tree)?;
            } else {
                keep.push(format!("worktree {path}: its folder is missing"));
            }
        } else if tree.holds().is_none() && !tree.main && !lost {
            match tree.blocker() {
                Some(reason) => keep.push(format!("worktree {path}: {reason}")),
                None => {
                    safe.push(format!("worktree {path} (no branch, no changes)"));
                    plan.leave_worktree(tree)?;
                }
            }
        }
    }

    let has_remote = !git.run(&["remote"])?.is_empty();
    if !has_remote {
        only_here.push("every commit: this repository has no remote".to_string());
    }
    let local = names(git, "refs/heads", 2)?;
    for name in &local {
        // Without a remote, the warning above already says it for all.
        let unpushed = if has_remote {
            not_pushed(git, name)?
        } else {
            0
        };
        if checker.base.protects(name) {
            if unpushed > 0 {
                only_here.push(format!("{name}: {} not pushed", count(unpushed, "commit")));
            }
            continue;
        }
        match checker.local(name)? {
            Verdict::Unmerged(note) => {
                let commits = count(checker.unmerged(name)?.lines().count(), "commit");
                let reference = format!("refs/heads/{name}");
                let age = git.run(&["log", "-1", "--format=%cr", &reference])?;
                let mut notes = Vec::from_iter(note);
                if checker.remote_is_gone(name)? {
                    notes.push(GONE.to_string());
                    let range = format!("{}..{name}", checker.base.reference);
                    look.push(format!("git log {}", quote(&range)));
                }
                let note = if notes.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", notes.join("; "))
                };
                if unpushed > 0 {
                    only_here.push(format!(
                        "{name}: {commits} not merged, {unpushed} not pushed, last commit {age}{note}"
                    ));
                } else {
                    keep.push(format!(
                        "{name}: {commits} not merged, last commit {age}{note}"
                    ));
                }
            }
            Verdict::Merged(how) => match plan.blocker(name) {
                Some(reason) => keep.push(format!("{name}: merged, but {reason}")),
                None => {
                    safe.push(format!("{name} ({how})"));
                    plan.delete_branch(name)?;
                }
            },
        }
    }

    for name in names(git, "refs/remotes/origin", 3)? {
        if name == "HEAD" || checker.base.protects(&name) || local.contains(&name) {
            continue;
        }
        let reference = format!("refs/remotes/origin/{name}");
        if let Verdict::Merged(how) = checker.check(&reference, &name)?
            && plan.delete_remote_branch(&name)
        {
            safe.push(format!("origin/{name}, no local branch ({how})"));
        }
    }

    // The highest number first: a drop renumbers the stashes above it.
    for stash in Stash::all(git, &checker.base.reference)?.iter().rev() {
        let gone = stash
            .branch()
            .is_some_and(|branch| !local.iter().any(|name| name == branch));
        let gone = if gone { ", its branch is gone" } else { "" };
        let line = format!(
            "stash {}: {}, {}{gone}",
            stash.index, stash.subject, stash.age
        );
        if stash.merged {
            safe.push(format!(
                "{line} (its changes are on {})",
                checker.base.reference
            ));
            plan.drop_stash(stash.index);
        } else {
            only_here.push(line);
        }
    }

    let dead: Vec<String> = dead
        .iter()
        .map(|name| format!("{name}: the network, your access, or a repository that is gone"))
        .collect();
    section("⚠️  Not finished:", &unfinished);
    section("⚠️  Only on this computer:", &only_here);
    section("⚠️  Cannot reach these remotes:", &dead);
    keep.append(&mut plan.kept);
    section("Keep:", &keep);
    section("Look at these commits first:", &look);
    section("✅ Safe to delete:", &safe);
    section(IGNORED, &plan.ignored);
    let commands = plan.commands();
    if commands.is_empty() {
        println!("Nothing to clean up.");
    }
    section("To clean up:", &commands);
    Ok(())
}

/// The remotes that do not answer. Origin is not here: we fetch from it.
pub fn unreachable(git: &Git, remotes: &str) -> Vec<String> {
    let limit = Duration::from_secs(10);
    thread::scope(|scope| {
        let checks: Vec<_> = remotes
            .lines()
            .filter(|remote| *remote != "origin")
            .map(|remote| (remote, scope.spawn(move || git.can_reach(remote, limit))))
            .collect();
        checks
            .into_iter()
            .filter_map(|(remote, check)| {
                let reached = check.join().unwrap_or(false);
                (!reached).then(|| remote.to_string())
            })
            .collect()
    })
}

fn names(git: &Git, prefix: &str, strip: usize) -> Result<Vec<String>> {
    let format = format!("--format=%(refname:lstrip={strip})");
    let text = git.run(&["for-each-ref", &format, prefix])?;
    Ok(text.lines().map(String::from).collect())
}

/// The number of commits of a branch that are on no remote.
fn not_pushed(git: &Git, branch: &str) -> Result<usize> {
    let reference = format!("refs/heads/{branch}");
    let number = git.run(&["rev-list", "--count", &reference, "--not", "--remotes"])?;
    number
        .parse()
        .map_err(|_| format!("git rev-list: {number}"))
}

/// Print a title and its lines, or nothing if there are no lines.
fn section(title: &str, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    println!("{title}");
    for line in lines {
        println!("  {line}");
    }
    println!();
}
