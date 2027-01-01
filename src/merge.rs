//! Decides whether the changes of a branch are on the base branch.

use std::fmt;
use std::process::Command;
use std::thread;

use crate::git::{Git, Result, output};

/// How the changes of a branch got onto the base branch.
pub enum How {
    /// The branch never had a commit of its own. Holds the age of the branch.
    Empty(String),
    Ancestor,
    Rebased,
    Squashed,
    PullRequest(String),
}

impl fmt::Display for How {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            How::Empty(age) => write!(f, "empty branch, made {age}"),
            How::Ancestor => write!(f, "every commit is there"),
            How::Rebased => write!(f, "same changes, new commit IDs"),
            How::Squashed => write!(f, "squashed into one commit"),
            How::PullRequest(number) => write!(f, "PR #{number} is merged"),
        }
    }
}

pub enum Verdict {
    Merged(How),
    /// Not merged, with a note when a PR went to a different branch.
    Unmerged(Option<String>),
}

/// The branch that others merge into.
pub struct Base {
    /// What we compare with, for example `origin/main`.
    pub reference: String,
    /// The name without the remote, for example `main`.
    pub name: String,
    /// The name of the default branch. It differs from `name` with `--into`.
    default: Option<String>,
}

impl Base {
    pub fn find(git: &Git, into: Option<&str>) -> Result<Base> {
        let default = default_branch(git);
        let reference = match into {
            Some(reference) if is_commit(git, reference) => reference.to_string(),
            Some(reference) => return Err(format!("no such branch: {reference}")),
            None => default
                .clone()
                .ok_or("no main branch with a commit; use --into")?,
        };
        Ok(Base {
            name: short(&reference),
            default: default.as_deref().map(short),
            reference,
        })
    }

    /// Whether a branch is one that others merge into, so is never offered.
    pub fn protects(&self, branch: &str) -> bool {
        branch == self.name || Some(branch) == self.default.as_deref()
    }
}

fn short(reference: &str) -> String {
    reference
        .strip_prefix("origin/")
        .unwrap_or(reference)
        .to_string()
}

fn is_commit(git: &Git, reference: &str) -> bool {
    let commit = format!("{reference}^{{commit}}");
    git.ok(&["rev-parse", "--quiet", "--verify", &commit])
}

fn default_branch(git: &Git) -> Option<String> {
    let head = git.run(&[
        "symbolic-ref",
        "--quiet",
        "--short",
        "refs/remotes/origin/HEAD",
    ]);
    let usual = ["origin/main", "origin/master", "main", "master"].map(String::from);
    head.into_iter()
        .chain(usual)
        .find(|reference| is_commit(git, reference))
}

struct PullRequest {
    branch: String,
    head: String,
    number: String,
    into: String,
    /// `OPEN`, `MERGED`, or `CLOSED` for a PR that was closed without a merge.
    state: String,
    /// Whether the head is in a different repository from the base.
    from_fork: bool,
}

/// What we ask `gh` for, in the order that `prs` reads it.
const FIELDS: [&str; 6] = [
    "headRefName",
    "headRefOid",
    "number",
    "baseRefName",
    "state",
    "isCrossRepository",
];

/// The open or the closed PRs, from `gh`. For `gh`, a merged PR is closed too.
/// Empty without `gh`, or if the remote is not on GitHub.
fn prs(state: &str, branch: Option<&str>) -> Vec<PullRequest> {
    let mut gh = Command::new("gh");
    gh.args(["pr", "list", "--state", state, "--limit", "1000"])
        .args(["--json", &FIELDS.join(",")])
        .args(["--jq", &format!(".[] | [.{}] | @tsv", FIELDS.join(", ."))]);
    if let Some(branch) = branch {
        gh.args(["--head", branch]);
    }
    let text = output(gh).unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split('\t').map(String::from);
            Some(PullRequest {
                branch: fields.next()?,
                head: fields.next()?,
                number: fields.next()?,
                into: fields.next()?,
                state: fields.next()?,
                from_fork: fields.next()? == "true",
            })
        })
        .collect()
}

pub struct Checker<'a> {
    git: &'a Git,
    pub base: Base,
    prs: Vec<PullRequest>,
}

impl<'a> Checker<'a> {
    /// `only` limits the search for closed PRs to one branch. An open PR can
    /// use that branch as its base, so we always need all of them.
    pub fn new(git: &'a Git, base: Base, only: Option<&str>) -> Self {
        let prs = thread::scope(|scope| {
            let open = scope.spawn(|| prs("open", None));
            let mut all = prs("closed", only);
            all.extend(open.join().unwrap_or_default());
            all
        });
        Checker { git, base, prs }
    }

    fn prs_in(&self, state: &str) -> impl Iterator<Item = &PullRequest> {
        self.prs.iter().filter(move |pr| pr.state == state)
    }

    /// The open PR that has this branch of origin as its head or its base.
    pub fn open_pr(&self, branch: &str) -> Option<&str> {
        self.prs_in("OPEN")
            .find(|pr| pr.into == branch || self.is_head(pr, branch))
            .map(|pr| pr.number.as_str())
    }

