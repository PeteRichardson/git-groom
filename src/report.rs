//! Prints what we found.

use std::thread;
use std::time::Duration;

use crate::git::{Git, Result};
use crate::merge::{Checker, Verdict};
use crate::plan::{Plan, has_lost_commits};
use crate::stash::Stash;
use crate::tags::Tags;
use crate::text::{count, cut, git_command};
use crate::upstream::Upstream;
use crate::worktree::Worktree;

const TRACKED_NOTES: [&str; 3] = [
    "This can be on purpose, so it is only a suggestion.",
    "The commands keep the files here, but git deletes them for other people when they pull.",
    "The files stay in the history. If one holds a secret, change the secret.",
];
const IGNORED: &str = "⚠️  These commands also delete ignored files:";
const GONE: &str = "its remote branch is gone";

/// Report on one branch. True if it is safe to delete.
pub fn branch(git: &Git, checker: &Checker, name: &str) -> Result<bool> {
    let reference = format!("refs/heads/{name}");
    if !git.ok(&["show-ref", "--quiet", "--verify", &reference]) {
        return Err(format!("no local branch {name}"));
    }
    if checker.base.protects(name) {
        println!(
            "{name} is a branch that others merge into. Use `git groom` without a branch name to check the others."
        );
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
            if Upstream::of(git, name)?.is_some_and(|upstream| upstream.gone) {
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

/// Report on everything that is left in the repository. `fetched` tells if we
/// have the newest state of origin.
pub fn repository(git: &Git, checker: &Checker, dead: &[String], fetched: bool) -> Result<()> {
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
    let mut stale = Vec::new();
    let mut updates = Vec::new();
    for name in &local {
        let upstream = Upstream::of(git, name)?;
        // Without a remote, the warning above already says it for all.
        let unpushed = if has_remote {
            not_pushed(git, &format!("refs/heads/{name}"))?
        } else {
            0
        };
        if checker.base.protects(name) {
            if unpushed > 0 {
                only_here.push(format!("{name}: {} not pushed", count(unpushed, "commit")));
            }
        } else {
            match checker.local(name)? {
                Verdict::Unmerged(note) => {
                    let commits = count(checker.unmerged(name)?.lines().count(), "commit");
                    let reference = format!("refs/heads/{name}");
                    let age = git.run(&["log", "-1", "--format=%cr", &reference])?;
                    let mut notes = Vec::from_iter(note);
                    if upstream.as_ref().is_some_and(|upstream| upstream.gone) {
                        notes.push(GONE.to_string());
                        let range = format!("{}..{name}", checker.base.reference);
                        look.push(git_command(&["log", &range]));
                    }
                    let note = if notes.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", notes.join("; "))
                    };
                    let last = format!("last commit {age}{note}");
                    if unpushed > 0 {
                        only_here.push(format!(
                            "{name}: {commits} not merged, {unpushed} not pushed, {last}"
                        ));
                    } else {
                        keep.push(format!("{name}: {commits} not merged, {last}"));
                    }
                }
                Verdict::Merged(how) => match plan.blocker(name) {
                    Some(reason) => keep.push(format!("{name}: merged, but {reason}")),
                    None => {
                        safe.push(format!("{name} ({how})"));
                        plan.delete_branch(name)?;
                        continue;
                    }
                },
            }
        }
        let Some(upstream) = upstream.filter(|upstream| upstream.behind > 0) else {
            continue;
        };
        let behind = count(upstream.behind, "commit");
        let remote = &upstream.name;
        if upstream.ahead > 0 {
            let ahead = count(upstream.ahead, "commit");
            stale.push(format!(
                "{name}: {ahead} ahead of {remote}, and {behind} behind it"
            ));
        } else {
            stale.push(format!("{name}: {behind} behind {remote}"));
            updates.extend(update(plan.tree_of(name), name, remote));
        }
    }
    if !fetched && !stale.is_empty() {
        stale.push("No fetch was done, so these numbers can be out of date.".to_string());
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
        let base = &checker.base.reference;
        if !stash.merged {
            only_here.push(line);
        } else if plan.drop_stash(stash.index) {
            safe.push(format!("{line} (its changes are on {base})"));
        } else {
            keep.push(format!(
                "{line}: its changes are on {base}, but git needs a worktree to drop it"
            ));
        }
    }

    let mut tags = if fetched {
        Tags::compare(git)?
    } else {
        Tags::default()
    };
    let mut push_tags = Vec::new();
    let mut delete_tags = Vec::new();
    let hidden = cut(&mut tags.only_here);
    for tag in &tags.only_here {
        let reference = format!("refs/tags/{tag}");
        let unpushed = match not_pushed(git, &reference)? {
            0 => String::new(),
            number => format!(", {} not pushed", count(number, "commit")),
        };
        only_here.push(format!("tag {tag}: not on origin{unpushed}"));
        push_tags.push(git_command(&["push", "origin", &reference]));
        delete_tags.push(git_command(&["tag", "-d", tag]));
    }
    only_here.extend(more(hidden, "tag"));
    let hidden = cut(&mut tags.different);
    tags.different.extend(more(hidden, "tag"));

    let mut tracked = tracked_but_ignored(git)?;
    let hidden = cut(&mut tracked);
    let untrack: Vec<String> = tracked
        .iter()
        .map(|file| git_command(&["rm", "--cached", "--", file]))
        .collect();
    if !tracked.is_empty() {
        tracked.extend(more(hidden, "file"));
        tracked.extend(TRACKED_NOTES.map(String::from));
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
    section("Not up to date with the remote:", &stale);
    section("Different on origin:", &tags.different);
    section("Tracked files that .gitignore matches:", &tracked);
    section("Look at these commits first:", &look);
    section("✅ Safe to delete:", &safe);
    section(IGNORED, &plan.ignored);
    section("To push these tags:", &push_tags);
    section("Or, to delete these tags:", &delete_tags);
    // Before the cleanup: it can check out a branch, and then `fetch` stops.
    section("To update:", &updates);
    let commands = plan.commands();
    if commands.is_empty() {
        println!("Nothing to clean up.");
    }
    section("To clean up:", &commands);
    // After the cleanup: it can delete the branch that gets this commit.
    if commands.is_empty() && !untrack.is_empty() {
        println!();
    }
    section(
        "To stop tracking these files (then make a commit):",
        &untrack,
    );
    Ok(())
}

/// The last line of a list that we cut.
fn more(hidden: usize, noun: &str) -> Option<String> {
    (hidden > 0).then(|| format!("and {}", count(hidden, &format!("more {noun}"))))
}

/// The command that moves a branch forward to its remote branch. Git refuses
/// it if that loses a commit.
fn update(tree: Option<&Worktree>, branch: &str, remote: &str) -> Option<String> {
    let Some(tree) = tree else {
        return Some(git_command(&["fetch", ".", &format!("{remote}:{branch}")]));
    };
    // In an unfinished operation, a merge can move a different commit.
    if tree.missing || tree.operation.is_some() {
        return None;
    }
    let path = tree.path.to_string_lossy();
    Some(git_command(&["-C", &path, "merge", "--ff-only", remote]))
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

/// The files of this worktree that git tracks, but a `.gitignore` matches.
fn tracked_but_ignored(git: &Git) -> Result<Vec<String>> {
    if !git.in_work_tree() {
        return Ok(Vec::new());
    }
    let text = git.run(&[
        "ls-files",
        "-z",
        "--cached",
        // A merge conflict has more than one version of a file.
        "--deduplicate",
        "--ignored",
        "--exclude-per-directory=.gitignore",
        // All files, also if we start in a subfolder. The names are relative
        // to it, so the commands work there.
        "--",
        ":/",
    ])?;
    let files = text.split('\0').filter(|file| !file.is_empty());
    Ok(files.map(String::from).collect())
}

/// The number of commits of a branch or tag that are on no remote branch.
fn not_pushed(git: &Git, reference: &str) -> Result<usize> {
    let number = git.run(&["rev-list", "--count", reference, "--not", "--remotes"])?;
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
