package main

import (
	"context"
	"encoding/json"
	"fmt"
	"net/url"
	"slices"
	"strings"
	"time"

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
		case "worker", "outbox_relay", "reservation_expiry", "reconciler", "order_saga":
			if svc.Kind == "outbox_relay" && slices.ContainsFunc(d.Boxes, func(b flashsale.Box) bool { return b.ID == svc.Box && flashsale.IsCDCRelay(b) }) { // no admin API: the run stops and recreates it
				name := svc.Name
				if fx != nil && fx.Kube != nil { // Debezium has no admin API either: scale its Deployment to 0 and back
					c := fx.Kube
					opts.CDC = &realrun.CDC{Box: svc.Box,
						Stop:     func(ctx context.Context) error { return c.ScaleDeployment(ctx, name, 0, time.Minute) },
						Recreate: func(ctx context.Context) error { return c.ScaleDeployment(ctx, name, 1, kubeReady) }}
					continue
				}
				if fx == nil {
					return nil, nil, fmt.Errorf("%s: a cdc relay needs the Docker or Kubernetes executor", svc.Name)
				}
				opts.CDC = &realrun.CDC{Box: svc.Box,
					Stop: func(ctx context.Context) error { return fx.Docker.ComposeKill(ctx, fx.Project, name) },
					Recreate: func(ctx context.Context) error {
						if err := fx.Docker.ComposeRemove(ctx, fx.Project, name); err != nil {
							return err
						}
						return fx.Docker.ComposeUp(ctx, fx.Project, "", nil, name)
					}}
				continue
			}
			host, err := address(svc.Name, servicePort)
			if err != nil {
				return nil, nil, err
			}
			if !strings.Contains(host, "://") { // the k8s target gives the API-proxy URL
				host = "http://" + host
			}
			jobs = append(jobs, realrun.JobEndpoint{Name: svc.Name, URL: host})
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
		var raw struct {
			Broker struct {
				Kind       string `json:"kind"`
				DeadLetter bool   `json:"dead_letter"`
			} `json:"broker"`
		}
		if err := json.Unmarshal(box.Raw, &raw); err != nil {
			return nil, nil, err
		}
		opts.QueueBox, opts.Queue, opts.DeadLetter = box.ID, box.ID, raw.Broker.DeadLetter
		if raw.Broker.Kind == "rabbitmq" {
			host, err := address(box.ID, 15672)
			if err != nil {
				return nil, nil, err
			}
			opts.Rabbit = &flashsale.RabbitAdmin{BaseURL: "http://" + host, User: "failcraft", Password: secrets.RabbitMQ}
			continue
		}
		host, err := address(box.ID, flashsale.QueuePort(raw.Broker.Kind))
		if err != nil {
			return nil, nil, err
		}
		switch raw.Broker.Kind {
		case "kafka":
			opts.Broker = &flashsale.KafkaAdmin{Addr: host}
		case "nats":
			opts.Broker = &flashsale.NATSAdmin{URL: (&url.URL{Scheme: "nats", User: url.UserPassword("failcraft", secrets.RabbitMQ), Host: host}).String()}
		case "redis_streams":
			opts.Broker = &flashsale.StreamsAdmin{Addr: host, Password: secrets.Valkey}
		case "sqs":
			opts.Broker = &flashsale.SQSAdmin{Endpoint: "http://" + host}
		default:
			return nil, nil, fmt.Errorf("box %s: broker %q has no real-mode implementation", box.ID, raw.Broker.Kind)
		}
	}
	var proxies flashsale.ValkeyProxies
	if fx != nil && fx.Toxi != nil {
		proxies = fx.Toxi
	}
	kv, lag, jitter, err := flashsale.ManagedKV(d, endpoints, secrets.Valkey, proxies)
	if err != nil {
		return nil, nil, err
	}
	valkey, _ := kv.(*flashsale.Valkey)
	if valkey == nil {
		opts.KV = kv
	}
	opts.Valkey, opts.ValkeyLagMS, opts.ValkeyJitterMS = valkey, lag, jitter
	if layout == flashsale.LayoutRow && len(jobs) == 0 && opts.Rabbit == nil && opts.Broker == nil && opts.Pooler == nil && kv == nil {
		return nil, nil, nil
	}
	return opts, jobs, nil
}
