//! Runs the real program in throwaway repositories.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

const IGNORED: &str = "These commands also delete ignored files:";
const TRACKED: &str = "Tracked files that .gitignore matches:";
const UNTRACK: &str = "To stop tracking these files (then make a commit):";
const BEHIND: &str = "Not up to date with the remote:";

/// A clone in `work`, with `main` pushed to the bare repository `origin.git`.
struct Repo {
    _temp: TempDir,
    root: PathBuf,
}

struct Answer {
    text: String,
    errors: String,
    status: i32,
}

impl Answer {
    #[track_caller]
    fn has(&self, part: &str) -> &Self {
        assert!(self.text.contains(part), "no {part:?} in:\n{}", self.text);
        self
    }

    #[track_caller]
    fn lacks(&self, part: &str) -> &Self {
        assert!(!self.text.contains(part), "{part:?} in:\n{}", self.text);
        self
    }

    /// The lines under a title.
    fn section(&self, title: &str) -> Vec<&str> {
        let lines = self.text.lines().skip_while(|line| !line.contains(title));
        lines
            .skip(1)
            .take_while(|line| !line.is_empty())
            .map(str::trim)
            .collect()
    }
}

impl Repo {
    fn new() -> Repo {
        let temp = TempDir::new().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let repo = Repo { _temp: temp, root };
        fs::create_dir(repo.root.join("bin")).unwrap();
        repo.gh("exit 1");
        repo.git_in(&repo.root, "init -q --bare -b main origin.git");
        repo.git_in(&repo.root, "clone -q origin.git work");
        repo.git("switch -qc main");
        repo.commit("base", "base");
        repo.git("push -qu origin main");
        repo.git("remote set-head origin main");
        repo
    }

    /// Make a fake `gh` from a line of shell.
    fn gh(&self, script: &str) {
        let path = self.root.join("bin/gh");
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Make a fake `gh` that knows these PRs: state, branch, last commit,
    /// number, base. It obeys `--state` and `--head`, as the real one does.
    fn prs(&self, prs: &[(&str, &str, &str, u32, &str)]) {
        let lines = prs.iter().map(|(state, branch, head, number, base)| {
            format!("{branch}\t{head}\t{number}\t{base}\t{state}\tfalse\n")
        });
        fs::write(self.root.join("prs"), lines.collect::<String>()).unwrap();
        self.gh(&format!(
            r#"while [ $# -gt 0 ]; do
                case $1 in --state) state=$2 ;; --head) head=$2 ;; esac
                shift
            done
            awk -F '\t' -v state="$state" -v head="$head" '
                (head == "" || head == $1) &&
                (tolower($5) == state || state == "closed" && $5 == "MERGED")
            ' '{}'"#,
            self.root.join("prs").display()
        ));
    }

    /// Change the PRs of the fake `gh` into PRs from a fork.
    fn move_prs_to_a_fork(&self) {
        let path = self.root.join("prs");
        let prs = fs::read_to_string(&path).unwrap();
        fs::write(path, prs.replace("false", "true")).unwrap();
    }

    fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    fn command(&self, program: &str, dir: &Path) -> Command {
        let mut command = Command::new(program);
        let path = std::env::var("PATH").unwrap();
        command
            .current_dir(dir)
            .env(
                "PATH",
                format!("{}:{path}", self.root.join("bin").display()),
            )
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null");
        for role in ["AUTHOR", "COMMITTER"] {
            command.env(format!("GIT_{role}_NAME"), "Test");
            command.env(format!("GIT_{role}_EMAIL"), "test@localhost");
        }
        command
    }

    fn try_git(&self, dir: &Path, args: &str) -> Output {
        let args = args.split(' ');
        self.command("git", dir).args(args).output().unwrap()
    }

    #[track_caller]
    fn git_in(&self, dir: &Path, args: &str) -> String {
        let out = self.try_git(dir, args);
        let errors = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "git {args}: {errors}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[track_caller]
    fn git(&self, args: &str) -> String {
        self.git_in(&self.work(), args)
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.work().join(file), text).unwrap();
    }

    /// Commit a new line in a file, with that line as the subject.
    #[track_caller]
    fn commit(&self, file: &str, line: &str) {
        let old = fs::read_to_string(self.work().join(file)).unwrap_or_default();
        self.write(file, &format!("{old}{line}\n"));
        self.git("add .");
        self.git(&format!("commit -qm {line}"));
    }

    /// Make a branch with two commits, and go back to main.
    fn branch(&self, name: &str) {
        self.git(&format!("switch -qc {name} main"));
        self.commit(name, "one");
        self.commit(name, "two");
        self.git("switch -q main");
    }

    /// Put a branch on main as GitHub's "rebase and merge" does.
    fn rebase_merge(&self, name: &str) {
        self.commit("other", &format!("before-{name}"));
        self.git(&format!("cherry-pick {name}~1 {name}"));
        self.git("push -q");
    }

    fn groom_in(&self, dir: &Path, args: &str) -> Answer {
        let out = self
            .command(env!("CARGO_BIN_EXE_git-groom"), dir)
            .args(args.split_whitespace())
            .output()
            .unwrap();
        Answer {
            text: String::from_utf8(out.stdout).unwrap(),
            errors: String::from_utf8(out.stderr).unwrap(),
            status: out.status.code().unwrap(),
        }
    }

    fn groom(&self, args: &str) -> Answer {
        self.groom_in(&self.work(), args)
    }

    /// Run the commands that the program suggests, as a user would.
    #[track_caller]
    fn clean_up(&self, dir: &Path, answer: &Answer) {
        let mut commands = answer.section("To clean up:");
        commands.extend(answer.section("To delete it:"));
        assert!(!commands.is_empty(), "no commands in:\n{}", answer.text);
        self.run(dir, &commands);
    }

    #[track_caller]
    fn run(&self, dir: &Path, commands: &[&str]) {
        let script = format!("set -e\n{}", commands.join("\n"));
        let out = self
            .command("sh", dir)
            .args(["-c", &script])
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{script}\n{errors}");
    }
}

