# Peering identity and the seller ledger

Relay peering lets one relay serve feeds to another. Before any feed exists, each
side must be able to prove which relay it is: a URL is an address, not an
identity. Nostream uses NIP-42 AUTH signed with the relay's own keypair for that
proof, and a configured pubkey list for trust.

This document covers relay identity and the v4 paid-peering seller ledger
contract. Feed treatment, sync, on-demand requests, invoice delivery, access
enforcement and the admin console build on it; the seller-ledger storage,
idempotent settlement transition and operator read below are implemented in
`nostream-storage`.

## Relay keypair

The relay already has a signing key:

- `RELAY_PRIVATE_KEY` (hex), when set, wins.
- Otherwise the key is derived from `SECRET`.
- `SECRET` and `RELAY_PRIVATE_KEY` are environment variables, documented in
  [CONFIGURATION.md](../CONFIGURATION.md#environment-variables). The private key
  is never written to `settings.yaml` and never sent to another relay.

`info.self` is optional and gates kind 28935 invite requests: when set it must
match the key the relay actually signs with, and when it does not those requests
are disabled. It is not what NIP-11 publishes — the document's `self` is always
the relay's derived signing pubkey, read from the daemon's status document, and
absent while that document is missing or stale. Run:

```bash
nostream info
```

to print the relay's derived `self` pubkey. Back up `SECRET` (or
`RELAY_PRIVATE_KEY`) like any other credential; losing it changes the relay's
identity and invalidates peers that trust the old pubkey.

## Configuring peers

Peers are configured by pubkey, with the URL used to reach them outbound:

```yaml
peering:
  enabled: true
  # ... this relay's own advertisement (contact, endpoint, scopes, terms) ...
  peers:
    - pubkey: 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
      relayUrl: wss://peer.example.com
      enabled: true
    - pubkey: npub1...
      relayUrl: wss://archive.example.com
```

`pubkey` accepts hex or `npub1...`. `enabled` defaults to true. Duplicate pubkeys
are rejected by settings validation, including the same key written once as hex
and once as an `npub`. `relayUrl` is also the value used for the NIP-42 `relay`
tag, so its host must match the peer's advertised `info.relay_url`; connect to a
relay through a hostname it does not advertise and AUTH will be rejected.

`peering.enabled` controls the NIP-11 advertisement. `peering.peers` is the
trust list and is independent of it: a relay can keep configured peers while its
advertisement is turned off.

## Inbound: recognizing a peer

1. The relay sends `["AUTH", "<challenge>"]` when a WebSocket connects.
2. The peer sends `["AUTH", <kind 22242 event>]` with `relay` and `challenge`
   tags, signed by its relay key.
3. `AuthMessageHandler` verifies the event id, signature, timestamp window,
   challenge, and relay-URL domain match.
4. If verification succeeds, the authenticated pubkey is added to the
   connection's NIP-42 session.
5. If that pubkey is an enabled `peering.peers` entry, the connection is marked
   as a peer. The peer pubkey is attached to the ephemeral connection state.

Peer status is cleared when the NIP-42 session expires or the socket closes.
Any other pubkey — including a valid signature from an unconfigured relay — is
authenticated as an ordinary client and receives no peer recognition.

## Outbound: authenticating to a peer

`authenticateToPeeringRelay` connects to a peer, waits for its AUTH challenge,
builds the same kind 22242 event with this relay's keypair, sends it, and
resolves only after the peer answers `OK true`. The returned socket is open and
authenticated for the caller to use for a feed or negentropy session. This
proves our identity to the peer; it does not verify the peer's identity in
return.

Only the public half of the keypair is ever visible on the wire. Inbound AUTH is
verified by `AuthMessageHandler`: event id, signature, timestamp, challenge, and
relay host. Outbound AUTH proves this relay's identity to the peer; it does not
authenticate the remote relay, because NIP-42 is a client-to-relay proof. The
remote relay's identity is established separately by the configured
`peering.peers` pubkey (and, in later phases, by discovery and owner
attestation).

