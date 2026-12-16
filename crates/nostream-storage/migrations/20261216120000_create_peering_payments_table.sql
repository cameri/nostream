CREATE TABLE peering_payments (
    peer_pubkey bytea NOT NULL,
    direction text NOT NULL DEFAULT 'sell'
        CHECK (direction IN ('sell', 'buy')),
    status text NOT NULL DEFAULT 'unpaid'
        CHECK (status IN ('unpaid', 'invoiced', 'active', 'renewal_pending', 'lapsed')),
    current_invoice_id text,
    renewal_invoice_id text,
    period_start timestamptz,
    period_end timestamptz,
    term_amount_msats bigint,
    term_period_seconds integer,
    last_settled_invoice_id text,
    last_settled_at timestamptz,
    last_checked_at timestamptz,
    last_error text,
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (peer_pubkey, direction)
);

CREATE INDEX idx_peering_payments_status_period_end
    ON peering_payments (status, period_end);
