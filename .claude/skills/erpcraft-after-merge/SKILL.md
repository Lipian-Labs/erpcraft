---
name: erpcraft-after-merge
description: "Use right after an ERPCraft pull request merges (or is closed): retarget stacked pull requests, delete the branch on GitHub and locally, remove its worktree, and fast-forward the main checkout on develop so nothing stale is left."
---

# Cleaning up after a pull request merges

Every change lives on its own branch in its own worktree under `../erpcraft-worktrees/<topic>` (or `../erpcraft-worktrees/<topic>` next to the checkout). The main checkout stays on `develop`, the trunk; `main` holds releases. Once a pull request is merged, leave nothing of it behind. You never merge it yourself unless the owner tells you to.

## 1. Confirm it merged
```sh
gh pr view <N> --json state,mergeCommit,headRefName,headRefOid,baseRefName
```
Go on only when `state` is `MERGED` (or `CLOSED` and the owner says to drop the work). An open pull request keeps its branch, however green it is.

## 2. Retarget anything stacked on it
Deleting a branch closes every open pull request based on it, and a closed pull request whose base is gone cannot be reopened from the page. Find the children two ways, since the first misses them once the branch is gone:
```sh
gh pr list --base <branch> --json number
gh pr list --state all --search '"Stacked on #<N>" in:body' --json number,state
```
Move each open one to `develop` (`gh pr edit <M> --base develop`). Then rebase it so it shows only its own commits, in its own worktree, using the merged pull request's last head commit as the boundary (it stays known after the branch is deleted):
```sh
git fetch origin
git rebase --onto origin/develop <headRefOid from step 1>
git push --force-with-lease
```
Drop the "Stacked on #N" line from its body. A child already closed by a deleted base cannot be reopened: open a new pull request from its branch and link the old one.

## 3. Delete the branch
Run these from the main checkout (`git ...` there), not from another worktree, so the relative paths resolve.
- On GitHub: `gh api -X DELETE repos/lipian-labs/erpcraft/git/refs/heads/<branch>`. Skip it if GitHub already deleted it on merge.
- A shared worktree (a council agent's `council-<topic>`, `erpcraft-council`) holds several branches (the agent's report names them): check each with `gh pr list --head <branch> --state open`. While any is still open, don't remove the worktree; if the merged branch is the one checked out there, run `git -C ../erpcraft-worktrees/<topic> checkout --detach` and delete only that branch.
- Look before removing the worktree: `git -C ../erpcraft-worktrees/<topic> status --short --ignored`. `git worktree remove` refuses on uncommitted changes but deletes ignored files without asking. Build output (`target/`, `.lake/`, rendered reports) can go; anything else ignored, such as a `.env` or local settings, is the owner's to keep or delete, so ask first. Uncommitted changes not in the merged pull request are either a follow-up for a new branch or rubbish, and the owner decides which. Never use `--force` on files you have not read.
- Then `git worktree remove ../erpcraft-worktrees/<topic>`.
- The local branch: `git branch -D <branch>`. A squash merge leaves its commits unmerged in git's eyes, so `-d` refuses; `-D` is right once step 1 confirmed the merge.
- If the folder itself will not go (a shell or editor still has it open), say so and remove it later; `git worktree prune` tidies the record.

## 4. Bring the main checkout up to date
```sh
git fetch --prune
git pull --ff-only
```
The checkout must be on `develop` with no changes. If `pull --ff-only` refuses, stop and say why; never reset or switch branches there, since the owner reads changes in that folder.

## 5. Check it is clean
```sh
git worktree list
git branch -vv
git branch -r
```
- Every worktree left belongs to an open pull request or to work in progress.
- No local branch shows `[gone]`; delete any that do after checking step 1 for it.
- `origin/HEAD` points at `origin/develop` (`git remote set-head origin -a` fixes it).
- No folder in `erpcraft-worktrees` is missing from `git worktree list`; `git worktree prune` clears records of folders deleted by hand.

Say in one line what was removed and what is still open.

## Releases
A release merges `develop` into `main` through a pull request. Never delete `develop` or `main`; after a release, fast-forward the local `main` with `git fetch origin main:main`.
