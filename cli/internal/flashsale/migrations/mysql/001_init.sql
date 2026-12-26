-- MySQL dialect of migrations/001_init.sql, 002_async.sql (the columns the MySQL store uses) and 003. Same tables and columns.
-- InnoDB has no partial index, so the per-buyer slot is unique through a generated column that is NULL once cancelled.
CREATE TABLE IF NOT EXISTS skus (id varchar(64) PRIMARY KEY, stock bigint NOT NULL, stock_initial bigint NOT NULL,
  version bigint NOT NULL DEFAULT 0, per_user_limit int) ENGINE=InnoDB;
CREATE TABLE IF NOT EXISTS orders (id bigint AUTO_INCREMENT PRIMARY KEY, req bigint NOT NULL, attempt int NOT NULL,
  buyer int NOT NULL, sku varchar(64) NOT NULL, qty int NOT NULL CHECK (qty > 0), `key` varchar(128) NOT NULL, slot int,
  status varchar(16) NOT NULL CHECK (status IN ('pending','confirmed','cancelled')),
  read_stock bigint, wrote_stock bigint, read_at datetime(6), wrote_at datetime(6),
  created_at datetime(6) NOT NULL DEFAULT CURRENT_TIMESTAMP(6), confirmed_at datetime(6), cancelled_at datetime(6), payment_id varchar(128),
  expires_at datetime(6), cancel_reason varchar(64), refund_id varchar(128), stock_restored_at datetime(6),
  live_slot int GENERATED ALWAYS AS (IF(status <> 'cancelled', slot, NULL)) STORED,
  UNIQUE KEY orders_buyer_slot (buyer, sku, live_slot)) ENGINE=InnoDB;
CREATE TABLE IF NOT EXISTS idempotency_keys (`key` varchar(128) PRIMARY KEY, status varchar(16) NOT NULL CHECK (status IN ('in_flight','done')),
  http_status int, body json, created_at datetime(6) NOT NULL DEFAULT CURRENT_TIMESTAMP(6)) ENGINE=InnoDB;