// One branch

#[test]
fn a_rebase_merged_branch_is_safe() {
    let repo = Repo::new();
    repo.branch("topic");
    repo.rebase_merge("topic");
    let answer = repo.groom("topic");
    assert_eq!(answer.status, 0);
    answer.has("✅ topic: all changes are on origin/main (same changes, new commit IDs)");
    assert_eq!(answer.section("To delete it:"), ["git branch -D topic"]);
}

#[test]
fn a_squash_merged_branch_is_safe() {
    let repo = Repo::new();
    repo.branch("topic");
    repo.git("merge -q --squash topic");
    repo.git("commit -qm squash");
    repo.git("push -q");
    let answer = repo.groom("topic");
    assert_eq!(answer.status, 0);
    answer.has("squashed into one commit");
}

#[test]
fn a_branch_with_a_merge_commit_is_safe_after_a_normal_merge() {
    let repo = Repo::new();
    repo.branch("topic");
    repo.git("merge -q --no-ff -m merge topic");
    repo.git("push -q");
    let answer = repo.groom("topic");
    assert_eq!(answer.status, 0);
    answer.has("every commit is there");
}

#[test]
fn an_unmerged_branch_lists_its_commits() {
    let repo = Repo::new();
    repo.branch("topic");
    let answer = repo.groom("topic");
    assert_eq!(answer.status, 1);
    answer.has("❌ topic: these commits are not on origin/main:");
    answer.has("  one\n").has("  two\n").lacks("branch -D");
}

#[test]
fn a_merged_but_not_pushed_branch_is_not_safe() {
    let repo = Repo::new();
    repo.branch("topic");
    repo.git("merge -q topic");
    assert_eq!(repo.groom("topic").status, 1);
}

#[test]
fn a_change_inside_a_merge_commit_is_not_missed() {
    let repo = Repo::new();
    repo.git("switch -qc topic");
    repo.commit("topic", "one");
    repo.git("switch -q main");
    repo.commit("other", "other");
    repo.git("switch -q topic");
    repo.git("merge -q -m merge main");
    repo.write("base", "a hidden change\n");
    repo.git("commit -qa --amend --no-edit");
    repo.git("switch -q main");
    repo.git("cherry-pick topic^1");
    repo.git("push -q");
    let answer = repo.groom("topic");
    assert_eq!(answer.status, 1);
    answer.has("  merge\n");
}

#[test]
fn the_cleanup_of_the_current_branch_switches_first() {
    let repo = Repo::new();
    repo.branch("topic");
    repo.rebase_merge("topic");
    repo.git("push -q origin topic");
    repo.git("switch -q topic");
    let answer = repo.groom("topic");
    assert_eq!(answer.status, 0);
    let switch = format!("git -C {} switch main", repo.work().display());
    assert_eq!(
        answer.section("To delete it:"),
        [
            switch.as_str(),
            "git branch -D topic",
            "git push origin --delete topic"
        ]
    );
    repo.clean_up(&repo.work(), &answer);
    assert_eq!(repo.git("branch --all --list *topic"), "");
}

#[test]
fn a_merged_pr_is_proof_only_for_its_commits_and_target() {
    let repo = Repo::new();
    repo.branch("topic");
    let head = repo.git("rev-parse topic");
    repo.prs(&[("MERGED", "topic", &head, 7, "main")]);
    let answer = repo.groom("topic");
    assert_eq!(answer.status, 0);
    answer.has("PR #7 is merged");

    repo.prs(&[("MERGED", "topic", &head, 7, "goal")]);
    let answer = repo.groom("topic");
    assert_eq!(answer.status, 1);
    answer.has("Note: PR #7 was merged into goal, not main.");

    // A commit after the merge.
    repo.prs(&[("MERGED", "topic", &head, 7, "main")]);
    repo.git("switch -q topic");
    repo.commit("topic", "late");
    assert_eq!(repo.groom("topic").status, 1);
}

