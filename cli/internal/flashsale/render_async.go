package flashsale

import (
	"encoding/json"
	"fmt"
	"maps"
	"net"
	"slices"
	"strconv"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func replicationProxy(box string, replica int) string {
	return ProxyName("replication", box) + "-r" + strconv.Itoa(replica)
}

// ValkeyReplicas returns the configured asynchronous replica count.
func ValkeyReplicas(b Box) int {
	var raw struct {
		Replication struct {
			Kind     string `json:"kind"`
			Replicas int    `json:"replicas"`
		} `json:"replication"`
	}
	if err := json.Unmarshal(b.Raw, &raw); err == nil && raw.Replication.Kind == "async" {
		return raw.Replication.Replicas
	}
	return 0
}

func (r *renderer) valkey(b Box) ([]stack.Service, error) {
	return r.respServer(b, "valkey", "valkey-server", "valkey-cli")
}

// respServer renders a RESP key-value server and its replicas: Valkey, or Redis (same flags, its own image and binaries).
func (r *renderer) respServer(b Box, image, server, cli string) ([]stack.Service, error) {
	if r.o.Secrets.Valkey == "" {
		return nil, fmt.Errorf("box %s: %s credentials are required", b.ID, image)
	}
	command := `exec docker-entrypoint.sh ` + server + ` --requirepass "$VALKEY_PASSWORD" --maxmemory-policy noeviction --save "" --appendonly no`
	var out []stack.Service
	replicas := ValkeyReplicas(b)
	for i := 0; i <= replicas; i++ {
		name, args := b.ID, command
		var deps map[string]string
		if i > 0 {
			name += "-r" + strconv.Itoa(i-1)
			port := r.port[replicationProxy(b.ID, i-1)]
			args += " --replicaof " + toxiproxyName + " " + strconv.Itoa(port) + ` --masterauth "$VALKEY_PASSWORD"`
			deps = map[string]string{b.ID: healthy, toxiproxyName: started}
		}
		s, err := r.base(b, name, "cache_kv", image)
		if err != nil {
			return nil, err
		}
		s.Command = []string{"sh", "-ec", args}
		s.Env = map[string]string{"VALKEY_PASSWORD": r.o.Secrets.Valkey, "REDISCLI_AUTH": r.o.Secrets.Valkey}
		s.Ports = []int{6379}
		s.Health = &stack.Health{Test: []string{"CMD", cli, "ping"}, IntervalS: 1, TimeoutS: 3, Retries: 60}
		s.MemEstimateMiB, s.DependsOn = 64, deps
		out = append(out, s)
	}
	return out, nil
}

func (r *renderer) rabbitMQ(b Box) ([]stack.Service, error) {
	if r.o.Secrets.RabbitMQ == "" {
		return nil, fmt.Errorf("box %s: RabbitMQ credentials are required", b.ID)
	}
	s, err := r.base(b, b.ID, b.Kind, "rabbitmq")
	if err != nil {
		return nil, err
	}
	s.Env = map[string]string{"RABBITMQ_DEFAULT_USER": "failcraft", "RABBITMQ_DEFAULT_PASS": r.o.Secrets.RabbitMQ}
	s.Ports = []int{5672, 15672}
	s.Health = &stack.Health{Test: []string{"CMD", "rabbitmq-diagnostics", "-q", "ping"}, IntervalS: 5, TimeoutS: 3, Retries: 24}
	s.MemEstimateMiB = 400
	return []stack.Service{s}, nil
}

func (r *renderer) pooler(b Box) ([]stack.Service, error) {
	up, ok := r.link(b.ID, upstreamRole)
	if !ok || up.Kind != "postgres" {
		return nil, fmt.Errorf("box %s: connection_pooler needs a Postgres upstream", b.ID)
	}
	var raw struct {
		Mode          string `json:"mode"`
		PoolSize      uint32 `json:"pool_size"`
		MaxClientConn uint32 `json:"max_client_conn"`
	}
	if err := json.Unmarshal(b.Raw, &raw); err != nil {
		return nil, fmt.Errorf("box %s: %w", b.ID, err)
	}
	s, err := r.base(b, b.ID, b.Kind, "pgbouncer")
	if err != nil {
		return nil, err
	}
	s.Env = map[string]string{
		"DB_HOST": toxiproxyName, "DB_PORT": strconv.Itoa(r.port[ProxyName(upstreamRole, up.ID)]),
		"DB_NAME": "failcraft", "DB_USER": "failcraft_app", "DB_PASSWORD": r.o.Secrets.PGApp,
		"POOL_MODE": raw.Mode, "DEFAULT_POOL_SIZE": strconv.FormatUint(uint64(raw.PoolSize), 10),
		"MAX_CLIENT_CONN": strconv.FormatUint(uint64(raw.MaxClientConn), 10), "MAX_PREPARED_STATEMENTS": "200",
		"AUTH_TYPE": "scram-sha-256", "ADMIN_USERS": "failcraft_app", "SERVER_TLS_SSLMODE": "disable",
	}
	s.Ports = []int{5432}
	s.Health = &stack.Health{Test: []string{"CMD", "pg_isready", "-h", "127.0.0.1", "-p", "5432"}, IntervalS: 1, TimeoutS: 3, Retries: 60}
	s.DependsOn = map[string]string{toxiproxyName: started, up.ID: healthy}
	s.MemEstimateMiB = 32
	return []stack.Service{s}, nil
}

// isMySQLFamily reports a store (or the pooler in front of one) that speaks the MySQL wire: checkout then uses its
// mysql dialect.
func isMySQLFamily(b Box) bool {
	switch b.Kind {
	case "mysql":
		return true
	case "distributed_sql":
		return techOf(b) == "tidb" || techOf(b) == "vitess"
	case "connection_pooler":
		return techOf(b) == "proxysql"
	}
	return false
}

type checkoutStoreLink struct {
	BoxID     string          `json:"box_id"`
	Strategy  json.RawMessage `json:"strategy"`
	Isolation string          `json:"isolation"`
	Kind      string          `json:"kind,omitempty"`
}

type checkoutOrderLink struct {
	BoxID  string `json:"box_id"`
	Outbox bool   `json:"outbox"`
	Expiry bool   `json:"expiry"`
}

type queueConfig struct {
	BoxID  string          `json:"box_id"`
	Name   string          `json:"name"`
	Broker json.RawMessage `json:"broker"`
}

type orderConfig struct {
	BoxID    string `json:"box_id"`
	Strategy string `json:"strategy"`
}

type stockConfig struct {
	BoxID    string `json:"box_id"`
	Kind     string `json:"kind"`
	Strategy string `json:"strategy"`
}

type jobPaymentConfig struct {
	BoxID          string `json:"box_id"`
	TimeoutMS      uint32 `json:"timeout_ms"`
	Capture        string `json:"capture,omitempty"`
	CaptureAfterMS uint32 `json:"capture_after_ms,omitempty"`
}

type serviceLinks struct {
	env  map[string]string
	deps map[string]string
}

func newServiceLinks() serviceLinks {
	return serviceLinks{env: map[string]string{}, deps: map[string]string{toxiproxyName: started}}
}

func (r *renderer) sqlLink(links serviceLinks, role string, target Box, app string) {
	links.env["FAILCRAFT_DSN"] = r.storeDSN(role, target.ID, app)
	if r.o.Own == nil && r.o.OwnMySQL == nil {
		links.deps[target.ID] = healthy
	}
}

func (r *renderer) valkeyLink(links serviceLinks, b Box) {
	links.env["FAILCRAFT_VALKEY"] = r.proxyAddr(storeRole, b.ID)
	links.env["FAILCRAFT_VALKEY_PASSWORD"] = r.o.Secrets.Valkey
	links.deps[b.ID] = healthy
}

// kvDialect is the checkout's store_dialect for a KV stock: "" for Valkey and Redis.
func kvDialect(b Box) string {
	switch techOf(b) {
	case "memcached", "dynamodb":
		return techOf(b)
	}
	return ""
}

func (r *renderer) kvLink(links serviceLinks, b Box) {
	switch kvDialect(b) {
	case "memcached":
		links.env["FAILCRAFT_MEMCACHED"] = r.proxyAddr(storeRole, b.ID)
		links.deps[b.ID] = healthy
	case "dynamodb":
		links.env["FAILCRAFT_DYNAMODB"] = "http://" + r.proxyAddr(storeRole, b.ID)
		links.deps[b.ID] = healthy
	default:
		r.valkeyLink(links, b)
	}
}

func (r *renderer) queueLink(links serviceLinks, target Box, role string) (*queueConfig, error) {
	var raw struct {
		Broker json.RawMessage `json:"broker"`
	}
	if err := json.Unmarshal(target.Raw, &raw); err != nil || target.Kind != "queue_stream" || len(raw.Broker) == 0 {
		return nil, fmt.Errorf("box %s: %s needs a queue_stream with a broker", target.ID, role)
	}
	addr := r.proxyAddr(role, target.ID)
	// KEDA reads this URL from the keda namespace, where the short Service name does not resolve; the SQS client
	// accepts only a single-label host, and KEDA does not scale on SQS here.
	if r.k8s() && brokerKind(raw.Broker) != "sqs" {
		addr = net.JoinHostPort(toxiproxyName+"."+r.o.Namespace+".svc.cluster.local", strconv.Itoa(r.port[ProxyName(role, target.ID)]))
	}
	u, err := r.brokerURL(brokerKind(raw.Broker), addr)
	if err != nil {
		return nil, fmt.Errorf("box %s: %w", target.ID, err)
	}
	links.env["FAILCRAFT_AMQP"] = u
	links.deps[target.ID] = queueUp(brokerKind(raw.Broker))
	return &queueConfig{BoxID: target.ID, Name: target.ID, Broker: raw.Broker}, nil
}

// queueUp is the Compose condition for depending on a broker: NATS's image has no shell, so no health check to wait for.
func queueUp(kind string) string {
	if kind == "nats" {
		return started
	}
	return healthy
}

// sqlStoreKinds are the boxes a checkout can keep its stock in over SQL.
var sqlStoreKinds = []string{"postgres", "mysql", "distributed_sql"}

func (r *renderer) upstreamPostgres(target Box) (Box, error) {
	if slices.Contains(sqlStoreKinds, target.Kind) {
		return target, nil
	}
	if target.Kind == "connection_pooler" {
		if pg, ok := r.link(target.ID, upstreamRole); ok && slices.Contains(sqlStoreKinds, pg.Kind) {
			return pg, nil
		}
	}
	return Box{}, fmt.Errorf("box %s: needs Postgres or a PgBouncer with a Postgres upstream", target.ID)
}

type stockSettings struct {
	Strategy  json.RawMessage `json:"strategy"`
	Isolation string          `json:"isolation"`
}

func settings(b Box) (stockSettings, error) {
	var raw stockSettings
	if err := json.Unmarshal(b.Raw, &raw); err != nil {
		return raw, fmt.Errorf("box %s: %w", b.ID, err)
	}
	if len(raw.Strategy) == 0 || (b.Kind == "postgres" && raw.Isolation == "") {
		return raw, fmt.Errorf("box %s: missing store strategy or isolation", b.ID)
	}
	return raw, nil
}

func stockStrategy(b Box) (string, error) {
	raw, err := settings(b)
	if err != nil {
		return "", err
	}
	var strategy designKind
	if err := json.Unmarshal(raw.Strategy, &strategy); err != nil || strategy.Kind == "" {
		return "", fmt.Errorf("box %s: missing store strategy kind", b.ID)
	}
	return strategy.Kind, nil
}

func (r *renderer) consumesOrders(kind, role, pg string) bool {
	for _, l := range r.d.Links {
		if l.Role != role || r.boxes[l.From].Kind != kind {
			continue
		}
		if target, err := r.upstreamPostgres(r.boxes[l.To]); err == nil && target.ID == pg {
			return true
		}
	}
	return false
}

type checkoutLinks struct {
	serviceLinks
	stock   checkoutStoreLink
	dialect string // "" (Postgres) | "mysql": FAILCRAFT_CONFIG.store_dialect
	// pinnedShare is the proxysql pooler's pin_prob: the share of connections that pin themselves.
	pinnedShare float64
	orders      *checkoutOrderLink
	queue       *queueConfig
}

func (r *renderer) checkoutStock(b Box) (links checkoutLinks, err error) {
	links.serviceLinks = newServiceLinks()
	stock, ok := r.link(b.ID, storeRole)
	if !ok {
		return links, fmt.Errorf("box %s: checkout needs a stock_store link", b.ID)
	}
	if stock.Kind != "cache_kv" && stock.Kind != "nosql" {
		pg, err := r.upstreamPostgres(stock)
		if err != nil {
			return links, err
		}
		st, err := settings(pg)
		if err != nil {
			return links, err
		}
		links.stock = checkoutStoreLink{BoxID: stock.ID, Strategy: st.Strategy, Isolation: st.Isolation}
		if isMySQLFamily(stock) {
			links.dialect = "mysql"
			if techOf(stock) == "proxysql" {
				var pool struct {
					PinProb float64 `json:"pin_prob"`
				}
				_ = json.Unmarshal(stock.Raw, &pool) // validated by the engine
				links.pinnedShare = pool.PinProb
			}
		}
		if r.d.requiresManagedCompose() && links.dialect == "" { // the mysql dialect rejects a store kind
		}
		if r.consumesOrders("reservation_expiry", orderRole, pg.ID) {
			links.orders = &checkoutOrderLink{BoxID: pg.ID, Expiry: true}
		}
		r.sqlLink(links.serviceLinks, storeRole, stock, CheckoutApp)
		return links, nil
	}

	links.dialect = kvDialect(stock)
	r.kvLink(links.serviceLinks, stock)
	st, err := settings(stock)
	if err != nil {
		return links, err
	}
	directQueue, direct := r.link(b.ID, producerRole)
	orders, ok := r.link(b.ID, orderRole)
	if !ok && direct {
		for _, l := range r.d.Links {
			if l.Role == consumerRole && l.To == directQueue.ID && r.boxes[l.From].Kind == "worker" {
				orders, ok = r.link(l.From, orderRole)
				break
			}
		}
	}
	if !ok {
		return links, fmt.Errorf("box %s: Valkey checkout needs an order store on checkout or its queue worker", b.ID)
	}
	pg, err := r.upstreamPostgres(orders)
	if err != nil {
		return links, err
	}
	orderSettings, err := settings(pg)
	if err != nil {
		return links, err
	}
	r.sqlLink(links.serviceLinks, orderRole, orders, CheckoutApp)
	links.stock = checkoutStoreLink{BoxID: stock.ID, Kind: stock.Kind, Strategy: st.Strategy, Isolation: orderSettings.Isolation}
	links.orders = &checkoutOrderLink{BoxID: pg.ID,
		Outbox: r.consumesOrders("outbox_relay", outboxRole, pg.ID), Expiry: r.consumesOrders("reservation_expiry", orderRole, pg.ID)}
	if direct {
		if links.orders.Outbox {
			return links, fmt.Errorf("box %s: direct queue checkout cannot also use the outbox", b.ID)
		}
		links.queue, err = r.queueLink(links.serviceLinks, directQueue, producerRole)
	}
	return links, err
}

func (r *renderer) job(b Box, name, binary string, cfg any, links serviceLinks) (stack.Service, error) {
	s, err := r.base(b, name, b.Kind, "failcraft-services")
	if err != nil {
		return s, err
	}
	content, err := json.Marshal(cfg)
	if err != nil {
		return s, err
	}
	s.Command = []string{"/" + binary}
	s.Env = maps.Clone(links.env)
	s.Env["FAILCRAFT_CONFIG"] = string(content)
	s.Ports = []int{8080}
	s.DependsOn = maps.Clone(links.deps)
	s.Health = &stack.Health{Test: []string{"CMD", "/" + binary, "health"}, IntervalS: 1, TimeoutS: 3, Retries: 60}
	s.Hardened, s.MemEstimateMiB = true, 48
	return s, nil
}

func jobPolicy(b Box) (json.RawMessage, error) {
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(b.Raw, &fields); err != nil {
		return nil, fmt.Errorf("box %s: %w", b.ID, err)
	}
	delete(fields, "kind")
	delete(fields, "id")
	return json.Marshal(fields)
}

func (r *renderer) jobOrders(b Box, links serviceLinks, role, app string) (orderConfig, error) {
	target, ok := r.link(b.ID, role)
	if !ok {
		return orderConfig{}, fmt.Errorf("box %s: missing %s link", b.ID, role)
	}
	pg, err := r.upstreamPostgres(target)
	if err != nil {
		return orderConfig{}, err
	}
	st, err := stockStrategy(pg)
	if err != nil {
		return orderConfig{}, err
	}
	r.sqlLink(links, role, target, app)
	return orderConfig{BoxID: pg.ID, Strategy: st}, nil
}

func (r *renderer) jobStock(b Box, links serviceLinks) (*stockConfig, error) {
	stock, ok := r.link(b.ID, storeRole)
	if !ok {
		return nil, nil
	}
	if stock.Kind == "cache_kv" {
		r.valkeyLink(links, stock)
	} else {
		pg, err := r.upstreamPostgres(stock)
		if err != nil {
			return nil, err
		}
		stock = pg
	}
	st, err := stockStrategy(stock)
	if err != nil {
		return nil, err
	}
	return &stockConfig{BoxID: stock.ID, Kind: stock.Kind, Strategy: st}, nil
}

func (r *renderer) jobPayment(b Box, links serviceLinks) (*jobPaymentConfig, error) {
	p, ok := r.link(b.ID, paymentRole)
	if !ok {
		return nil, nil
	}
	var raw struct {
		TimeoutMS uint32 `json:"timeout_ms"`
		Capture   struct {
			Kind    string `json:"kind"`
			AfterMS uint32 `json:"after_ms"`
		} `json:"capture"`
	}
	if err := json.Unmarshal(p.Raw, &raw); err != nil || raw.TimeoutMS == 0 {
		return nil, fmt.Errorf("box %s: payment needs timeout_ms > 0", p.ID)
	}
	links.env["FAILCRAFT_PAY_URL"] = "http://" + r.proxyAddr(paymentRole, p.ID)
	links.deps[p.ID] = healthy
	return &jobPaymentConfig{p.ID, raw.TimeoutMS, raw.Capture.Kind, raw.Capture.AfterMS}, nil
}

func (r *renderer) worker(b Box) ([]stack.Service, error) {
	links := newServiceLinks()
	orders, err := r.jobOrders(b, links, orderRole, "failcraft-worker")
	if err != nil {
		return nil, err
	}
	stock, err := r.jobStock(b, links)
	if err != nil {
		return nil, err
	}
	pay, err := r.jobPayment(b, links)
	if err != nil {
		return nil, err
	}
	target, ok := r.link(b.ID, consumerRole)
	if !ok {
		return nil, fmt.Errorf("box %s: worker needs a queue_consumer link", b.ID)
	}
	queue, err := r.queueLink(links, target, consumerRole)
	if err != nil {
		return nil, err
	}
	var raw struct{ Replicas int }
	if err := json.Unmarshal(b.Raw, &raw); err != nil || raw.Replicas < 1 {
		return nil, fmt.Errorf("box %s: worker needs replicas >= 1", b.ID)
	}
	policy, err := jobPolicy(b)
	if err != nil {
		return nil, err
	}
	cfg := struct {
		BoxID   string          `json:"box_id"`
		Replica int             `json:"replica"`
		Worker  json.RawMessage `json:"worker"`
		Queue   *queueConfig    `json:"queue"`
		Orders  struct {
			orderConfig
			Expiry bool `json:"expiry"`
		} `json:"orders"`
		Stock   *stockConfig      `json:"stock"`
		Payment *jobPaymentConfig `json:"payment"`
	}{BoxID: b.ID, Worker: policy, Queue: queue, Stock: stock, Payment: pay}
	cfg.Orders.orderConfig = orders
	cfg.Orders.Expiry = r.consumesOrders("reservation_expiry", orderRole, orders.BoxID)
	if r.k8s() { // one Deployment; KEDA, if any, scales it on this queue
		s, err := r.job(b, b.ID, "worker", cfg, links)
		if err != nil {
			return nil, err
		}
		s.Replicas, s.PodName = raw.Replicas, true
		if s.Kube, err = r.kubeWorkload(b.ID); err != nil {
			return nil, err
		}
		if s.Kube != nil && s.Kube.Autoscale != nil && s.Kube.Autoscale.KEDA != nil {
			s.Kube.Autoscale.KEDA.Queue = target.ID
		}
		return []stack.Service{s}, nil
	}
	var out []stack.Service
	for i := range raw.Replicas {
		cfg.Replica = i
		s, err := r.job(b, b.ID+"-"+strconv.Itoa(i), "worker", cfg, links)
		if err != nil {
			return nil, err
		}
		out = append(out, s)
	}
	return out, nil
}

func (r *renderer) relay(b Box) ([]stack.Service, error) {
	links := newServiceLinks()
	source, err := r.jobOrders(b, links, outboxRole, "failcraft-outbox-relay")
	if err != nil {
		return nil, err
	}
	target, ok := r.link(b.ID, producerRole)
	if !ok {
		return nil, fmt.Errorf("box %s: outbox relay needs a queue_producer link", b.ID)
	}
	queue, err := r.queueLink(links, target, producerRole)
	if err != nil {
		return nil, err
	}
	policy, err := jobPolicy(b)
	if err != nil {
		return nil, err
	}
	s, err := r.job(b, b.ID, "outbox-relay", struct {
		BoxID  string          `json:"box_id"`
		Relay  json.RawMessage `json:"relay"`
		Source orderConfig     `json:"source"`
		Queue  *queueConfig    `json:"queue"`
	}{b.ID, policy, source, queue}, links)
	return []stack.Service{s}, err
}

func (r *renderer) expiry(b Box) ([]stack.Service, error) {
	links := newServiceLinks()
	orders, err := r.jobOrders(b, links, orderRole, "failcraft-reservation-expiry")
	if err != nil {
		return nil, err
	}
	stock, err := r.jobStock(b, links)
	if err != nil {
		return nil, err
	}
	if stock == nil {
		return nil, fmt.Errorf("box %s: reservation_expiry needs a stock_store link", b.ID)
	}
	policy, err := jobPolicy(b)
	if err != nil {
		return nil, err
	}
	s, err := r.job(b, b.ID, "reservation-expiry", struct {
		BoxID  string          `json:"box_id"`
		Expiry json.RawMessage `json:"expiry"`
		Orders orderConfig     `json:"orders"`
		Stock  *stockConfig    `json:"stock"`
	}{b.ID, policy, orders, stock}, links)
	return []stack.Service{s}, err
}

func (r *renderer) reconciler(b Box) ([]stack.Service, error) {
	links := newServiceLinks()
	orders, err := r.jobOrders(b, links, orderRole, "failcraft-reconciler")
	if err != nil {
		return nil, err
	}
	stock, err := r.jobStock(b, links)
	if err != nil {
		return nil, err
	}
	pay, err := r.jobPayment(b, links)
	if err != nil {
		return nil, err
	}
	if pay != nil {
		// Reconciliation queries terminal status and does not configure a capture policy.
		pay.Capture, pay.CaptureAfterMS = "", 0
	}
	policy, err := jobPolicy(b)
	if err != nil {
		return nil, err
	}
	s, err := r.job(b, b.ID, b.Kind, struct {
		BoxID      string            `json:"box_id"`
		Reconciler json.RawMessage   `json:"reconciler"`
		Orders     orderConfig       `json:"orders"`
		Stock      *stockConfig      `json:"stock"`
		Payment    *jobPaymentConfig `json:"payment"`
	}{b.ID, policy, orders, stock, pay}, links)
	return []stack.Service{s}, err
}