## Paid peering: seller ledger and access contract

The seller side of paid peering records what a peer bought, which invoice is
open, and the window in which its paid access runs. The storage layer owns the
rows and the operator read; invoice creation/delivery, feed enforcement and the
lifecycle worker are later slices over the same contract.

### Terms and peering invoices

A peering configuration with no positive term is settlement-free. A paid
configuration has one positive term in the NIP-11 fee-object shape
(`peering.terms`: `amount`, `unit`, `period`), and the seller snapshots that term
on the invoice and the ledger row.

A peering invoice is an `invoices` row with:

- `purpose = 'peering'`;
- `term_amount_msats`: the amount expected for one period;
- `term_period_seconds`: the number of seconds one paid period buys.

Existing invoice rows read as `purpose = 'admission'` with absent terms. The
Postgres migration backfills current rows that way, and LMDB records written
before the fields existed decode with the same defaults.

Confirming a peering invoice records `confirmed_at` and `amount_paid` once and
never credits a user balance. Confirmation is first-wins: repeating it with a
different amount or timestamp leaves the original confirmation in place, so a
redelivered callback cannot change the receipt or credit a user twice.

### Ledger row and states

`peering_payments` stores one row per `(peer_pubkey, direction)`. The seller
reads and writes `direction = 'sell'`; `direction = 'buy'` is reserved for the
buying side. A row carries:

| Field | Meaning |
|---|---|
| `peer_pubkey`, `direction` | Relationship identity; the composite primary key |
| `status` | `unpaid`, `invoiced`, `active`, `renewal_pending` or `lapsed` |
| `current_invoice_id`, `renewal_invoice_id` | Open initial and renewal invoices, when issued |
| `period_start`, `period_end` | The paid access window |
| `term_amount_msats`, `term_period_seconds` | The term snapshot used to invoice/settle the relationship |
| `last_settled_invoice_id`, `last_settled_at` | The last invoice applied and when it settled |
| `settled_invoice_ids` | Every invoice id already applied for settlement deduplication, oldest first; empty on rows written before settlement history existed |
| `last_checked_at`, `last_error` | Last processor check and its recorded failure |
| `created_at`, `updated_at` | Row timestamps |

Postgres indexes `(status, period_end)`. LMDB keeps the same seller sweep in the
`peering_payments_by_status_period_end` database, holding only `sell` rows in
`active` or `renewal_pending` with a non-null `period_end`, keyed by
`period_end ‖ peer_pubkey`. Both stores page ended periods in that order and
resume strictly after a `(period_end, peer_pubkey)` cursor. LMDB stores
peering-payment values with settlement history at row format version 2 and rows
with empty history at version 1; its decoder reads both versions, including
version-1 rows written before settlement history existed. An older binary that
accepts only version 1 can still read empty-history rows, but refuses a
version-2 value before `save` can rewrite the row without `settled_invoice_ids`,
so rolling back the binary cannot silently empty the history.

The ledger transition contract is:

- **Issued:** `ensure_row` creates an `unpaid` sell row idempotently. Issuing an
  initial invoice records `current_invoice_id`, the term snapshot and
  `invoiced`; issuing a renewal before the current period ends records
  `renewal_invoice_id` and `renewal_pending` without moving `period_end` yet.
- **Settled:** `PeeringPaymentRepository::settle_invoice` atomically applies a
  paid invoice to the seller row: it records `last_settled_invoice_id` and
  `last_settled_at`, appends the invoice id to `settled_invoice_ids`, sets
  `period_start`/`period_end`, clears only an open invoice pointer that names
  the settled invoice, and preserves any pointer naming a different outstanding
  invoice. The row becomes `active`, or stays `renewal_pending` when a different
  renewal invoice pointer remains. A still-running period extends from its
  existing `period_end`; a lapsed or first period starts at the settlement time.
  A new period ends at `period_start + term_period_seconds`.
  `last_settled_invoice_id` is summary metadata for the latest settlement;
  `settled_invoice_ids` is the complete deduplication record.
