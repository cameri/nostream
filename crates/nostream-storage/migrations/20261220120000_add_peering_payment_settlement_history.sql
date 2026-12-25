ALTER TABLE peering_payments
    ADD COLUMN settled_invoice_ids text[] NOT NULL DEFAULT '{}';