#[test]
fn a_remote_branch_that_an_open_pr_uses_stays() {
    let repo = Repo::new();
    repo.branch("topic");
    repo.git("push -q origin topic");
    repo.rebase_merge("topic");
    let head = repo.git("rev-parse topic");
    // The base of a PR, and then the head of one.
    for (branch, base) in [("next", "topic"), ("topic", "goal")] {
        repo.prs(&[("OPEN", branch, &head, 8, base)]);
        let answer = repo.groom("topic");
        assert_eq!(answer.status, 0);
        assert_eq!(answer.section("To delete it:"), ["git branch -D topic"]);
        assert_eq!(
            answer.section("Keep:"),
            ["origin/topic: PR #8 is open and uses it"]
        );
        let answer = repo.groom("-a");
        assert_eq!(answer.section("To clean up:"), ["git branch -D topic"]);
        assert_eq!(
            answer.section("Keep:"),
            ["origin/topic: PR #8 is open and uses it"]
        );
    }
    repo.git("branch -qD topic");
    let answer = repo.groom("-a");
    answer.has("origin/topic: PR #8 is open and uses it");
    answer.lacks("no local branch").has("Nothing to clean up.");

    repo.prs(&[("CLOSED", "topic", &head, 8, "goal")]);
    repo.groom("-a").has("git push origin --delete topic");
}

#[test]
fn an_unmerged_branch_shows_the_state_of_its_pr() {
    let repo = Repo::new();
    repo.branch("topic");
    repo.git("push -q origin topic");
    let head = repo.git("rev-parse topic");
    repo.prs(&[
        ("CLOSED", "topic", &head, 7, "main"),
        ("OPEN", "topic", &head, 8, "main"),
    ]);
    let answer = repo.groom("topic");
    assert_eq!(answer.status, 1);
    answer.has("Note: PR #8 is open.");
    repo.groom("-a")
        .has("topic: 2 commits not merged, last commit ")
        .has(" (PR #8 is open)");

    repo.prs(&[("CLOSED", "topic", &head, 7, "main")]);
    repo.groom("topic")
        .has("Note: PR #7 was closed, not merged.");
    repo.groom("-a").has(" (PR #7 was closed, not merged)");

    // A merge into a different branch says more than an earlier closed PR.
    repo.prs(&[
        ("CLOSED", "topic", &head, 6, "main"),
        ("MERGED", "topic", &head, 7, "goal"),
    ]);
    repo.groom("topic")
        .has("Note: PR #7 was merged into goal, not main.");

    // A PR of an older branch with the same name.
    let old = repo.git("rev-parse main");
    repo.prs(&[("CLOSED", "topic", &old, 7, "main")]);
    repo.groom("topic").lacks("PR #7");
}

#[test]
fn a_pr_from_a_fork_counts_only_if_we_have_its_commits() {
    let repo = Repo::new();
    repo.branch("topic");
    repo.git("push -q origin topic");
    let ours = repo.git("rev-parse topic");
    let theirs = "0123456789012345678901234567890123456789";
    repo.prs(&[("OPEN", "topic", theirs, 8, "main")]);
    repo.move_prs_to_a_fork();
    repo.groom("topic").lacks("PR #8");

    // Origin can be our fork, with the PR in the original repository.
    repo.prs(&[("OPEN", "topic", &ours, 8, "main")]);
    repo.move_prs_to_a_fork();
    repo.groom("topic").has("Note: PR #8 is open.");

    repo.rebase_merge("topic");
    repo.groom("-a")
        .has("origin/topic: PR #8 is open and uses it");
    repo.prs(&[("OPEN", "topic", theirs, 8, "main")]);
    repo.move_prs_to_a_fork();
    repo.groom("-a").has("git push origin --delete topic");
}

#[test]
fn an_unmerged_branch_says_if_its_remote_branch_is_gone() {
    let repo = Repo::new();
    repo.branch("topic");
    repo.git("push -qu origin topic");
    repo.groom("topic").lacks("gone");
    repo.git_in(&repo.root.join("origin.git"), "branch -D topic");
    let answer = repo.groom("topic");
    assert_eq!(answer.status, 1);
    answer.has("Note: its remote branch is gone.");
    answer.has("  one\n").has("  two\n").lacks("branch -D");
}

#[test]
fn into_compares_with_another_branch_and_still_protects_main() {
    let repo = Repo::new();
    repo.branch("goal");
    repo.git("push -q origin goal");
    repo.git("branch topic goal");
    assert_eq!(repo.groom("topic").status, 1);
    assert_eq!(repo.groom("topic --into origin/goal").status, 0);
    let answer = repo.groom("-a --into origin/goal");
    answer.has("git branch -D topic");
    answer.lacks("-D main").lacks("-D goal").lacks("--delete");
}

#[test]
fn errors_have_status_2() {
    let repo = Repo::new();
    let answer = repo.groom("nope");
    assert_eq!(answer.status, 2);
    assert!(answer.errors.contains("no local branch nope"));
    assert_eq!(repo.groom("--into nope").status, 2);
    let answer = repo.groom_in(&repo.root, "");
    assert_eq!(answer.status, 2);
    assert!(answer.errors.contains("not in a git repository"));
}

// The full repository

#[test]
fn the_full_report_is_the_default() {
    let repo = Repo::new();
    repo.branch("done");
    repo.branch("open");
    repo.rebase_merge("done");
    repo.git("switch -q open");
    let answer = repo.groom("");
    assert_eq!(answer.status, 0);
    assert_eq!(answer.section("To clean up:"), ["git branch -D done"]);
    answer.has("open: 2 commits not merged");
    assert_eq!(repo.groom("-a").status, 0);
    assert_eq!(repo.groom("-a open").status, 2);
}