- **Idempotent replay:** `settle_invoice` checks `settled_invoice_ids` (and the
  summary `last_settled_invoice_id` for rows written before history existed)
  before extending the period, returning `Duplicate` with the row unchanged when
  that invoice was already applied. A duplicate settlement — including replaying
  an older invoice A after a newer invoice B settled (A → B → A) — does not
  extend the period again. An already-confirmed invoice keeps its first
  `confirmed_at`/`amount_paid` and a peering settlement never credits a user
  balance. On a row written before history existed, only the latest summary id
  was recorded; an invoice older than that displaced summary cannot be
  recognized as a replay, so the full replay guarantee covers ids recorded in
  `settled_invoice_ids` and the legacy summary id.
- **Underpaid:** a payment below `term_amount_msats` returns `Underpaid`, records
  `last_error` as `underpaid: received <paid> of <term> msats`, and does not
  activate access or set a paid period.
- **Expired or lapsed:** an expired open invoice clears its pointer and records
  the failure; an ended paid period moves to `lapsed`, clears the open pointers
  and ends feed access. A lapsed peer loses feed reads but keeps its stored data
  and sync state.

### Access contract

For a paid peering configuration, feed access is allowed only while the peer's
seller row is `active` or `renewal_pending` and `period_end` is in the future. A
row whose `period_end` has passed is denied even if the lifecycle sweep has not
marked it `lapsed` yet. `unpaid`, `invoiced` and `lapsed` are denied. A peer can
still authenticate and request its invoice while denied access; denial affects
feed `REQ`, `COUNT` and NIP-77, not its ability to become current. With no paid
term the relationship is `free` and has no seller-ledger requirement.

### Operator read

`PeeringPaymentRepository::list` is the seller-ledger operator read. It returns
the seller-side rows in `peer_pubkey` order in one store query; each row carries
the peer, term amount/period snapshot, period start/end, status, current and
renewal invoice ids, last error and settlement/check metadata from
`peering_payments` alone, with no join to `invoices` and no in-memory merge. For
one relationship, `find_by_peer` returns the same row; `find_due_for_renewal`
and `find_period_ended` return cursor-paged rows ordered by `(period_end,
peer_pubkey)`.

For a retained LMDB store after a binary rollback, `nostream-cli peering ledger --data-dir
<store-root>` (optionally `--json`) is the read-only seller-ledger inspector. It opens the
retained store through `LmdbBackend::open_existing`, reads both version-1 empty-history rows
and version-2 rows with `settled_invoice_ids` intact, and writes no rows; it works with the
relay stopped and does not require the older binary or a writable store open.

Postgres and LMDB return the same rows, ordering and state transitions. On
Postgres the backend-managed `PostgresBackend::settle_invoice` runs in a
serializable transaction with a locked seller row and retries SQLSTATE 40001 a
bounded number of times (three attempts), so two overlapping settlements of the
same invoice resolve to one `Applied` and one `Duplicate` rather than failing a
callback; if all attempts fail a serialization conflict, it returns the error and
the caller must retry. The caller-managed `PostgresTransaction::settle_invoice`
does not retry at all: a serialization conflict returns an error and the caller
must retry the whole caller-managed transaction. On LMDB the operator read and
ledger writes work without an external database; the writer itself is initialized
through the store open, and `lock_by_peer` remains unimplemented because LMDB has
no transaction spanning separate calls (see
`docs/rewrite/decisions/0011-lmdb-backend.md`).

### Migration compatibility

The Postgres peering migrations apply both to an empty database and to a
database carrying the previous schema. Applying them to the previous schema
backfills existing invoices as `purpose = 'admission'` with absent terms,
replaces `confirm_invoice` so an admission payment still credits its payee while
a peering invoice does not, creates `peering_payments` with its primary key,
checks and `(status, period_end)` index, and adds its append-only
`settled_invoice_ids` settlement history with an empty default for old rows. The
Postgres-to-LMDB migration carries
`peering_payments` as one of its ten tables, preserving the primary rows and
rebuilding the seller sweep index.
