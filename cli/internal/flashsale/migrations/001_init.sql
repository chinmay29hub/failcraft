CREATE TABLE IF NOT EXISTS skus (id text PRIMARY KEY, stock bigint NOT NULL, stock_initial bigint NOT NULL,
  version bigint NOT NULL DEFAULT 0, per_user_limit integer);
CREATE TABLE IF NOT EXISTS orders (id bigserial PRIMARY KEY, req bigint NOT NULL, attempt integer NOT NULL,
  buyer integer NOT NULL, sku text NOT NULL, qty integer NOT NULL CHECK (qty > 0), key text NOT NULL, slot integer,
  status text NOT NULL CHECK (status IN ('pending','confirmed','cancelled')),
  read_stock bigint, wrote_stock bigint, read_at timestamptz, wrote_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT clock_timestamp(), confirmed_at timestamptz, cancelled_at timestamptz, payment_id text);
CREATE UNIQUE INDEX IF NOT EXISTS orders_buyer_slot ON orders (buyer, sku, slot) WHERE slot IS NOT NULL AND status <> 'cancelled';
CREATE TABLE IF NOT EXISTS idempotency_keys (key text PRIMARY KEY, status text NOT NULL CHECK (status IN ('in_flight','done')),
  http_status integer, body jsonb, created_at timestamptz NOT NULL DEFAULT clock_timestamp());
DO $$ BEGIN IF EXISTS (SELECT FROM pg_roles WHERE rolname = 'failcraft_app') THEN
  GRANT SELECT, INSERT, UPDATE, DELETE ON skus, orders, idempotency_keys TO failcraft_app;
  GRANT USAGE, SELECT ON SEQUENCE orders_id_seq TO failcraft_app;
END IF; END $$;