#[test]
fn a_clean_repository_has_nothing_to_clean_up() {
    let answer = Repo::new().groom("-a");
    assert_eq!(answer.text, "Nothing to clean up.\n");
    assert_eq!(answer.status, 0);
}

#[test]
fn the_suggested_commands_work_and_keep_other_work() {
    let repo = Repo::new();
    repo.branch("done");
    repo.branch("open");
    repo.rebase_merge("done");
    repo.git("push -q origin done done:remote-only");
    repo.git("worktree add -q ../tree done");
    let tree = repo.root.join("tree");
    let answer = repo.groom_in(&tree, "-a");
    answer.has("origin/remote-only, no local branch");
    // From inside the worktree that goes away.
    repo.clean_up(&tree, &answer);
    assert!(!tree.exists());
    let left = repo.git("branch --all --format=%(refname:lstrip=1)");
    let expected = "heads/main\nheads/open\nremotes/origin/HEAD\nremotes/origin/main";
    assert_eq!(left, expected);
}

#[test]
fn work_that_is_only_here_is_first() {
    let repo = Repo::new();
    repo.branch("local");
    repo.branch("pushed");
    repo.git("push -q origin pushed");
    repo.commit("base", "ahead");
    repo.write("new", "x");
    let answer = repo.groom("-a");
    let here = answer.section("Only on this computer:").join("\n");
    assert!(here.contains("work: 1 file not committed"), "{here}");
    assert!(here.contains("main: 1 commit not pushed"), "{here}");
    assert!(
        here.contains("local: 2 commits not merged, 2 not pushed"),
        "{here}"
    );
    assert!(!here.contains("pushed: 2"), "{here}");
    let keep = answer.section("Keep:").join("\n");
    assert!(
        keep.contains("pushed: 2 commits not merged, last"),
        "{keep}"
    );
}

#[test]
fn a_branch_whose_remote_branch_is_gone_gets_a_look_first() {
    let look = "Look at these commits first:";
    let repo = Repo::new();
    repo.branch("new");
    repo.branch("topic");
    repo.git("push -qu origin topic");
    let head = repo.git("rev-parse topic");
    repo.groom("-a").lacks("remote branch is gone").lacks(look);

    repo.git_in(&repo.root.join("origin.git"), "branch -D topic");
    repo.prs(&[("CLOSED", "topic", &head, 7, "main")]);
    let answer = repo.groom("-a");
    let here = answer.section("Only on this computer:");
    assert_eq!(here.len(), 2);
    assert!(!here[0].contains("gone"), "{here:?}");
    assert!(
        here[1].ends_with(" (PR #7 was closed, not merged; its remote branch is gone)"),
        "{here:?}"
    );
    assert_eq!(answer.section(look), ["git log origin/main..topic"]);
    answer.lacks("Safe to delete").has("Nothing to clean up.");

    // The commits are also on a different remote branch.
    repo.git("push -q origin topic:copy");
    let answer = repo.groom("-a");
    answer.has("Keep:\n  topic: 2 commits not merged, last commit ");
    answer.has("its remote branch is gone");
    assert_eq!(answer.section(look), ["git log origin/main..topic"]);

    // A merged branch needs no look.
    repo.rebase_merge("topic");
    let answer = repo.groom("-a");
    answer.has("git branch -D topic").lacks(look);
}

#[test]
fn a_branch_that_is_behind_gets_a_command_that_only_moves_it_forward() {
    let repo = Repo::new();
    repo.branch("topic");
    repo.git("push -qu origin topic");
    repo.groom("-a").lacks(BEHIND).lacks("To update:");
    let topic = repo.git("rev-parse topic");
    repo.git("switch -q topic");
    repo.git("reset -q --hard topic~1");
    repo.git("switch -q main");
    repo.commit("base", "newer");
    repo.git("push -q");
    let newest = [repo.git("rev-parse main"), topic];
    repo.git("reset -q --hard main~1");

    let answer = repo.groom("-a");
    assert_eq!(
        answer.section(BEHIND),
        [
            "main: 1 commit behind origin/main",
            "topic: 1 commit behind origin/topic"
        ]
    );
    let work = repo.work();
    let commands = answer.section("To update:");
    assert_eq!(
        commands,
        [
            format!("git -C {} merge --ff-only origin/main", work.display()),
            "git fetch . origin/topic:topic".to_string()
        ]
    );
    answer.has("Nothing to clean up.");
    repo.run(&work, &commands);
    let now = [repo.git("rev-parse main"), repo.git("rev-parse topic")];
    assert_eq!(now, newest);
    repo.groom("-a").lacks(BEHIND).lacks("To update:");
}

