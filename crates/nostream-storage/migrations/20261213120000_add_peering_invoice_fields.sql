ALTER TABLE invoices
    ADD COLUMN purpose text,
    ADD COLUMN term_amount_msats bigint,
    ADD COLUMN term_period_seconds integer;

-- Existing rows predate the purpose column. v4 has no subscription plans yet, so every
-- pre-existing invoice is an admission invoice.
UPDATE invoices SET purpose = 'admission' WHERE purpose IS NULL;

ALTER TABLE invoices
    ALTER COLUMN purpose SET DEFAULT 'admission',
    ALTER COLUMN purpose SET NOT NULL;

ALTER TABLE invoices
    ADD CONSTRAINT invoices_purpose_check
    CHECK (purpose = ANY (ARRAY['admission'::text, 'subscription'::text, 'peering'::text]));

CREATE INDEX idx_invoices_purpose_status ON invoices (purpose, status);

-- A peering invoice is paid by another relay, not by a user, so it must not credit a user
-- balance. This is the capture's `purpose <> 'peering'` arm.
CREATE OR REPLACE FUNCTION confirm_invoice(
    invoice_id TEXT,
    amount_received BIGINT,
    confirmation_date TIMESTAMP WITHOUT TIME ZONE
)
RETURNS INTEGER
LANGUAGE plpgsql
AS $$
DECLARE
  payee BYTEA;
  confirmed_date TIMESTAMP WITHOUT TIME ZONE;
  invoice_unit TEXT;
  invoice_purpose TEXT;
BEGIN
  PERFORM ASSERT_SERIALIZED();

  SELECT "pubkey", "confirmed_at", "unit", "purpose"
    INTO payee, confirmed_date, invoice_unit, invoice_purpose
    FROM "invoices"
    WHERE id = invoice_id;

  IF confirmed_date IS NULL THEN
      UPDATE invoices
      SET
        "confirmed_at" = confirmation_date,
        "amount_paid" = amount_received,
        "updated_at" = now_utc()
      WHERE id = invoice_id;

      IF invoice_purpose <> 'peering' THEN
        IF invoice_unit = 'sats' THEN
          UPDATE users SET balance = balance + amount_received * 1000 WHERE "pubkey" = payee;
        ELSIF invoice_unit = 'msats' THEN
          UPDATE users SET balance = balance + amount_received WHERE "pubkey" = payee;
        ELSIF invoice_unit = 'btc' THEN
          UPDATE users SET balance = balance + amount_received * 100000000 * 1000 WHERE "pubkey" = payee;
        END IF;
      END IF;
  END IF;
  RETURN 0;
END;
$$;
