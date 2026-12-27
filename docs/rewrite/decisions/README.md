# Decision records

ADRs live in this directory as `NNNN-<slug>.md`, numbered from `0001`. Decision ids (`D<n>`)
are allocated in order across all ADRs; each ADR's Decisions section names the ids it takes.

**Allocation rule:** a job reserves its ADR number before its branch is cut; the reservation
names the job and lives here. A later row whose number moves updates this index in the same
commit.

## Reservations

| number | job | file |
|---|---|---|
| 0024 | job 057 | `0024-frame-queue-bytes` |
| 0025 | job 058 | `0025-mcp-debug-log-redaction` |
| 0026 | job 059 | `0026-eose-admission-metrics` |
| 0027 | job 063 | `0027-admin-limiter-fail-closed` |
| 0028 | job 064 | `0028-login-verification-wait` |
| 0029 | job 062 | `0029-rate-limiter-per-prefix-bound` |
| 0030 | job 066 | `0030-nip05-egress-embedding-forms` |
| 0031 | job 073 | `0031-membership-list-state-change-guard` |
| 0032 | job 075 | `0032-typed-schema-beside-a-failing-walk` |
| 0033 | job 077 | `0033-membership-list-republish-after-a-keyless-revoke` |
| 0034 | job 078 | `0034-test-support-and-live-fanout` |
| 0035 | job 080 | `0035-admin-doors-run-the-composition` |
| 0036 | job 082 | `0036-enqueue-the-paid-notification-before-the-publish` |
| 0037 | job 090 | `0037-inmemory-doubles-unified` |
| 0038 | job 094 | `0038-per-address-frame-memory-share` |
| 0039 | issue #975 | `0039-vanish-publish-race` |
