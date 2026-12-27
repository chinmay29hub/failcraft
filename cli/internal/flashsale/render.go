package flashsale

import (
	"cmp"
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"net"
	"net/url"
	"regexp"
	"slices"
	"strconv"
	"strings"

	"github.com/chinmay29hub/failcraft/cli/internal/images"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// RenderOptions are the inputs of Services besides the design.
type RenderOptions struct {
	Images        images.Table
	Secrets       stack.Secrets
	Observability bool         // adds the otel-lgtm container and OTLP env on checkout and payment
	OwnMySQL      *OwnMySQL    // set = no mysql service, the store proxy points at it
	Own           *OwnPostgres // nil = the Docker postgres container; set = no postgres service, the store proxy points at Own
	Target        string       // "" or "docker" = Compose; "k8s" = Kubernetes (one service per checkout box, see Services)
	Namespace     string       // k8s: the namespace, for the cluster DNS names nginx resolves
}

// kubeName is a Kubernetes DNS label (RFC 1123), the rule for Service names.
var kubeName = regexp.MustCompile(`^[a-z]([a-z0-9-]*[a-z0-9])?$`)

// CheckoutApp is the application_name of every checkout connection, on both targets (D5): Gauges counts by it.
const CheckoutApp = "failcraft-checkout"

const (
	toxiproxyName = "fc-toxiproxy"
	lgtmName      = "fc-lgtm"
	storeRole     = "stock_store"
	paymentRole   = "payment_provider"
	orderRole     = "order_store"
	outboxRole    = "outbox_source"
	producerRole  = "queue_producer"
	consumerRole  = "queue_consumer"
	upstreamRole  = "upstream"
	storeBase     = 15432 // Toxiproxy listen ports: 15432+i for stores, 18080+i for payment providers
	paymentBase   = 18080
	healthy       = "service_healthy"
	started       = "service_started"
)

// ToxiproxyService and ToxiproxyAPIPort say where the fault proxy's HTTP API is (a published container port).
const (
	ToxiproxyService = toxiproxyName
	ToxiproxyAPIPort = 8474
)

// LGTMService and LGTMGrafanaPort say where Grafana is with --observability.
const (
	LGTMService     = lgtmName
	LGTMGrafanaPort = 3000
)

// ProxyName is the Toxiproxy proxy that carries a link role to a box, e.g. "stock_store-pg".
func ProxyName(role, box string) string { return role + "-" + box }

// Services maps a design to its containers: one per replica, plus Toxiproxy, which every store and payment
// connection goes through so faults can be injected. Buyers is the load generator and runs no container.
//
// With Target "k8s" a checkout box is one service with Replicas (pods tell themselves apart by FAILCRAFT_POD_NAME),
// nginx resolves the pods through the headless "<checkout>-pods" Service, postgres is a StatefulSet, the Toxiproxy
// Service carries every proxy port, and DependsOn is empty: readiness probes and `up` order the start instead.
func Services(d Design, o RenderOptions) ([]stack.Service, error) {
	switch o.Target {
	case "", "docker":
	case "k8s":
		if o.Namespace == "" {
			return nil, errors.New("target k8s needs a namespace")
		}
	default:
		return nil, fmt.Errorf("unknown target %q", o.Target)
	}
	if d.requiresManagedCompose() {
		if o.Own != nil || o.OwnMySQL != nil {
			return nil, errors.New("async stock and checkout layouts require managed Postgres")
		}
	}
	for _, b := range d.Boxes {
		if b.ID == toxiproxyName {
			return nil, fmt.Errorf("box id %q is reserved for the fault proxy", b.ID)
		}
	}
	if unsupported := d.UnsupportedFor(o.Target); len(unsupported) > 0 {
		return nil, errors.New(strings.Join(unsupported, "\n"))
	}
	boxes := map[string]Box{}
	for _, b := range d.Boxes {
		boxes[b.ID] = b
	}
	r := &renderer{d: d, o: o, boxes: boxes, port: map[string]int{}}
	r.proxies()
	var out []stack.Service
	for _, b := range d.Boxes {
		var s []stack.Service
		var err error
		if fn, ok := renderers[KindTech{b.Kind, techOf(b)}]; ok {
			if s, err = fn(r, b); err != nil {
				return nil, err
			}
			out = append(out, s...)
			continue
		}
		switch b.Kind {
		case "buyers", "bots":
		case "waiting_room", "lottery", "bot_filter":
			s, err = r.admissionService(b)
		case "postgres":
			if o.Own == nil {
				s, err = r.postgres(b)
			}
		case "payment":
			s, err = r.payment(b)
		case "checkout":
			s, err = r.checkout(b)
		case "load_balancer":
			s, err = r.loadBalancer(b)
		case "connection_pooler":
			s, err = r.pooler(b)
		case "cache_kv":
			s, err = r.valkey(b)
		case "queue_stream":
			s, err = r.rabbitMQ(b)
		case "worker":
			s, err = r.worker(b)
		case "outbox_relay":
			if relayIsCDC(b) {
				s, err = r.debezium(b)
			} else {
				s, err = r.relay(b)
			}
		case "reservation_expiry":
			s, err = r.expiry(b)
		case "reconciler":
			s, err = r.reconciler(b)
		case "deployment", "health_probes", "gateway":
			// Kubernetes renders these controls separately from containers.
		case "cluster":
			var config *ClusterSpec
			config, err = decodeKubeBox[ClusterSpec](b)
			if err == nil && config.NodeAutoscaler.Kind != "none" {
				err = fmt.Errorf("box %s: node autoscaling runs in simulation only", b.ID)
			}
		case "autoscaler":
			var config *autoscalerWire
			config, err = decodeKubeBox[autoscalerWire](b)
			if err == nil && config.Metric.Kind != "cpu" && config.Metric.Kind != "queue_lag" {
				err = fmt.Errorf("box %s: rendering autoscaler metric %s on Kubernetes is not implemented yet", b.ID, config.Metric.Kind)
			}
		case "service_mesh", "chaos":
			// service_mesh: kube/render.Mesh, and nginx targets the ClusterIP Service so mesh policy applies.
			// chaos: no object at deploy time; the fault executor creates Chaos Mesh objects during the run.
		default:
			err = fmt.Errorf("box %s: kind %s has no real-mode implementation yet (simulation only)", b.ID, b.Kind)
		}
		if err != nil {
			return nil, err
		}
		out = append(out, s...)
	}
	tp, err := r.toxiproxy()
	if err != nil {
		return nil, err
	}
	out = append(out, tp)
	if o.Observability {
		if out, err = r.traced(out); err != nil {
			return nil, err
		}
	}
	if r.k8s() {
		for i, s := range out {
			names := []string{s.Name}
			if s.Headless {
				names = append(names, s.Name+"-pods")
			}
			for _, n := range names {
				if len(n) > 63 || !kubeName.MatchString(n) {
					return nil, fmt.Errorf("box %s: %q is not a valid Kubernetes name", cmp.Or(s.Box, s.Name), n)
				}
			}
			out[i].DependsOn = nil
		}
	}
	return out, nil
}

func (r *renderer) k8s() bool { return r.o.Target == "k8s" }

// traced adds the otel-lgtm container (its built-in collector takes the OTLP traffic) and points every
// checkout and payment service at it.
func (r *renderer) traced(svcs []stack.Service) ([]stack.Service, error) {
	ref, dev, err := r.image("otel-lgtm")
	if err != nil {
		return nil, err
	}
	for i, s := range svcs {
		switch s.Kind {
		case "checkout", "payment", "worker", "outbox_relay", "reservation_expiry", "reconciler":
		default:
			continue
		}
		s.Env["OTEL_EXPORTER_OTLP_ENDPOINT"] = "http://" + lgtmName + ":4318"
		s.Env["OTEL_SERVICE_NAME"] = s.Name
		s.DependsOn = maps.Clone(s.DependsOn)
		if s.DependsOn == nil {
			s.DependsOn = map[string]string{}
		}
		s.DependsOn[lgtmName] = started
		svcs[i] = s
	}
	// Grafana on 3000, OTLP/HTTP on 4318. Hardened with no CapAdd: the image runs as root over its own filesystem, and
	// with cap_drop ALL it still came up healthy and took OTLP/HTTP (200 on /v1/traces), checked 2026-11-30 on 0.41.2.
	// It needs no capability. Re-check on an image bump.
	// MemEstimateMiB: measured 2026-11-30 on an Apple M1 Pro (16 GB), OrbStack with 8 CPUs and 8 GiB: peak 879 MiB.
	return append(svcs, stack.Service{Name: lgtmName, Kind: "otel-lgtm", Image: ref, DevImage: dev,
		Ports: []int{LGTMGrafanaPort, 4318}, MemEstimateMiB: 1328, Hardened: true}), nil
}

type renderer struct {
	d     Design
	o     RenderOptions
	boxes map[string]Box
	port  map[string]int // ProxyName → Toxiproxy listen port
	order []proxy
}

type proxy struct {
	name, to string
	port     int
	upstream string // host:port
}

// proxies numbers targets by sorted box id and reserves each legacy role's original ports.
func (r *renderer) proxies() {
	for _, role := range []struct {
		name string
		base int
	}{
		{storeRole, storeBase}, {paymentRole, paymentBase}, {orderRole, 16432}, {outboxRole, 17432},
		{producerRole, 19432}, {consumerRole, 20432}, {upstreamRole, 21432},
	} {
		var tos []string
		for _, l := range r.d.Links {
			if l.Role == role.name && !slices.Contains(tos, l.To) {
				tos = append(tos, l.To)
			}
		}
		slices.Sort(tos)
		for i, to := range tos {
			host := to
			if r.k8s() && PostgresReplicas(r.boxes[to]) > 0 {
				host += "-rw" // CloudNativePG's Service for whichever instance is primary
			}
			port := storePort(r.boxes[to].Kind, techOf(r.boxes[to]))
			if PostgresReplicas(r.boxes[to]) > 0 && r.k8s() {
				port = 5432 // CloudNativePG's -rw Service
			} else if PostgresReplicas(r.boxes[to]) > 0 {
				port = storePort("postgres", "patroni") // Patroni's HAProxy
			}
			up := net.JoinHostPort(host, strconv.Itoa(port))
			if o := r.o.Own; o != nil && r.boxes[to].Kind == "postgres" {
				up = net.JoinHostPort(o.ContainerHost(), strconv.Itoa(int(o.Port)))
			}
			if o := r.o.OwnMySQL; o != nil && r.boxes[to].Kind == "mysql" {
				up = net.JoinHostPort(o.ContainerHost(), strconv.Itoa(int(o.Port)))
			}
			p := proxy{name: ProxyName(role.name, to), to: to, port: role.base + i, upstream: up}
			r.port[p.name] = p.port
			r.order = append(r.order, p)
		}
	}
	next := 22432
	for _, b := range r.d.Boxes {
		if b.Kind == "postgres" && PostgresReplicas(b) > 0 && !r.k8s() && r.o.Own == nil {
			for _, n := range PatroniNodes(b) { // Patroni's connect_address: replication, pg_rewind and basebackup cross these
				name := PatroniReplProxy(n)
				r.port[name] = next
				r.order = append(r.order, proxy{name: name, to: b.ID, port: next, upstream: n + ":5432"})
				next++
			}
		}
		if b.Kind != "cache_kv" {
			continue
		}
		for i := range ValkeyReplicas(b) {
			name := replicationProxy(b.ID, i)
			r.port[name] = next
			r.order = append(r.order, proxy{name: name, to: b.ID, port: next, upstream: b.ID + ":6379"})
			next++
		}
	}
}

func (r *renderer) image(name string) (ref string, dev bool, err error) {
	return r.o.Images.Resolve(name)
}

func (r *renderer) base(b Box, name, kind, image string) (stack.Service, error) {
	ref, dev, err := r.image(image)
	if err != nil {
		return stack.Service{}, err
	}
	return stack.Service{Name: name, Box: b.ID, Kind: kind, Image: ref, DevImage: dev}, nil
}

// link finds the first link from a box with a role, and the box it points to.
func (r *renderer) link(from, role string) (Box, bool) {
	box, ok := r.boxes[r.d.linkTarget(from, role)]
	return box, ok
}

func (r *renderer) postgres(b Box) ([]stack.Service, error) {
	var c struct {
		MaxConnections int     `json:"max_connections"`
		CPUCores       float64 `json:"cpu_cores"`
	}
	if err := json.Unmarshal(b.Raw, &c); err != nil {
		return nil, fmt.Errorf("box %s: %w", b.ID, err)
	}
	if c.MaxConnections <= 0 || c.CPUCores <= 0 {
		return nil, fmt.Errorf("box %s: postgres needs max_connections > 0 and cpu_cores > 0", b.ID)
	}
	if n := PostgresReplicas(b); r.k8s() && n > 0 {
		return r.cnpg(b, n, c.MaxConnections, c.CPUCores)
	}
	if n := PostgresReplicas(b); n > 0 && r.o.Target != "k8s" {
		return r.patroni(b, c.MaxConnections, c.CPUCores)
	}
	s, err := r.base(b, b.ID, "postgres", "postgres")
	if err != nil {
		return nil, err
	}
	s.Command = []string{"postgres", "-c", "max_connections=" + strconv.Itoa(c.MaxConnections+3), "-c", "superuser_reserved_connections=3"}
	if r.hasCDCRelay() {
		s.Command = append(s.Command, "-c", "wal_level=logical", "-c", "max_replication_slots=4", "-c", "max_wal_senders=4")
	}
	s.Env = map[string]string{"POSTGRES_USER": "failcraft", "POSTGRES_PASSWORD": r.o.Secrets.PGSuper, "POSTGRES_DB": "failcraft"}
	s.Ports = []int{5432}
	// TCP, so it is not fooled by the init-time server that listens on the socket only.
	s.Health = &stack.Health{Test: []string{"CMD", "pg_isready", "-h", "127.0.0.1", "-U", "failcraft", "-d", "failcraft"}, IntervalS: 1, TimeoutS: 3, Retries: 120}
	s.CPUs = c.CPUCores
	// measured 2026-11-30 on an Apple M1 Pro (16 GB), OrbStack with 8 CPUs and 8 GiB: peak 88 MiB
	s.MemEstimateMiB = 144
	s.Volumes = []stack.Volume{{Name: b.ID + "-data", Target: "/var/lib/postgresql"}} // the Postgres 18 layout
	// The entrypoint starts as root, chowns PGDATA, then drops to uid 999 (gosu). Each capability is one step of that:
	// CHOWN (chown PGDATA), DAC_OVERRIDE and FOWNER (chmod/chown a volume root owned by root), SETUID and SETGID (the drop).
	s.Hardened = true
	s.SlowStop = true // a fast shutdown checkpoints; 2s could kill it mid-flush
	s.CapAdd = []string{"CHOWN", "DAC_OVERRIDE", "FOWNER", "SETGID", "SETUID"}
	s.Stateful = r.k8s()
	return []stack.Service{s}, nil
}

func (r *renderer) payment(b Box) ([]stack.Service, error) {
	var c struct {
		BoxID       string          `json:"box_id"`
		Latency     json.RawMessage `json:"latency"`
		FailProb    float64         `json:"fail_prob"`
		ErrorProb   float64         `json:"error_prob"`
		UnknownProb float64         `json:"unknown_outcome_prob"`
		RateLimit   uint32          `json:"rate_limit_per_s,omitempty"`
		Capture     json.RawMessage `json:"capture,omitempty"`
		Pending     json.RawMessage `json:"pending,omitempty"`
		Webhooks    json.RawMessage `json:"webhooks,omitempty"`
		WebhookURL  string          `json:"webhook_url,omitempty"`
	}
	if err := json.Unmarshal(b.Raw, &c); err != nil {
		return nil, fmt.Errorf("box %s: %w", b.ID, err)
	}
	c.BoxID = b.ID
	if len(c.Latency) == 0 {
		return nil, fmt.Errorf("box %s: payment needs latency", b.ID)
	}
	var webhooks struct {
		Kind string `json:"kind"`
	}
	if len(c.Webhooks) > 0 {
		if err := json.Unmarshal(c.Webhooks, &webhooks); err != nil {
			return nil, fmt.Errorf("box %s: webhooks: %w", b.ID, err)
		}
	}
	if webhooks.Kind == "on" {
		lbs := r.d.IDsOfKind("load_balancer")
		if len(lbs) != 1 {
			return nil, fmt.Errorf("box %s: payment webhooks need one load balancer", b.ID)
		}
		c.WebhookURL = "http://" + lbs[0] + ":8080/webhooks/payments"
	}
	cfg, err := json.Marshal(c)
	if err != nil {
		return nil, err
	}
	s, err := r.base(b, b.ID, "payment", "failcraft-services")
	if err != nil {
		return nil, err
	}
	s.Command = []string{"/fakepay"}
	s.Env = map[string]string{"FAILCRAFT_CONFIG": string(cfg)}
	s.Ports = []int{8080}
	s.Health = &stack.Health{Test: []string{"CMD", "/fakepay", "health"}, IntervalS: 1, TimeoutS: 3, Retries: 60}
	// measured 2026-11-30 on an Apple M1 Pro (16 GB), OrbStack with 8 CPUs and 8 GiB: peak 13 MiB
	s.MemEstimateMiB = 32
	s.Hardened = true
	return []stack.Service{s}, nil
}

// altLB is the id of a non-nginx load balancer that sends requests to checkout box id, or "": that
// checkout reports backend_inflight{backend,box=<lb>} so a balancer's per-backend limit can be checked.
func (r *renderer) altLB(id string) string {
	for _, l := range r.d.Links {
		if lb := r.boxes[l.From]; l.To == id && l.Role == "http" && lb.Kind == "load_balancer" && techOf(lb) != "nginx" {
			return lb.ID
		}
	}
	return ""
}

func replicaNames(id string, n int) []string {
	out := make([]string, n)
	for i := range out {
		out[i] = id + "-" + strconv.Itoa(i+1)
	}
	return out
}

type checkoutSagaLink struct {
	BoxID     string `json:"box_id"`
	Address   string `json:"address"`
	Namespace string `json:"namespace"`
	Callback  string `json:"callback"`
}

func (r *renderer) checkout(b Box) ([]stack.Service, error) {
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(b.Raw, &fields); err != nil {
		return nil, fmt.Errorf("box %s: %w", b.ID, err)
	}
	var replicas int
	if err := json.Unmarshal(fields["replicas"], &replicas); err != nil || replicas < 1 {
		return nil, fmt.Errorf("box %s: checkout needs replicas >= 1", b.ID)
	}
	delete(fields, "id")
	delete(fields, "kind")
	delete(fields, "gc_pause")
	delete(fields, "stock_check")
	delete(fields, "reject_before_start")
	inner, err := json.Marshal(fields)
	if err != nil {
		return nil, err
	}
	links, err := r.checkoutStock(b)
	if err != nil {
		return nil, err
	}
	type paymentLink struct {
		BoxID          string          `json:"box_id"`
		URL            string          `json:"url"`
		TimeoutMS      uint32          `json:"timeout_ms"`
		Capture        string          `json:"capture,omitempty"`
		CaptureAfterMS uint32          `json:"capture_after_ms,omitempty"`
		StatusCheck    json.RawMessage `json:"status_check,omitempty"`
	}
	var pay *paymentLink
	var sagaCfg *checkoutSagaLink
	deps := links.deps
	if p, saga, ok := r.checkoutPayment(b.ID); ok {
		var pc struct {
			TimeoutMS uint32 `json:"timeout_ms"`
			Capture   struct {
				Kind    string `json:"kind"`
				AfterMS uint32 `json:"after_ms"`
			} `json:"capture"`
			Pending struct {
				Kind        string          `json:"kind"`
				StatusCheck json.RawMessage `json:"status_check"`
			} `json:"pending"`
		}
		if err := json.Unmarshal(p.Raw, &pc); err != nil {
			return nil, fmt.Errorf("box %s: %w", p.ID, err)
		}
		if pc.TimeoutMS == 0 {
			return nil, fmt.Errorf("box %s: payment needs timeout_ms > 0", p.ID)
		}
		pay = &paymentLink{BoxID: p.ID, URL: "http://" + toxiproxyName + ":" + strconv.Itoa(r.port[ProxyName(paymentRole, p.ID)]), TimeoutMS: pc.TimeoutMS}
		pay.Capture, pay.CaptureAfterMS = pc.Capture.Kind, pc.Capture.AfterMS
		if pc.Pending.Kind == "on" {
			pay.StatusCheck = pc.Pending.StatusCheck
		}
		deps[p.ID] = healthy
		if saga.ID != "" { // the saga's worker needs the server, and starts only once it is up
			sagaCfg = &checkoutSagaLink{BoxID: saga.ID, Address: temporalName(saga.ID) + ":" + strconv.Itoa(temporalPort), Namespace: sagaNamespace}
			deps[saga.ID], deps[temporalName(saga.ID)] = healthy, healthy
		}
	}
	names := replicaNames(b.ID, replicas)
	var kubeWorkload *stack.KubeWorkload
	if r.k8s() {
		names = []string{b.ID} // one Deployment; each pod derives its replica from FAILCRAFT_POD_NAME (replica 0)
		var err error
		if kubeWorkload, err = r.kubeWorkload(b.ID); err != nil {
			return nil, err
		}
	}
	var out []stack.Service
	admission := checkoutAdmission(r.d)
	for i, name := range names {
		replica := i + 1
		if r.k8s() {
			replica = 0
		}
		var sagaLink *checkoutSagaLink
		if sagaCfg != nil { // the saga worker calls this replica back to confirm or cancel its orders
			c := *sagaCfg
			c.Callback = "http://" + name + ":8080"
			sagaLink = &c
		}
		cfg, err := json.Marshal(struct {
			BoxID     string             `json:"box_id"`
			Replica   int                `json:"replica"`
			Checkout  json.RawMessage    `json:"checkout"`
			Store     checkoutStoreLink  `json:"store"`
			Payment   *paymentLink       `json:"payment"` // null without a payment box
			Saga      *checkoutSagaLink  `json:"saga,omitempty"`
			Orders    *checkoutOrderLink `json:"orders,omitempty"`
			Queue     *queueConfig       `json:"queue,omitempty"`
			Admission []string           `json:"admission,omitempty"`
			Dialect   string             `json:"store_dialect,omitempty"`
			Pinned    float64            `json:"pinned_share,omitempty"`
			LB        string             `json:"lb,omitempty"`
		}{b.ID, replica, inner, links.stock, pay, sagaLink, links.orders, links.queue, admission, links.dialect, links.pinnedShare, r.altLB(b.ID)})
		if err != nil {
			return nil, err
		}
		s, err := r.base(b, name, "checkout", "failcraft-services")
		if err != nil {
			return nil, err
		}
		s.Command = []string{"/checkout"}
		s.Env = maps.Clone(links.env)
		s.Env["FAILCRAFT_CONFIG"] = string(cfg)
		if len(admission) != 0 {
			s.Env["FAILCRAFT_GATE_KEY"] = r.o.Secrets.GateKey
		}
		s.Ports = []int{8080}
		s.Health = &stack.Health{Test: []string{"CMD", "/checkout", "health"}, IntervalS: 1, TimeoutS: 3, Retries: 60}
		s.DependsOn = maps.Clone(deps)
		// measured 2026-11-30 on an Apple M1 Pro (16 GB), OrbStack with 8 CPUs and 8 GiB: peak 100 MiB
		s.MemEstimateMiB = 160
		s.Hardened = true
		if r.k8s() {
			s.Replicas, s.PodName, s.Headless = replicas, true, true
			s.Kube = kubeWorkload
			if k := kubeWorkload; k != nil && (k.Rollout.Kind == "canary" || k.Rollout.Kind == "blue_green") {
				s.Env["FAILCRAFT_RELEASE_BOX"] = k.DeploymentID // the box canary_requests_total is counted on
			}
		}
		out = append(out, s)
	}
	return out, nil
}

// kubeWorkload is the Kubernetes controls (deployment, probes, autoscaler) attached to a box, or nil without a deployment.
func (r *renderer) kubeWorkload(id string) (*stack.KubeWorkload, error) {
	kube, err := KubeOf(r.d, id)
	if err != nil || kube.DeploymentID == "" {
		return nil, err
	}
	return &stack.KubeWorkload{
		DeploymentID: kube.DeploymentID,
		Requests:     kube.Requests,
		Limits:       kube.Limits,
		Probes:       kube.Probes,
		Rollout:      kube.Rollout,
		Termination:  kube.Termination,
		Autoscale:    kube.Autoscale,
	}, nil
}

// storeDSN connects through the link's proxy, using the managed app role or own-instance user.
func (r *renderer) storeDSN(role, store, application string) string {
	if o := r.o.OwnMySQL; o != nil {
		if up, err := r.upstreamPostgres(r.boxes[store]); err == nil && up.Kind == "mysql" {
			return mysqlDSNFor(o.User, r.proxyAddr(role, store), o.Password)
		}
	}
	if isMySQLFamily(r.boxes[store]) {
		return MySQLDSNForCheckout(r.proxyAddr(role, store), r.o.Secrets.MySQLApp)
	}
	u := url.URL{
		Scheme: "postgres",
		User:   url.UserPassword("failcraft_app", r.o.Secrets.PGApp),
		Host:   r.proxyAddr(role, store),
		Path:   "/failcraft",
	}
	sslmode := "disable"
	app := "&application_name=" + url.QueryEscape(application)
	if o := r.o.Own; o != nil {
		u.User = url.UserPassword(o.User, o.Password)
		u.Path = "/" + o.Database
		sslmode = cmp.Or(o.SSLMode, "prefer")
		app = "&search_path=" + OwnSchema + app
	}
	u.RawQuery = "sslmode=" + url.QueryEscape(sslmode) + app
	return u.String()
}

func (r *renderer) proxyAddr(role, target string) string {
	return net.JoinHostPort(toxiproxyName, strconv.Itoa(r.port[ProxyName(role, target)]))
}

// lbBackends is the checkout replica hosts behind a load balancer.
func (r *renderer) lbBackends(b Box) ([]string, error) {
	var servers []string
	for _, l := range r.d.Links {
		if l.From != b.ID || l.Role != "http" {
			continue
		}
		to := r.boxes[l.To]
		if to.Kind != "checkout" {
			continue
		}
		var cc struct {
			Replicas int `json:"replicas"`
		}
		if err := json.Unmarshal(to.Raw, &cc); err != nil || cc.Replicas < 1 {
			return nil, fmt.Errorf("box %s: checkout needs replicas >= 1", to.ID)
		}
		if r.k8s() {
			host := to.ID + "-pods." + r.o.Namespace + ".svc.cluster.local"
			if len(r.d.IDsOfKind("service_mesh")) > 0 {
				host = to.ID + "." + r.o.Namespace + ".svc.cluster.local" // mesh policy applies to Service-addressed traffic
			}
			servers = append(servers, host)
		} else {
			servers = append(servers, replicaNames(to.ID, cc.Replicas)...)
		}
	}
	if len(servers) == 0 {
		return nil, fmt.Errorf("box %s: load_balancer has no checkout behind it", b.ID)
	}
	return servers, nil
}

func (r *renderer) loadBalancer(b Box) ([]stack.Service, error) {
	var c struct {
		Algorithm string `json:"algorithm"`
	}
	if err := json.Unmarshal(b.Raw, &c); err != nil {
		return nil, fmt.Errorf("box %s: %w", b.ID, err)
	}
	servers, err := r.lbBackends(b)
	if err != nil {
		return nil, err
	}
	var conf string
	if r.k8s() && len(r.d.IDsOfKind("service_mesh")) == 0 {
		conf, err = nginxConfResolve(c.Algorithm, servers...)
	} else {
		conf, err = nginxConf(c.Algorithm, servers)
	}
	if err != nil {
		return nil, fmt.Errorf("box %s: %w", b.ID, err)
	}
	s, err := r.base(b, b.ID, "load_balancer", "nginx")
	if err != nil {
		return nil, err
	}
	s.Ports = []int{8080}
	s.Health = &stack.Health{Test: []string{"CMD-SHELL", "wget -q -O /dev/null http://127.0.0.1:8080/fc-health || exit 1"}, IntervalS: 1, TimeoutS: 3, Retries: 60}
	s.DependsOn = map[string]string{}
	for _, n := range servers {
		s.DependsOn[n] = healthy
	}
	s.Files = []stack.File{{Target: "/etc/nginx/nginx.conf", Content: conf}}
	// measured 2026-11-30 on an Apple M1 Pro (16 GB), OrbStack with 8 CPUs and 8 GiB: peak 27 MiB
	s.MemEstimateMiB = 48
	s.Hardened = true
	s.Entry = r.k8s() && len(r.d.IDsOfKind("gateway")) == 0
	return []stack.Service{s}, nil
}

func (r *renderer) toxiproxy() (stack.Service, error) {
	type proxyJSON struct {
		Name     string `json:"name"`
		Listen   string `json:"listen"`
		Upstream string `json:"upstream"`
		Enabled  bool   `json:"enabled"`
	}
	list := []proxyJSON{}
	for _, p := range r.order {
		list = append(list, proxyJSON{p.name, "0.0.0.0:" + strconv.Itoa(p.port), p.upstream, true})
	}
	conf, err := json.Marshal(list)
	if err != nil {
		return stack.Service{}, err
	}
	ref, dev, err := r.image("toxiproxy")
	if err != nil {
		return stack.Service{}, err
	}
	ports := []int{ToxiproxyAPIPort}
	if r.k8s() { // a Kubernetes Service forwards only the ports it lists
		for _, p := range r.order {
			ports = append(ports, p.port)
		}
	}
	var extra []string
	if o := r.o.Own; o != nil && o.Loopback {
		extra = []string{"host.docker.internal:host-gateway"}
	}
	if o := r.o.OwnMySQL; o != nil && o.Loopback {
		extra = []string{"host.docker.internal:host-gateway"}
	}
	return stack.Service{
		ExtraHosts: extra,
		Name:       toxiproxyName, Kind: "toxiproxy", Image: ref, DevImage: dev,
		Command: []string{"-host=0.0.0.0", "-config=/config/toxiproxy.json"},
		Ports:   ports,
		Files:   []stack.File{{Target: "/config/toxiproxy.json", Content: string(conf)}},
		// measured 2026-11-30 on an Apple M1 Pro (16 GB), OrbStack with 8 CPUs and 8 GiB: peak 16 MiB
		MemEstimateMiB: 32,
		Hardened:       true,
	}, nil
}
