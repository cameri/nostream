# Review rules: where they live and how they die

Two review bots run on every pull request into this repository. This folder configures one of
them (Greptile); `.coderabbit.yaml` at the root configures the other.

**The rules belong to the bots, not to us.** A rule in this folder costs a Greptile token, not
one of ours, and a rule that stops earning its place can be switched off without touching code.

## The four entries in `config.json`

| id | severity | evidence it exists | retire when |
|---|---|---|---|
| `closing-keyword-inert` | low | #1328 and #1187 were both fixed by merged PRs and stayed open, because `Closes` does nothing against a non-default base | the repository starts merging into a default branch |
| `changeset-empty-frontmatter` | low | every PR into `rewrite/main` carries one empty changeset; `CLAUDE.md` states the rule and `Changeset Required` enforces it | the release plan starts deriving versions from changeset frontmatter |
| `docs-need-no-tests` | low | docs PRs (#1338, #1359, this one) drew test-coverage findings for prose | a docs change starts shipping executable code |
| `config-files-0600` | high | #1187 (audit log created 0644) and its fix #1365, plus `crates/nostream-config/src/store.rs` | the daemon stops writing under a config directory |

## Adding an entry

Only when the same class of finding has reached us **three times** and is not already enforced by
a test, a linter or a CI gate. The entry must name, in this table, the evidence for it and the
event that deletes it. A rule with no retire condition does not go in.

## Removing an entry

Delete its object from `config.json` and its row from this table in the same commit. To withdraw a
rule for one directory while keeping it everywhere else, add its `id` to that directory's
`disabledRules` in a nested `.greptile/config.json`; every rule here has an `id` for that reason.

## What is not here

Dashboard rules live in the Greptile app, not in this repository, and cannot be reviewed or
deleted from here. Export them from the review settings page when auditing, or they stay invisible.

CodeRabbit's rules live in `.coderabbit.yaml`. It is deliberately kept to a profile and path
instructions, with no rule list of its own: the same rule in two prompts doubles the noise rather
than the coverage.

## Removed

| id | why it went | when |
|---|---|---|
| `unwrap-in-tests` | Never earned its place: no repeated finding motivated it, and the clippy gate already fails a test file that lacks an allowance, so the rule could only suppress a true positive or argue about where the allowance lives. Two review rounds on it, both of them arguing about Rust lint scope rather than about the code. | 2026-12-04, on its own pull request |
