# git-groom

> Say what is left in a git repository, and what is safe to delete.

`git groom` reports on the full repository: branches, worktrees, stashes,
unfinished operations, tags, work that is not pushed or not pulled, tracked files
that `.gitignore` matches, and remotes that do not answer. With a branch name, it
tells you in words whether that branch is safe to delete.
`git branch --merged` finds only branches whose commits are on the base branch.
`git groom` also finds rebase merges, squash merges, and pull requests that
GitHub merged. It prints the commands for the cleanup, but never runs them: the
last decision stays with you.

**Status:** Active development. Flags and output can change.

## Contents

- [Requirements](#requirements)
- [Install](#install)
- [Examples](#examples)
- [Usage](#usage)
- [When a branch is merged](#when-a-branch-is-merged)
- [When a branch is not up to date](#when-a-branch-is-not-up-to-date)
- [When a stash is safe](#when-a-stash-is-safe)
- [When a tag is not on origin](#when-a-tag-is-not-on-origin)
- [When .gitignore matches a tracked file](#when-gitignore-matches-a-tracked-file)
- [Limits](#limits)
- [Development](#development)
- [License](#license)

## Requirements

- Rust 1.88 or later, to build it.
- Git 2.36 or later.
- Optional: the [GitHub CLI](https://cli.github.com) (`gh`), logged in. Without
  it, the report has nothing about pull requests, and the other tests still
  work.

## Install

```sh
git clone https://github.com/PeteRichardson/git-groom.git
cd git-groom
cargo install --path .
```

This puts `git-groom` in `~/.cargo/bin`. Git finds each program in `PATH` with a
name that starts with `git-`.

## Examples

A branch that was squash-merged:

```console
$ git groom fix-login
✅ fix-login: all changes are on origin/main (squashed into one commit).
To delete it:
  git branch -D fix-login
  git push origin --delete fix-login
```

A branch with work that is not merged:

```console
$ git groom new-search
❌ new-search: these commits are not on origin/main:
    5655a5e 2026-12-31  Sort the search results
    8f563c1 2026-12-31  Add a search box
```

The full repository:

```console
$ git groom
⚠️  Only on this computer:
  new-search: 2 commits not merged, 2 not pushed, last commit 1 second ago
  stash 0: On main: try a new title, 0 seconds ago

✅ Safe to delete:
  worktree /work/app-review (no branch, no changes)
  fix-login (squashed into one commit)

To clean up:
  git worktree remove /work/app-review
  git branch -D fix-login
  git push origin --delete fix-login
```

Do the commands in the order that they have. For example, a worktree must go
before its branch, and the stash with the highest number must go first.

## Usage

```
git groom              check the full repository
git groom BRANCH       check one branch
  -a, --all            check the full repository (the default)
  -i, --into BRANCH    compare with BRANCH, not with origin's default branch
  -n, --no-fetch       do not contact the remotes with git first
  -V, --version        print the version
```

Use `-h` for help: `git groom --help` looks for a man page.

| Exit status | One branch     | Full repository        |
|-------------|----------------|------------------------|
| 0           | safe to delete | the report is complete |
| 1           | not safe       | not used               |
| 2           | error          | error                  |

The base branch is origin's default branch. If git does not know it, the base is
the first of these that exists: `origin/main`, `origin/master`, `main`, `master`.
The tool never offers to delete the base branch or the default branch.

## When a branch is merged

The first of these that is true:

1. Every commit is on the base branch.
2. Each commit has an equal diff there (a rebase merge).
3. The full diff of the branch is one commit there (a squash merge).
4. `gh` knows a merged PR into the base branch that had every commit.

A merged branch stays if its worktree is locked, has files that are not
committed, or has an operation that is not finished.

A merged branch on `origin` stays if an open PR uses it as its head or its base.
The report names the PR below `Keep:`. You can still delete the local branch,
and the exit status does not change.

If a branch is not merged, the report shows if its PR is open, was closed without
a merge, or was merged into a different branch.

It also shows if the remote branch is gone. This is usual after a PR closes, but
the commits can be only on your computer. Thus the tool does not offer to delete
the local branch for this reason. The full report gives a `git log` command that
shows the commits.

## When a branch is not up to date

The full report shows each local branch that does not have all commits of its
remote branch. It does not show a branch that is safe to delete.

- **Only behind:** the report gives a command below `To update:`. The command only
  moves the branch forward, and git refuses it if that loses a commit. Do these
  commands before the cleanup.
- **Also ahead:** the report gives no command. You must select a merge, a rebase,
  or a force push.

There is also no command if the worktree of the branch has an operation that is
not finished, or if its folder is missing.

## When a stash is safe

Its changed files are the same on the base branch, or its diff is a commit
there. New files in the stash must also be there. If the staged version was
different, the stash stays.

## When a tag is not on origin

`git push` does not push tags. The full report compares the tags here with the
tags on `origin`:

- **Not on origin:** the report gives the commands to push the tags, and the
  commands to delete them. Select one for each tag. If no remote branch has the
  commits of a tag, the report says how many. If you delete that tag, you can lose
  these commits.
- **Different on origin:** the report shows the two object IDs, and gives no
  command. Somebody moved the tag, and only you can know which one is correct.

The report names a maximum of five tags of each type, the newest first.

## When .gitignore matches a tracked file

Git ignores a `.gitignore` rule for a file that it already tracks. Usually
somebody added the file before the rule. The full report names a maximum of five
of these files, and gives a `git rm --cached` command for each one. Make a
commit after these commands.

- Some projects do this on purpose, so it is only a suggestion.
- The file stays on your computer, but git deletes it for other people when they
  pull.
- The file stays in the history. If it holds a secret, change the secret.

The report reads only the worktree that you are in, and only `.gitignore` files,
not your personal ignore rules.

## Limits

- `git worktree remove` also deletes ignored files, for example `.env`. The
  report names a maximum of five for each worktree, and counts the others. The
  exit status does not change.
- It starts with `git fetch --prune origin`, which updates the `origin/*`
  branches in your repository. Use `--no-fetch` to prevent this.
- To compare squash merges and stashes, it writes loose commits that are on no
  branch. Git removes them later.
- In a bare repository, it does not look for tracked files that `.gitignore`
  matches, and gives no command to drop a stash. Run it in a worktree for these.
- It fetches only from `origin`. If a branch tracks a different remote, the
  numbers are from the last fetch of that remote.
- With `--no-fetch`, it still asks `gh` for PRs, but does not compare tags.
- It looks for merged remote branches only on `origin`. For the other remotes, it
  only tests that they answer in 10 seconds.
- It reads a maximum of 1000 open PRs and 1000 closed PRs from `gh`. Merged PRs
  are in the closed ones.

## Development

```sh
cargo test
cargo clippy
```

The tests in `tests/cli.rs` run the real program in temporary repositories, with
a fake `gh`. They need a Unix system.

## License

MIT. See [LICENSE](LICENSE).