#[test]
fn a_branch_that_has_diverged_gets_no_command() {
    let repo = Repo::new();
    repo.branch("topic");
    repo.git("push -qu origin topic");
    repo.git("switch -q topic");
    repo.git("commit -q --amend -m changed");
    repo.commit("topic", "three");
    repo.git("switch -q main");
    let answer = repo.groom("-a");
    assert_eq!(
        answer.section(BEHIND),
        ["topic: 2 commits ahead of origin/topic, and 1 commit behind it"]
    );
    answer.lacks("To update:");
}

#[test]
fn a_branch_in_an_unfinished_operation_gets_no_update_command() {
    let repo = Repo::new();
    repo.branch("topic");
    repo.git("push -qu origin topic");
    repo.git("switch -q topic");
    repo.git("reset -q --hard topic~1");
    repo.git("bisect start");
    let answer = repo.groom("-a");
    assert_eq!(
        answer.section(BEHIND),
        ["topic: 1 commit behind origin/topic"]
    );
    answer.lacks("To update:");
    repo.git("bisect reset");
    repo.groom("-a").has("To update:");

    // The folder of the worktree does not exist.
    repo.git("switch -q main");
    repo.git("worktree add -q ../tree topic");
    fs::remove_dir_all(repo.root.join("tree")).unwrap();
    repo.groom("-a").has(BEHIND).lacks("To update:");
}

#[test]
fn a_branch_that_is_safe_to_delete_gets_no_update() {
    let repo = Repo::new();
    repo.git("switch -qc old --track origin/main");
    repo.git("switch -q main");
    repo.commit("base", "newer");
    repo.git("push -q");
    let answer = repo.groom("-a");
    answer.has("git branch -D old").lacks(BEHIND);
}

#[test]
fn old_numbers_have_a_warning() {
    let old = "No fetch was done, so these numbers can be out of date.";
    let repo = Repo::new();
    repo.commit("base", "newer");
    repo.git("push -q");
    repo.git("reset -q --hard main~1");
    repo.groom("-a").has(BEHIND).lacks(old);
    let answer = repo.groom("-a --no-fetch");
    assert_eq!(
        answer.section(BEHIND),
        ["main: 1 commit behind origin/main", old]
    );
    repo.git("remote set-url origin ../nothing");
    repo.groom("-a").has(old);
}

#[test]
fn a_tag_that_is_not_on_origin_gets_both_choices() {
    let repo = Repo::new();
    repo.git("tag shared");
    repo.git("push -q origin shared");
    repo.groom("-a").lacks("tag");
    repo.git("tag -a -m words release");
    repo.branch("topic");
    repo.git("tag trial topic");
    repo.git("branch -qD topic");

    let answer = repo.groom("-a");
    let mut lines = answer.section("Only on this computer:");
    lines.sort();
    assert_eq!(
        lines,
        [
            "tag release: not on origin",
            "tag trial: not on origin, 2 commits not pushed"
        ]
    );
    let mut push = answer.section("To push these tags:");
    push.sort();
    assert_eq!(
        push,
        [
            "git push origin refs/tags/release",
            "git push origin refs/tags/trial"
        ]
    );
    let mut delete = answer.section("Or, to delete these tags:");
    delete.sort();
    assert_eq!(delete, ["git tag -d release", "git tag -d trial"]);
    answer.has("Nothing to clean up.");

    repo.groom("-a --no-fetch").lacks("tag ");
    repo.run(&repo.work(), &push);
    repo.groom("-a").lacks("tag ");
}

#[test]
fn a_tag_that_is_different_on_origin_gets_no_command() {
    let repo = Repo::new();
    repo.git("tag v1");
    repo.git("push -q origin v1");
    let there = repo.git("rev-parse --short v1");
    repo.commit("base", "newer");
    repo.git("push -q");
    repo.git("tag -f v1");
    let here = repo.git("rev-parse --short v1");
    let answer = repo.groom("-a");
    assert_eq!(
        answer.section("Different on origin:"),
        [format!("tag v1: {here} here, {there} on origin")]
    );
    answer.lacks("git push").lacks("git tag");
}

#[test]
fn many_tags_get_a_count_and_the_newest_names() {
    let repo = Repo::new();
    // The oldest name in the alphabet is the newest tag.
    for (year, tag) in (2001..).zip(["g", "f", "e", "d", "c", "b", "a"]) {
        let out = repo
            .command("git", &repo.work())
            .args(["tag", "-a", "-m", "words", tag])
            .env("GIT_COMMITTER_DATE", format!("{year}-01-01T00:00:00Z"))
            .output()
            .unwrap();
        assert!(out.status.success());
    }
    let answer = repo.groom("-a");
    assert_eq!(
        answer.section("Only on this computer:"),
        [
            "tag a: not on origin",
            "tag b: not on origin",
            "tag c: not on origin",
            "tag d: not on origin",
            "tag e: not on origin",
            "and 2 more tags"
        ]
    );
    assert_eq!(answer.section("To push these tags:").len(), 5);
    assert_eq!(answer.section("Or, to delete these tags:").len(), 5);
}

#[test]
fn the_fetch_keeps_tags_that_are_only_here() {
    let repo = Repo::new();
    repo.git("config fetch.pruneTags true");
    repo.git("tag mine");
    repo.groom("-a").has("tag mine: not on origin");
    repo.git("rev-parse refs/tags/mine");
}

