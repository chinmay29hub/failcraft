package reconciler

import (
	"encoding/json"
	"errors"
	"fmt"
)

type Config struct {
	BoxID      string          `json:"box_id"`
	Reconciler json.RawMessage `json:"reconciler"`
	Orders     StoreLink       `json:"orders"`
	Stock      *StockLink      `json:"stock"`
	Payment    *PaymentLink    `json:"payment"`
}

type StoreLink struct {
	BoxID    string `json:"box_id"`
	Strategy string `json:"strategy"`
}

type StockLink struct {
	BoxID    string `json:"box_id"`
	Kind     string `json:"kind"`
	Strategy string `json:"strategy"`
}

type PaymentLink struct {
	BoxID     string `json:"box_id"`
	TimeoutMS uint32 `json:"timeout_ms"`
}

type policy struct {
	IntervalMS     uint32 `json:"interval_ms"`
	RepairStock    bool   `json:"repair_stock"`
	RepairPayments bool   `json:"repair_payments"`
	SettleAfterMS  uint32 `json:"settle_after_ms"`
}

func parseConfig(cfg Config) (policy, error) {
	var p policy
	if err := json.Unmarshal(cfg.Reconciler, &p); err != nil {
		return policy{}, fmt.Errorf("decode reconciler policy: %w", err)
	}
	switch {
	case cfg.BoxID == "" || cfg.Orders.BoxID == "" || p.IntervalMS == 0:
		return policy{}, errors.New("reconciler requires a box ID, an order store and a positive interval")
	case p.RepairStock && (cfg.Stock == nil || cfg.Stock.Kind != "cache_kv"):
		return policy{}, errors.New("stock repair requires a Valkey stock link")
	case p.RepairPayments && cfg.Payment == nil:
		return policy{}, errors.New("payment repair requires a payment provider link")
	case cfg.Stock != nil && cfg.Stock.Kind != "postgres" && cfg.Stock.Kind != "cache_kv":
		return policy{}, errors.New("reconciler stock kind must be postgres or cache_kv")
	case cfg.Stock != nil && cfg.Stock.Kind == "postgres" && cfg.Stock.BoxID != cfg.Orders.BoxID:
		return policy{}, errors.New("payment repair requires SQL orders and stock in the same database")
	}
	return p, nil
}
