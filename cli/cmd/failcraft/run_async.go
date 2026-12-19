package main

import (
	"encoding/json"
	"fmt"
	"net/url"

	"github.com/chinmay29hub/failcraft/cli/internal/faults"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func asyncRunDeps(d flashsale.Design, svcs []stack.Service, endpoints map[string]map[int]string, secrets stack.Secrets, fx *faults.Executor) (*realrun.AsyncStores, []realrun.JobEndpoint, error) {
	layout, buckets := flashsale.StockLayout(d)
	opts := &realrun.AsyncStores{Layout: layout, Buckets: buckets}
	var jobs []realrun.JobEndpoint
	address := func(id string, port int) (string, error) {
		host := endpoints[id][port]
		if host == "" {
			return "", fmt.Errorf("%s has no published port %d: check that the stack is up", id, port)
		}
		return host, nil
	}
	for _, svc := range svcs {
		switch svc.Kind {
		case "worker", "outbox_relay", "reservation_expiry", "reconciler":
			host, err := address(svc.Name, servicePort)
			if err != nil {
				return nil, nil, err
			}
			jobs = append(jobs, realrun.JobEndpoint{Name: svc.Name, URL: "http://" + host})
			if svc.Kind == "outbox_relay" {
				opts.RelayBox = svc.Box
			}
		case "connection_pooler":
			host, err := address(svc.Name, postgresPort)
			if err != nil {
				return nil, nil, err
			}
			dsn := url.URL{
				Scheme: "postgres", User: url.UserPassword("failcraft_app", secrets.PGApp),
				Host: host, Path: "/failcraft", RawQuery: "sslmode=disable",
			}
			opts.PoolerBox, opts.Pooler = svc.Box, &flashsale.PgBouncerAdmin{DSN: dsn.String()}
		}
	}
	for _, box := range d.Boxes {
		if box.Kind != "queue_stream" {
			continue
		}
		host, err := address(box.ID, 15672)
		if err != nil {
			return nil, nil, err
		}
		var raw struct {
			Broker struct {
				DeadLetter bool `json:"dead_letter"`
			} `json:"broker"`
		}
		if err := json.Unmarshal(box.Raw, &raw); err != nil {
			return nil, nil, err
		}
		opts.QueueBox, opts.Queue, opts.DeadLetter = box.ID, box.ID, raw.Broker.DeadLetter
		opts.Rabbit = &flashsale.RabbitAdmin{BaseURL: "http://" + host, User: "failcraft", Password: secrets.RabbitMQ}
	}
	var proxies flashsale.ValkeyProxies
	if fx != nil && fx.Toxi != nil {
		proxies = fx.Toxi
	}
	valkey, lag, jitter, err := flashsale.ManagedValkey(d, endpoints, secrets.Valkey, proxies)
	if err != nil {
		return nil, nil, err
	}
	opts.Valkey, opts.ValkeyLagMS, opts.ValkeyJitterMS = valkey, lag, jitter
	if layout == flashsale.LayoutRow && len(jobs) == 0 && opts.Rabbit == nil && opts.Pooler == nil && valkey == nil {
		return nil, nil, nil
	}
	return opts, jobs, nil
}