    /// Whether a PR is from this branch. The fork of another person can have a
    /// branch with the same name, but then we do not have its commits.
    fn is_head(&self, pr: &PullRequest, branch: &str) -> bool {
        pr.branch == branch && (!pr.from_fork || is_commit(self.git, &pr.head))
    }

    /// Check a local branch.
    pub fn local(&self, branch: &str) -> Result<Verdict> {
        let reference = format!("refs/heads/{branch}");
        let verdict = self.check(&reference, branch)?;
        if let Verdict::Merged(How::Ancestor) = verdict
            && let Some(age) = self.empty_since(branch)
        {
            return Ok(Verdict::Merged(How::Empty(age)));
        }
        Ok(verdict)
    }

    /// Check any commit. `branch` is the name to look for in the PRs.
    pub fn check(&self, commit: &str, branch: &str) -> Result<Verdict> {
        let git = self.git;
        let base = self.base.reference.as_str();
        if git.ok(&["merge-base", "--is-ancestor", commit, base]) {
            return Ok(Verdict::Merged(How::Ancestor));
        }
        // The same diffs, one commit at a time: a rebase merge. `git cherry`
        // ignores merge commits, so a branch that has one needs a later test.
        let range = format!("{base}..{commit}");
        let merges = git.run(&["rev-list", "--merges", "-n1", &range])?;
        if merges.is_empty() && !git.run(&["cherry", base, commit])?.contains('+') {
            return Ok(Verdict::Merged(How::Rebased));
        }
        // The whole branch as one diff: a squash merge.
        if let Ok(fork) = git.run(&["merge-base", base, commit]) {
            let squashed = git.loose_commit(&format!("{commit}^{{tree}}"), &fork)?;
            if git.run(&["cherry", base, &squashed])?.starts_with('-') {
                return Ok(Verdict::Merged(How::Squashed));
            }
        }
        // GitHub's record: a merged PR that had every commit of the branch.
        let mut note = None;
        for pr in self.prs_in("MERGED").filter(|pr| pr.branch == branch) {
            if !git.ok(&["merge-base", "--is-ancestor", commit, &pr.head]) {
                continue;
            }
            if pr.into == self.base.name {
                return Ok(Verdict::Merged(How::PullRequest(pr.number.clone())));
            }
            note = Some(format!(
                "PR #{} was merged into {}, not {}",
                pr.number, pr.into, self.base.name
            ));
        }
        let note = self
            .open_note(branch)
            .or(note)
            .or_else(|| self.closed_note(commit, branch));
        Ok(Verdict::Unmerged(note))
    }

    fn open_note(&self, branch: &str) -> Option<String> {
        self.prs_in("OPEN")
            .find(|pr| self.is_head(pr, branch))
            .map(|pr| format!("PR #{} is open", pr.number))
    }

    fn closed_note(&self, commit: &str, branch: &str) -> Option<String> {
        self.prs_in("CLOSED")
            .find(|pr| pr.branch == branch && self.shares_work(commit, &pr.head))
            .map(|pr| format!("PR #{} was closed, not merged", pr.number))
    }

    /// Whether two commits have a commit in common that is not on the base. If
    /// not, the PR was for an older branch with the same name.
    fn shares_work(&self, commit: &str, head: &str) -> bool {
        let base = &self.base.reference;
        self.git
            .run(&["merge-base", commit, head])
            .is_ok_and(|common| !self.git.ok(&["merge-base", "--is-ancestor", &common, base]))
    }

    /// The age of a branch that never had a commit of its own. The reflog says
    /// so: it has no entry except that the branch was made here.
    fn empty_since(&self, branch: &str) -> Option<String> {
        let reference = format!("refs/heads/{branch}");
        let log = self
            .git
            .run(&[
                "reflog",
                "--date=relative",
                "--format=%gd%x09%gs",
                &reference,
            ])
            .ok()?;
        let mut lines = log.lines();
        let (selector, action) = lines.next()?.split_once('\t')?;
        let source = action.strip_prefix("branch: Created from ")?;
        // A copy of a remote branch can have commits that are merged now.
        if lines.next().is_some() || source.ends_with(&format!("/{branch}")) {
            return None;
        }
        let (_, age) = selector.split_once("@{")?;
        Some(age.trim_end_matches('}').to_string())
    }

    /// Whether a branch tracks a remote branch that does not exist now.
    pub fn remote_is_gone(&self, branch: &str) -> Result<bool> {
        let reference = format!("refs/heads/{branch}");
        let format = "--format=%(upstream) %(upstream:track)";
        let upstream = self.git.run(&["for-each-ref", format, &reference])?;
        Ok(upstream.starts_with("refs/remotes/") && upstream.ends_with(" [gone]"))
    }

    /// The commits of a branch that have no equal on the base, one per line.
    pub fn unmerged(&self, branch: &str) -> Result<String> {
        self.git.run(&[
            "log",
            "--cherry-pick",
            "--right-only",
            "--no-show-signature",
            "--color=never",
            "--date=short",
            "--format=%h %ad  %s",
            &format!("{}...refs/heads/{branch}", self.base.reference),
        ])
    }
}
