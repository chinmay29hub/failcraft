ALTER TABLE orders ADD COLUMN IF NOT EXISTS stock_restored_at timestamptz;

CREATE INDEX IF NOT EXISTS orders_expired_stock_unrestored ON orders (id)
  WHERE status = 'cancelled' AND cancel_reason = 'expired' AND stock_restored_at IS NULL;
