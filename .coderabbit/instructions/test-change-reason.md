---
id: test-change-reason
name: Test change has a reason
paths:
  - "**"
---

Flag as a critical issue a changed or deleted line of an existing test's expected value, assertion or golden file when the pull request description has no `Test change:` line explaining, with a derivation, why the old value was wrong. "Matches the new output" is not a reason. Adding new tests never needs the line.