#[test]
fn a_tracked_file_that_gitignore_matches_gets_a_suggestion() {
    let repo = Repo::new();
    fs::create_dir(repo.work().join("build")).unwrap();
    repo.write("build/my app", "text");
    repo.write("debug.log", "text");
    repo.commit("normal", "line");
    repo.write(".gitignore", "build/\n*.log\n");
    repo.commit("normal", "rules");
    repo.git("push -q");

    let answer = repo.groom("-a");
    let files = answer.section(TRACKED);
    assert_eq!(files[..2], ["build/my app", "debug.log"]);
    answer
        .has("This can be on purpose")
        .has("git deletes them for other people when they pull")
        .has("change the secret")
        .has("Nothing to clean up.");
    let commands = answer.section(UNTRACK);
    assert_eq!(
        commands,
        [
            "git rm --cached -- 'build/my app'",
            "git rm --cached -- debug.log"
        ]
    );
    repo.run(&repo.work(), &commands);
    assert!(repo.work().join("debug.log").exists());
    repo.groom("-a").lacks(TRACKED).lacks(UNTRACK);
}

#[test]
fn many_tracked_files_that_gitignore_matches_get_a_count() {
    let repo = Repo::new();
    for number in 1..=7 {
        repo.write(&format!("{number}.log"), "text");
    }
    repo.commit("normal", "line");
    repo.write(".gitignore", "*.log\n");
    repo.commit("normal", "rules");
    let answer = repo.groom("-a");
    let files = answer.section(TRACKED);
    assert_eq!(files[4..6], ["5.log", "and 2 more files"]);
    assert_eq!(answer.section(UNTRACK).len(), 5);
}

#[test]
fn tracked_files_that_gitignore_matches_show_from_a_subfolder() {
    let repo = Repo::new();
    repo.write("debug.log", "text");
    let folder = repo.work().join("folder");
    fs::create_dir(&folder).unwrap();
    repo.write("folder/normal", "text");
    repo.write(".gitignore", "*.log\n");
    repo.git("add -f .");
    repo.commit("base", "files");
    repo.git("push -q");
    let answer = repo.groom_in(&folder, "-a");
    repo.run(&folder, &answer.section(UNTRACK));
    repo.groom("-a").lacks(TRACKED);
}

#[test]
fn a_file_in_a_merge_conflict_shows_one_time() {
    let repo = Repo::new();
    repo.commit("debug.log", "base");
    repo.git("switch -qc topic");
    repo.commit("debug.log", "theirs");
    repo.git("switch -q main");
    repo.commit("debug.log", "ours");
    repo.write(".gitignore", "*.log\n");
    repo.commit("normal", "rules");
    assert!(!repo.try_git(&repo.work(), "merge topic").status.success());
    let answer = repo.groom("-a");
    assert_eq!(answer.section(UNTRACK), ["git rm --cached -- debug.log"]);
}

/// A bare clone with a worktree, and one stash there. The stash adds `new`.
fn bare_with_a_stash(repo: &Repo) -> (PathBuf, PathBuf) {
    let (bare, tree) = (repo.root.join("bare.git"), repo.root.join("tree"));
    repo.git_in(&repo.root, "clone -q --bare origin.git bare.git");
    repo.git_in(&bare, "worktree add -q ../tree -b topic");
    fs::write(tree.join("new"), "new").unwrap();
    repo.git_in(&tree, "add new");
    repo.git_in(&tree, "stash push -q -m later");
    (bare, tree)
}

#[test]
fn a_bare_repository_has_a_report_with_its_stashes() {
    let repo = Repo::new();
    let (bare, _) = bare_with_a_stash(&repo);
    let answer = repo.groom_in(&bare, "");
    assert_eq!(answer.status, 0, "{}", answer.errors);
    answer.has("  stash 0: On topic: later");
    repo.clean_up(&bare, &answer);
    assert_eq!(repo.git_in(&bare, "branch --list topic"), "");
}

#[test]
fn git_cannot_drop_a_stash_in_a_bare_repository() {
    let repo = Repo::new();
    let (bare, tree) = bare_with_a_stash(&repo);
    repo.git_in(&tree, "switch -q main");
    fs::write(tree.join("new"), "new").unwrap();
    repo.git_in(&tree, "add new");
    repo.git_in(&tree, "commit -qm new");
    let drop = "git stash drop 0";
    repo.groom_in(&bare, "").has("needs a worktree").lacks(drop);
    repo.groom_in(&tree, "").has(drop);

    // The cleanup removes this worktree, and continues in the bare folder.
    repo.git_in(&tree, "switch -q --detach");
    let answer = repo.groom_in(&tree, "");
    answer.has("needs a worktree").lacks(drop);
    repo.clean_up(&tree, &answer);
}

#[test]
fn the_git_folder_has_a_report() {
    let repo = Repo::new();
    let answer = repo.groom_in(&repo.work().join(".git"), "");
    assert_eq!(answer.status, 0, "{}", answer.errors);
}

#[test]
fn the_base_branch_gives_a_hint_for_the_full_report() {
    let answer = Repo::new().groom("main");
    assert_eq!(answer.status, 1);
    answer.has("Use `git groom` without a branch name to check the others.");
}

