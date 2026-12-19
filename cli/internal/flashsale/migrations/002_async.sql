ALTER TABLE orders
  ADD COLUMN IF NOT EXISTS expires_at timestamptz,
  ADD COLUMN IF NOT EXISTS bucket integer,
  ADD COLUMN IF NOT EXISTS unit bigint,
  ADD COLUMN IF NOT EXISTS dedupe boolean NOT NULL DEFAULT false,
  ADD COLUMN IF NOT EXISTS cancel_reason text,
  ADD COLUMN IF NOT EXISTS refund_id text;

CREATE UNIQUE INDEX IF NOT EXISTS orders_dedupe_key ON orders (key) WHERE dedupe;
CREATE INDEX IF NOT EXISTS orders_pending_expiry ON orders (expires_at)
  WHERE status = 'pending' AND expires_at IS NOT NULL;

CREATE TABLE IF NOT EXISTS units (
  sku text, id bigint, status text NOT NULL CHECK (status IN ('free','reserved','sold')),
  order_id bigint, PRIMARY KEY (sku, id)
);
CREATE INDEX IF NOT EXISTS units_free ON units (sku, id) WHERE status = 'free';

CREATE TABLE IF NOT EXISTS stock_buckets (
  sku text, bucket integer, stock bigint NOT NULL, PRIMARY KEY (sku, bucket)
);

CREATE TABLE IF NOT EXISTS outbox (
  id bigserial PRIMARY KEY, order_id bigint NOT NULL, payload jsonb NOT NULL,
  created_at timestamptz NOT NULL DEFAULT clock_timestamp(), sent_at timestamptz
);
CREATE INDEX IF NOT EXISTS outbox_unsent ON outbox (id) WHERE sent_at IS NULL;

DO $$ BEGIN IF EXISTS (SELECT FROM pg_roles WHERE rolname = 'failcraft_app') THEN
  GRANT SELECT, INSERT, UPDATE, DELETE ON units, stock_buckets, outbox TO failcraft_app;
  GRANT USAGE, SELECT ON SEQUENCE outbox_id_seq TO failcraft_app;
END IF; END $$;
