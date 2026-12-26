package checkout

import (
	"context"
	"strings"
	"testing"
)

func TestDynamoRefusesPublicEndpoint(t *testing.T) {
	for _, ep := range []string{"https://dynamodb.us-east-1.amazonaws.com", "http://dynamodb.us-east-1.amazonaws.com", "http://8.8.8.8:8000", "http://example.com", ""} {
		if _, err := NewDynamoStock(ep, 1); err == nil {
			t.Errorf("%q was accepted", ep)
		}
	}
	for _, ep := range []string{"http://fc-toxiproxy:15432", "http://127.0.0.1:8000", "http://10.1.2.3:8000", "http://[::1]:8000"} {
		if _, err := NewDynamoStock(ep, 1); err != nil {
			t.Errorf("%q: %v", ep, err)
		}
	}
	// A refused endpoint makes no request: the constructor fails before any client exists.
}

func TestKVStoreDialectConfig(t *testing.T) {
	base := func(dialect, kind, strategy string) Config {
		c := Config{BoxID: "checkout", Replica: 1, StoreDialect: dialect,
			Store: StoreLink{BoxID: "kv", Kind: kind, Strategy: []byte(`{"kind":"` + strategy + `"}`)}}
		return c
	}
	for name, tc := range map[string]struct {
		cfg  Config
		want string // "" = valid
	}{
		"memcached kv_decr":       {base("memcached", "cache_kv", "kv_decr"), ""},
		"memcached lua":           {base("memcached", "cache_kv", "lua_reservation"), "kv_decr"},
		"kv_decr on valkey":       {base("", "cache_kv", "kv_decr"), "Memcached only"},
		"dynamodb conditional":    {base("dynamodb", "nosql", "conditional_update"), ""},
		"dynamodb naive":          {base("dynamodb", "nosql", "naive_rmw"), "conditional_update or bucketed"},
		"nosql without a dialect": {base("", "nosql", "conditional_update"), "DynamoDB Local only"},
	} {
		err := tc.cfg.validate()
		if tc.want == "" && err != nil && strings.Contains(err.Error(), "dialect") {
			t.Errorf("%s: %v", name, err)
		}
		if tc.want != "" && (err == nil || !strings.Contains(err.Error(), tc.want)) {
			t.Errorf("%s: error %v, want %q", name, err, tc.want)
		}
	}
}

func TestMemcachedReserveRejectsNonPositive(t *testing.T) {
	m := NewMemcachedStock("127.0.0.1:1", "success")
	defer m.Close()
	if _, err := m.Reserve(context.Background(), "s", 0); err == nil {
		t.Fatal("qty 0 accepted")
	}
}
