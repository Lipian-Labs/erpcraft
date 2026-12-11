#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Review threads on a pull request: list the open ones, answer one, resolve one.
# Used by .claude/skills/erpcraft-coderabbit. Needs only gh.
#
#   scripts/review-threads.sh list <pr>                 open threads: thread id, comment id, place, title
#   scripts/review-threads.sh show <pr>                 the same, with each thread's text (its first 100 comments)
#   scripts/review-threads.sh body <pr>                 the newest CodeRabbit review's own text
#   scripts/review-threads.sh reply <pr> <comment-id> <text>
#   scripts/review-threads.sh resolve <thread-id>...
#   scripts/review-threads.sh count <pr>                the number of open threads, alone
set -euo pipefail

repo="$(gh repo view --json nameWithOwner --jq .nameWithOwner)"
owner="${repo%/*}"
name="${repo#*/}"

threads() {
  gh api graphql --paginate -F owner="$owner" -F name="$name" -F pr="$1" -f query='
    query($owner: String!, $name: String!, $pr: Int!, $endCursor: String) {
      repository(owner: $owner, name: $name) {
        pullRequest(number: $pr) {
          reviewThreads(first: 100, after: $endCursor) {
            pageInfo { hasNextPage endCursor }
            nodes {
              id isResolved isOutdated path line
              comments(first: 100) { nodes { databaseId author { login } body } }
            }
          }
        }
      }
    }' --jq "$2"
}

open='.data.repository.pullRequest.reviewThreads.nodes[] | select(.isResolved | not)'

case "${1:-}" in
  list)
    threads "$2" "$open"' | [.id, (.comments.nodes[0].databaseId | tostring), "\(.path):\(.line // "outdated")", (.comments.nodes[0].body | [scan("\\*\\*([^*]{12,})\\*\\*")] | (.[1] // .[0] // [""]) | .[0])] | @tsv'
    ;;
  show)
    threads "$2" "$open"' | "### \(.path):\(.line // "outdated")  thread \(.id)\n" + ([.comments.nodes[] | "[\(.author.login), comment \(.databaseId)]\n\(.body)"] | join("\n---\n")) + "\n"'
    ;;
  count)
    threads "$2" '[.data.repository.pullRequest.reviewThreads.nodes[] | select(.isResolved | not)] | length' | awk '{ total += $1 } END { print total + 0 }'
    ;;
  body)
    gh pr view "$2" --json reviews --jq '[.reviews[] | select(.author.login == "coderabbitai")] | last | "review of \(.commit.oid[0:7]), \(.submittedAt)\n\n\(.body)"'
    ;;
  reply)
    gh api "repos/$repo/pulls/$2/comments/$3/replies" -f body="$4" --jq .html_url
    ;;
  resolve)
    shift
    for thread in "$@"; do
      gh api graphql -f id="$thread" -f query='
        mutation($id: ID!) { resolveReviewThread(input: { threadId: $id }) { thread { isResolved } } }' \
        --jq '"resolved: \(.data.resolveReviewThread.thread.isResolved)"'
    done
    ;;
  *)
    sed -n '3,12p' "$0" | sed 's/^# \{0,1\}//'
    exit 2
    ;;
esac
