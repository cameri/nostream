---
---
chore(review): give the review bots the plan and put the rules where they are free

`docs/rewrite/plan.md` states the goal, the four cutover gates and the capabilities deliberately
out of scope until cutover; both bots are pointed at it, so an absent post-v4 capability reads as
out of scope rather than as a defect. The rules themselves live in `.greptile/`, five entries each
carrying the evidence for it and the event that retires it, and `.coderabbit.yaml` is kept to a
quiet profile and path instructions with no rule list of its own.