#[test]
fn a_repository_without_a_remote_has_a_warning() {
    let repo = Repo::new();
    repo.git("remote remove origin");
    let answer = repo.groom("-a");
    let here = answer.section("Only on this computer:");
    assert_eq!(here, ["every commit: this repository has no remote"]);
}

#[test]
fn a_merged_branch_with_a_dirty_worktree_stays() {
    let repo = Repo::new();
    repo.branch("done");
    repo.rebase_merge("done");
    repo.git("worktree add -q ../tree done");
    // This setting hides new files from a plain `git status`.
    repo.git("config status.showUntrackedFiles no");
    fs::write(repo.root.join("tree/new"), "x").unwrap();
    let answer = repo.groom("-a");
    answer.has("done: merged, but 1 file not committed");
    answer.has("Nothing to clean up.");
    assert_eq!(repo.groom("done").status, 1);
}

#[test]
fn an_empty_branch_has_its_own_label() {
    let repo = Repo::new();
    repo.git("branch idea");
    repo.branch("done");
    repo.git("merge -q done");
    repo.git("push -q");
    let answer = repo.groom("-a");
    answer.has("idea (empty branch, made ");
    answer.has("done (every commit is there)");
}

#[test]
fn a_copy_of_a_remote_branch_is_not_called_empty() {
    let repo = Repo::new();
    repo.branch("done");
    repo.git("push -q origin done");
    repo.git("branch -D done");
    repo.git("merge -q origin/done");
    repo.git("push -q");
    repo.git("branch done origin/done");
    repo.groom("-a").has("done (every commit is there)");
}

#[test]
fn a_branch_in_an_unfinished_rebase_stays() {
    let repo = Repo::new();
    repo.git("switch -qc topic");
    repo.commit("base", "mine");
    repo.git("switch -q main");
    repo.commit("base", "theirs");
    repo.git("push -q");
    repo.git("switch -q topic");
    assert!(!repo.try_git(&repo.work(), "rebase main").status.success());
    let head = repo.git("rev-parse topic");
    repo.prs(&[("MERGED", "topic", &head, 7, "main")]);
    let answer = repo.groom("-a");
    answer.has("rebase of topic in ");
    answer.has("topic: merged, but a rebase is not finished");
    answer.lacks("branch -D");
}

#[test]
fn an_unfinished_merge_cherry_pick_revert_and_bisect_show() {
    let repo = Repo::new();
    repo.git("switch -qc topic");
    repo.commit("base", "mine");
    repo.git("switch -q main");
    repo.commit("base", "theirs");
    for (start, name, abort) in [
        ("merge topic", "merge of main", "merge --abort"),
        (
            "cherry-pick topic",
            "cherry-pick of main",
            "cherry-pick --abort",
        ),
        ("revert main~1", "revert of main", "revert --abort"),
        ("bisect start main main~1", "bisect of main", "bisect reset"),
    ] {
        repo.try_git(&repo.work(), start);
        let answer = repo.groom("-a -n");
        let found = answer.section("Not finished:");
        assert!(found.len() == 1 && found[0].starts_with(name), "{found:?}");
        repo.git(abort);
    }
    repo.groom("-a -n").lacks("Not finished:");
}

#[test]
fn a_missing_worktree_is_pruned_before_its_branch() {
    let repo = Repo::new();
    repo.branch("done");
    repo.rebase_merge("done");
    repo.git("worktree add -q ../tree done");
    fs::remove_dir_all(repo.root.join("tree")).unwrap();
    let answer = repo.groom("-a");
    answer.has("(its folder is missing)");
    assert_eq!(
        answer.section("To clean up:"),
        ["git worktree prune", "git branch -D done"]
    );
    repo.clean_up(&repo.work(), &answer);
}

#[test]
fn a_missing_worktree_with_lost_commits_is_not_pruned() {
    let repo = Repo::new();
    repo.branch("done");
    repo.git("worktree add -q --detach ../tree done");
    repo.git("branch -D done");
    fs::remove_dir_all(repo.root.join("tree")).unwrap();
    let answer = repo.groom("-a");
    answer.has("tree: commits that are on no branch (");
    answer.lacks("prune");
}

#[test]
fn a_detached_worktree_is_safe_only_if_its_commits_are_elsewhere() {
    let repo = Repo::new();
    repo.git("worktree add -q --detach ../tree main");
    let answer = repo.groom("-a");
    answer
        .has("tree (no branch, no changes)")
        .has("git worktree remove ");

    let tree = repo.root.join("tree");
    fs::write(tree.join("new"), "x").unwrap();
    repo.git_in(&tree, "add .");
    repo.git_in(&tree, "commit -qm lost");
    let answer = repo.groom("-a");
    answer.has("tree: commits that are on no branch (");
    answer.has("Nothing to clean up.");
}

#[test]
fn ignored_files_in_a_worktree_have_a_warning() {
    let repo = Repo::new();
    repo.commit(".gitignore", ".env");
    repo.git("push -q");
    repo.git("worktree add -q --detach ../tree main");
    repo.groom("-a").has("git worktree remove ").lacks(IGNORED);

    let tree = repo.root.join("tree");
    fs::write(tree.join(".env"), "x").unwrap();
    let answer = repo.groom("-a");
    answer.has("git worktree remove ");
    assert_eq!(
        answer.section(IGNORED),
        [format!("{}: .env", tree.display())]
    );
}

