# git-groom

Say what is left in a git repository, and what is safe to delete.
It prints the commands for the cleanup, but never runs them.

```
git groom [BRANCH]     check one branch (default: the current branch)
git groom -a           check the full repository
  -i, --into BRANCH    compare with BRANCH, not with origin's default branch
  -n, --no-fetch       do not contact the remotes with git first
```

Use `-h` for help: `git groom --help` looks for a man page.

Exit status for one branch: 0 safe to delete, 1 not safe, 2 error.

## Install

`cargo install --path .` puts `git-groom` in `~/.cargo/bin`. Git finds each
program in `PATH` with a name that starts with `git-`.

## When a branch is merged

The first of these that is true:

1. Every commit is on the base branch.
2. Each commit has an equal diff there (a rebase merge).
3. The full diff of the branch is one commit there (a squash merge).
4. `gh` knows a merged PR into the base branch that had every commit.

A merged branch stays if its worktree is locked, has files that are not
committed, or has an operation that is not finished.

## When a stash is safe

Its changed files are the same on the base branch, or its diff is a commit
there. New files in the stash must also be there. If the staged version was
different, the stash stays.

## Limits

- `git worktree remove` also deletes ignored files, for example `.env`.
  This tool does not look for them.
- To compare squash merges and stashes, it writes loose commits that are on no
  branch. Git removes them later.
- With `--no-fetch`, it still asks `gh` for merged PRs.