#[test]
fn a_merged_branch_with_ignored_files_is_safe_with_a_warning() {
    let repo = Repo::new();
    repo.commit(".gitignore", ".env");
    repo.git("push -q");
    repo.git("worktree add -q -b done ../tree");
    fs::write(repo.root.join("tree/.env"), "x").unwrap();
    // This setting hides ignored files too.
    repo.git("config status.showUntrackedFiles no");
    let answer = repo.groom("done");
    assert_eq!(answer.status, 0);
    let ignored = answer.section(IGNORED);
    assert!(ignored.len() == 1 && ignored[0].ends_with("/tree: .env"));
    assert_eq!(answer.section("To delete it:").len(), 2);
}

#[test]
fn a_long_list_of_ignored_files_is_cut_and_shows_files_first() {
    let repo = Repo::new();
    repo.commit(".gitignore", "x*");
    repo.git("push -q");
    repo.git("worktree add -q --detach ../tree main");
    let tree = repo.root.join("tree");
    for folder in ["x1", "x2", "x3", "x4", "x5", "x6"] {
        fs::create_dir(tree.join(folder)).unwrap();
        fs::write(tree.join(folder).join("built"), "x").unwrap();
    }
    fs::write(tree.join("xsecret"), "x").unwrap();
    let answer = repo.groom("-a");
    let ignored = answer.section(IGNORED);
    assert!(
        ignored[0].ends_with("/tree: xsecret, x1/, x2/, x3/, x4/, and 2 more"),
        "{ignored:?}"
    );
}

#[test]
fn a_locked_worktree_stays() {
    let repo = Repo::new();
    repo.git("worktree add -q -b idea ../tree");
    repo.git("worktree lock ../tree");
    let answer = repo.groom("-a");
    answer.has("idea: merged, but it is locked");
    answer.has("Nothing to clean up.");
}

#[test]
fn a_stash_is_safe_only_if_its_changes_are_on_main() {
    let repo = Repo::new();
    // Highest number: committed later, and main then changed again.
    repo.write("base", "base\nfix\n");
    repo.git("stash push -q -m applied");
    repo.commit("base", "fix");
    repo.commit("base", "more");
    // A change that is nowhere else, from a branch that is gone.
    repo.git("switch -qc gone");
    repo.write("base", "only here\n");
    repo.git("stash push -q -m precious");
    repo.git("switch -q main");
    repo.git("branch -D gone");
    // A new file that is now on main, as part of a larger commit.
    repo.write("new", "text\n");
    repo.git("stash push -q -u -m untracked");
    repo.write("new", "text\n");
    repo.write("another", "text\n");
    repo.git("add .");
    repo.git("commit -qm both");
    // A new file that is not on main.
    repo.write("secret", "text\n");
    repo.git("stash push -q -u -m new-file");
    repo.git("push -q");

    // The current folder must not change the answer.
    let sub = repo.work().join("sub");
    fs::create_dir(&sub).unwrap();
    let answer = repo.groom_in(&sub, "-a");
    let commands = answer.section("To clean up:");
    assert_eq!(
        commands,
        ["git stash drop 3", "git stash drop 1"],
        "{}",
        answer.text
    );
    let here = answer.section("Only on this computer:").join("\n");
    assert!(here.contains("On gone: precious"), "{here}");
    assert!(here.contains("its branch is gone"), "{here}");
    assert!(here.contains("On main: new-file"), "{here}");
    repo.clean_up(&repo.work(), &answer);
    let left = repo.git("stash list --format=%gs");
    assert_eq!(left, "On main: new-file\nOn gone: precious");
}

#[test]
fn a_stash_with_a_different_staged_version_stays() {
    let repo = Repo::new();
    repo.write("base", "staged only\n");
    repo.git("add base");
    repo.write("base", "base\nfix\n");
    repo.git("stash push -q");
    repo.commit("base", "fix");
    repo.git("push -q");
    repo.groom("-a").lacks("stash drop");
}

#[test]
fn a_dead_remote_shows_but_is_never_removed() {
    let repo = Repo::new();
    repo.git("remote add old ../no-such-repo");
    repo.git("remote add good ../origin.git");
    let answer = repo.groom("-a");
    let dead = answer.section("Cannot reach these remotes:");
    assert!(dead.len() == 1 && dead[0].starts_with("old: "), "{dead:?}");
    answer.has("Nothing to clean up.");
    repo.groom("-a --no-fetch").lacks("Cannot reach");
}

#[test]
fn it_changes_nothing() {
    let repo = Repo::new();
    repo.branch("done");
    repo.rebase_merge("done");
    repo.branch("open");
    repo.write("base", "changed\n");
    repo.git("stash push -q");
    let state = || repo.git("for-each-ref") + &repo.git("status --porcelain --branch");
    let before = state();
    repo.groom("-a");
    repo.groom("done");
    assert_eq!(state(), before);
}
