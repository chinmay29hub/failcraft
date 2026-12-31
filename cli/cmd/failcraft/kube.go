package main

import (
	"context"
	"errors"
	"fmt"
	"io"
	"math"
	"net"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/jackc/pgx/v5"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"sigs.k8s.io/kind/pkg/apis/config/defaults"
	kindversion "sigs.k8s.io/kind/pkg/cmd/kind/version"

	"github.com/chinmay29hub/failcraft/cli/internal/addons"
	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/faults"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/images"
	"github.com/chinmay29hub/failcraft/cli/internal/kube"
	"github.com/chinmay29hub/failcraft/cli/internal/kube/helm"
	"github.com/chinmay29hub/failcraft/cli/internal/kube/kind"
	"github.com/chinmay29hub/failcraft/cli/internal/kube/render"
	"github.com/chinmay29hub/failcraft/cli/internal/preflight"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/server"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// kubeSeams are the app's ways into the kind cluster; tests replace them, nil means the real one.
type kubeSeams struct {
	kind    kind.Provider
	open    func(ctx context.Context, home, cluster, ns string, live kube.LiveKubeconfig) (*kube.Cluster, error)
	helm    func(c *kube.Cluster) *helm.Runner
	forward func(ctx context.Context, c *kube.Cluster, pod string, port int) (string, func(), error)
	connect func(ctx context.Context, dsn string) (*pgx.Conn, error) // the run's superuser connection
}

// upFlags are the `up` flags the Kubernetes target reads.
type upFlags struct {
	design, profile          string
	yes, noUI, observability bool
	ui                       uiFlags
}

// kubeReady bounds each wait for workloads to turn ready.
const kubeReady = 5 * time.Minute

var profileNodes = map[string]int{"lean": 1, "full": 3}

func (a *app) kindManager(home string) *kind.Manager {
	if a.kube.kind != nil {
		return &kind.Manager{P: a.kube.kind, Home: home}
	}
	return kind.New(home)
}

// openCluster opens the cluster through its own kubeconfig; a guard refusal is exit 2.
func (a *app) openCluster(ctx context.Context, home, cluster string, m *kind.Manager) (*kube.Cluster, error) {
	open := a.kube.open
	if open == nil {
		open = kube.Open
	}
	c, err := open(ctx, home, cluster, cluster, m.Live)
	return c, kubeExit(err)
}

func (a *app) helmRunner(c *kube.Cluster) *helm.Runner {
	if a.kube.helm != nil {
		return a.kube.helm(c)
	}
	return helm.New(c)
}

func (a *app) pgConnect(ctx context.Context, dsn string) (*pgx.Conn, error) {
	if a.kube.connect != nil {
		return a.kube.connect(ctx, dsn)
	}
	return pgx.Connect(ctx, dsn)
}

func (a *app) portForward(ctx context.Context, c *kube.Cluster, pod string, port int) (string, func(), error) {
	if a.kube.forward != nil {
		return a.kube.forward(ctx, c, pod, port)
	}
	return c.PortForward(ctx, pod, port)
}

// kubeExit maps a Kubernetes guard refusal to exit 2; other errors keep exit 1.
func kubeExit(err error) error {
	if errors.Is(err, kube.ErrRefused) {
		return exitError{code: 2, err: err}
	}
	return err
}

// kubeProject is the sim's cluster (and namespace) name; anything but failcraft's own is exit 2.
func kubeProject(sim string) (string, error) {
	kube.Isolate()
	project, err := stack.ProjectName(sim)
	if err == nil {
		err = kube.ValidateName(project)
	}
	if err != nil {
		return "", exitError{code: 2, err: err}
	}
	return project, nil
}

// kubePlan renders the design for namespace project, with the add-ons it needs in install order, and evaluates
// this machine for it. The report is printed.
func (a *app) kubePlan(ctx context.Context, d flashsale.Design, project, profile string, secrets stack.Secrets, observability bool) (
	svcs []stack.Service, cat addons.Catalogue, names []string, refused bool, err error,
) {
	if _, ok := profileNodes[profile]; !ok {
		return nil, nil, nil, false, fmt.Errorf("unknown profile %q: use lean or full", profile)
	}
	imgs, err := images.Load()
	if err != nil {
		return nil, nil, nil, false, err
	}
	svcs, err = flashsale.Services(d, flashsale.RenderOptions{Images: imgs, Secrets: secrets, Observability: observability, Target: "k8s", Namespace: project})
	if err != nil {
		return nil, nil, nil, false, err
	}
	for _, s := range svcs {
		if s.Kube != nil && s.Kube.Rollout.Kind == "rolling_update" {
			return nil, nil, nil, false, fmt.Errorf("box %s: scheduled rolling updates run in simulation only", s.Box)
		}
	}
	if cat, err = addons.Load(); err != nil {
		return nil, nil, nil, false, err
	}
	list, err := cat.Order(flashsale.AddonsFor(d))
	if err != nil {
		return nil, nil, nil, false, err
	}
	mem := map[string]int{}
	for _, ad := range list {
		names = append(names, ad.Name)
		mem[ad.Name] = ad.MemMiB
	}
	mesh, err := flashsale.MeshOf(d)
	if err != nil {
		return nil, nil, nil, false, err
	}
	if mesh != nil {
		for _, n := range render.MeshNotes(*mesh, svcs) {
			_, _ = fmt.Fprintln(a.out, "! "+n)
		}
	}
	facts := preflight.Gather(ctx, a.docker, svcs, project, 0)
	report := preflight.EvaluateKube(preflight.KubeFacts{Docker: facts, CgroupVersion: facts.Info.CgroupVersion, Profile: profile, Mesh: mesh != nil}, svcs, imgs, mem)
	report.Print(a.out)
	return svcs, cat, names, report.Refused(), nil
}

// pgSelector finds the pod to forward to: the only one, or a CloudNativePG Cluster's current primary.
func pgSelector(d flashsale.Design, pg string) string {
	for _, b := range d.Boxes {
		if b.ID == pg && flashsale.PostgresReplicas(b) > 0 {
			return faults.PrimarySelector(pg)
		}
	}
	return "app.kubernetes.io/name=" + pg
}

// needMiB is the memory the workloads request from the nodes: each pod requests its service's estimate.
func needMiB(svcs []stack.Service) int {
	n := 0
	for _, s := range svcs {
		mem := s.MemEstimateMiB
		if s.Kube != nil {
			mem = max(mem, s.Kube.Requests.MemMiB)
		}
		n += mem * s.StartReplicas()
	}
	return n
}

// needCPUMilli is the CPU the workloads request from the nodes, as the render sets it: a workload's modeled
// request, or a capped service's one CPU.
func needCPUMilli(svcs []stack.Service) int {
	n := 0
	for _, s := range svcs {
		cpu := 0
		if s.CPUs > 0 {
			cpu = int(render.CapRequestMilli(int64(math.Round(s.CPUs * 1000))))
		}
		switch {
		case s.Kube == nil:
		case s.Kube.Requests.CPUMilli > 0:
			cpu = s.Kube.Requests.CPUMilli
		case s.Kube.Limits.CPUMilli > 0: // Kubernetes requests the limit when only a limit is set
			cpu = s.Kube.Limits.CPUMilli
		}
		n += cpu * s.StartReplicas()
	}
	return n
}

// laterPodNeeds is what the pods created after the cluster check request, as measured on kind: Envoy
// Gateway's proxy per gateway (envoy 100m/512Mi plus shutdown-manager 10m/32Mi) and Istio's waypoint
// for a mesh (100m, 128Mi).
func laterPodNeeds(d flashsale.Design) (cpuMilli, mib int) {
	g := len(d.IDsOfKind("gateway"))
	cpuMilli, mib = 110*g, 544*g
	if len(d.IDsOfKind("service_mesh")) > 0 {
		cpuMilli, mib = cpuMilli+100, mib+128
	}
	return cpuMilli, mib
}

func needsHPAMetrics(svcs []stack.Service) bool {
	return slices.ContainsFunc(svcs, func(s stack.Service) bool { return s.Kube.CPUAutoscaling() })
}

func renderKubeDesign(ns, sim string, d flashsale.Design, svcs []stack.Service) ([]render.Manifest, error) {
	capacity, err := flashsale.ClusterOf(d)
	if err != nil {
		return nil, err
	}
	var ms []render.Manifest
	if capacity == nil {
		ms, err = render.Render(ns, sim, svcs)
	} else {
		resources := stack.Resources{CPUMilli: capacity.CPUMilliPerNode, MemMiB: capacity.MemMiBPerNode}
		ms, err = render.RenderWithCapacity(ns, sim, svcs, capacity.Nodes, resources)
	}
	if err != nil {
		return nil, err
	}
	mesh, err := flashsale.MeshOf(d)
	if err != nil {
		return nil, err
	}
	if mesh != nil {
		var hosts []stack.Service
		for _, s := range svcs {
			if s.Kind == "checkout" || s.Kind == "payment" {
				hosts = append(hosts, s)
			}
		}
		policy, err := render.Mesh(ns, *mesh, hosts)
		if err != nil {
			return nil, err
		}
		render.OffWaypoint(ms, hosts)
		ms = append(ms, policy...)
	}
	chaos, err := flashsale.ChaosOf(d)
	if err != nil {
		return nil, err
	}
	for _, c := range chaos { // fail at up, not mid-run, on a fault Chaos Mesh cannot do
		if _, err := render.Chaos(ns, sim, "check", "check", "check", c); err != nil {
			return nil, err
		}
	}
	gateway, err := flashsale.GatewayOf(d)
	if err != nil || gateway == nil {
		return ms, err
	}
	build := render.Gateway
	if gateway.Tech == "traefik" {
		build = render.GatewayTraefik
	}
	entry, err := build(ns, *gateway)
	if err != nil {
		return nil, err
	}
	return append(ms, entry...), nil
}

// printClusterChecks prints a report's checks without the Docker summary lines.
func printClusterChecks(w io.Writer, r preflight.Report) {
	for _, it := range r.Items {
		mark := map[preflight.Level]string{preflight.OK: "✓", preflight.Warn: "!", preflight.Refuse: "✗"}[it.Level]
		_, _ = fmt.Fprintf(w, "%s %s: %s\n", mark, it.Check, it.Detail)
		if it.Hint != "" {
			_, _ = fmt.Fprintf(w, "    %s\n", it.Hint)
		}
	}
}

// chartVersion is the CLI version as a chart version (semver); a dev build is 0.0.0-dev.
func chartVersion() string {
	if version == "dev" {
		return "0.0.0-dev"
	}
	return strings.TrimPrefix(version, "v")
}

// upKube brings a design up on failcraft's own kind cluster. The state is saved right after the cluster opens, so
// `down` always finds what this created.
func (a *app) upKube(ctx context.Context, sim string, f upFlags) error {
	project, err := kubeProject(sim)
	if err != nil {
		return err
	}
	id, raw, d, err := realDesign(sim, f.design, "k8s")
	if err != nil {
		return err
	}
	if err := a.validateDesign(ctx, sim, raw); err != nil {
		return err
	}
	home, err := stack.Home()
	if err != nil {
		return err
	}
	prev, err := stack.LoadState(home, sim)
	secrets := prev.Secrets
	switch {
	case errors.Is(err, stack.ErrNoStack):
		if secrets, err = stack.NewSecrets(); err != nil {
			return err
		}
	case err != nil:
		return err
	case prev.Target != "k8s": // one target at a time
		return fmt.Errorf("a stack is already up (%s): run failcraft down --purge first", a.targetName(ctx, prev))
	}
	svcs, cat, names, refused, err := a.kubePlan(ctx, d, project, f.profile, secrets, f.observability)
	if err != nil {
		return err
	}
	if refused {
		return exitError{code: 2, err: errors.New("pre-flight found problems that block this run")}
	}
	ms, err := renderKubeDesign(project, sim, d, svcs)
	if err != nil {
		return err
	}
	gateways := d.IDsOfKind("gateway")
	prompt := fmt.Sprintf("Create kind cluster %s (%s, %d node(s)) and start %d workloads with add-ons %s? [y/N] ",
		project, f.profile, profileNodes[f.profile], len(svcs), strings.Join(names, ", "))
	if err := a.confirm(prompt, f.yes); err != nil {
		return err
	}

	m := a.kindManager(home)
	exists, err := m.Exists(project)
	if err != nil {
		return err
	}
	var port int
	switch {
	case exists && prev.Kube != nil && prev.Kube.EntryPort != 0: // the port mapping and the nodes are fixed at creation
		if prev.Kube.Profile != f.profile {
			return fmt.Errorf("kind cluster %s was created with profile %s: run failcraft down --purge to change it", project, prev.Kube.Profile)
		}
		port = prev.Kube.EntryPort
	case exists:
		return fmt.Errorf("kind cluster %s exists, but failcraft has no record of its entry port: run failcraft down --purge", project)
	default:
		if port, err = kind.FreePort(); err != nil {
			return err
		}
	}
	if _, err := m.Ensure(ctx, kind.Spec{Cluster: project, Profile: kind.Profile(f.profile), EntryHostPort: port}); err != nil {
		return kubeExit(err)
	}
	c, err := a.openCluster(ctx, home, project, m)
	if err != nil {
		return err
	}
	if err := stack.SaveState(home, stack.State{Sim: sim, DesignID: id, Project: project, Design: raw, Secrets: secrets,
		Observability: f.observability, Target: "k8s", CreatedAt: time.Now().UTC(),
		Kube: &stack.KubeState{Cluster: project, Namespace: project, Profile: f.profile, EntryPort: port, Addons: names}}); err != nil {
		return err
	}

	var loaded []string
	for _, s := range svcs {
		if !s.DevImage || slices.Contains(loaded, s.Image) {
			continue
		}
		archive, err := a.docker.ImageSave(ctx, s.Image)
		if err != nil {
			return err
		}
		if err := m.LoadImage(project, archive); err != nil {
			return err
		}
		loaded = append(loaded, s.Image)
	}
	runner := a.helmRunner(c)
	if err := cat.Install(ctx, runner, names, filepath.Join(home, "charts"), a.errOut); err != nil {
		return err
	}
	if needsHPAMetrics(svcs) {
		preflight.WaitMetricsAPI(ctx, c, 3*time.Minute)
	}
	laterCPU, laterMiB := laterPodNeeds(d)
	cr := preflight.EvaluateCluster(preflight.GatherCluster(ctx, c), needMiB(svcs)+laterMiB, needCPUMilli(svcs)+laterCPU, needsHPAMetrics(svcs), len(gateways) != 0)
	printClusterChecks(a.out, cr)
	if cr.Refused() {
		return exitError{code: 2, err: errors.New("the cluster cannot host this design")}
	}

	if len(d.IDsOfKind("service_mesh")) > 0 { // ambient: the namespace joins the mesh before its pods start
		if err := c.LabelNamespace(ctx, render.MeshNamespaceLabels); err != nil {
			return err
		}
	}
	y, err := render.YAML(ms)
	if err != nil {
		return err
	}
	if err := stack.WriteManifests(home, sim, y); err != nil {
		return err
	}
	ch, err := render.Chart(project, chartVersion(), ms)
	if err != nil {
		return err
	}
	if err := runner.Apply(ctx, helm.Release{Name: project, Namespace: project, Chart: ch, CreateNamespace: true, Wait: false}); err != nil {
		return err
	}

	// Postgres first: the checkout pods only turn ready once failcraft_app exists, and migrate creates it.
	pg := d.IDsOfKind("postgres")[0] // Unsupported() guarantees exactly one
	if err := c.WaitReady(ctx, kubeReady, a.errOut, pg); err != nil {
		return err
	}
	pods, err := c.ReadyPods(ctx, pgSelector(d, pg))
	if err != nil {
		return err
	}
	if len(pods) == 0 {
		return fmt.Errorf("postgres %q has no ready pod", pg)
	}
	hostport, stop, err := a.portForward(ctx, c, pods[0], postgresPort)
	if err != nil {
		return err
	}
	err = a.migrate(ctx, flashsale.SuperDSN(hostport, secrets.PGSuper), secrets.PGApp)
	stop()
	if err != nil {
		if flashsale.IsAuthError(err) {
			return fmt.Errorf("%w\nthe data volume predates this state: run `failcraft down --purge`", err)
		}
		return err
	}
	if err := c.WaitReady(ctx, kubeReady, a.errOut); err != nil {
		return err
	}
	if len(gateways) != 0 {
		if err := c.WaitGatewayProgrammed(ctx, gateways[0], kubeReady); err != nil {
			return err
		}
	}

	_, _ = fmt.Fprintf(a.out, "%s design %s is up (cluster %s, profile %s)\n", sim, id, project, f.profile)
	_, _ = fmt.Fprintf(a.out, "  entry  http://127.0.0.1:%d\n", port)
	_, _ = fmt.Fprintf(a.out, "  kubeconfig  %s  (only this file; failcraft never uses ~/.kube)\n", c.Kubeconfig)
	if f.noUI {
		return nil
	}
	return a.serveUI(ctx, sim, f.ui)
}

// downKube uninstalls the design's release and keeps the cluster (and its volumes); purge deletes the cluster and
// the state. A purge never opens the cluster, so a broken kubeconfig cannot block it.
func (a *app) downKube(ctx context.Context, home, sim, project string, purge, yes bool) error {
	kube.Isolate()
	if err := kube.ValidateName(project); err != nil {
		return exitError{code: 2, err: err}
	}
	m := a.kindManager(home)
	if purge {
		if err := a.confirm(fmt.Sprintf("delete kind cluster %s and all %s data? [y/N] ", project, sim), yes); err != nil {
			return err
		}
		if err := m.Delete(project); err != nil {
			return kubeExit(err)
		}
		if err := stack.RemoveState(home, sim); err != nil {
			return err
		}
		_, _ = fmt.Fprintf(a.out, "%s is down (cluster %s deleted)\n", sim, project)
		return nil
	}
	c, err := a.openCluster(ctx, home, project, m)
	if err != nil {
		return err
	}
	if err := a.helmRunner(c).Uninstall(ctx, project, project); err != nil {
		return err
	}
	_, _ = fmt.Fprintf(a.out, "%s is down (cluster %s kept; --purge deletes it)\n", sim, project)
	return nil
}

// doctorKube prints the Kubernetes pre-flight for a design and, when the cluster exists and opens, what the
// running cluster offers it.
func (a *app) doctorKube(ctx context.Context, sim string, d flashsale.Design, profile string) error {
	project, err := kubeProject(sim)
	if err != nil {
		return err
	}
	secrets, err := stack.NewSecrets()
	if err != nil {
		return err
	}
	svcs, _, _, refused, err := a.kubePlan(ctx, d, project, profile, secrets, false)
	if err != nil {
		return err
	}
	if _, err := renderKubeDesign(project, sim, d, svcs); err != nil {
		return err
	}
	home, err := stack.Home()
	if err != nil {
		return err
	}
	m := a.kindManager(home)
	if exists, err := m.Exists(project); err == nil && exists {
		c, err := a.openCluster(ctx, home, project, m)
		if err != nil {
			_, _ = fmt.Fprintf(a.out, "! cluster %s: %v\n", project, err)
		} else {
			laterCPU, laterMiB := laterPodNeeds(d)
			cr := preflight.EvaluateCluster(preflight.GatherCluster(ctx, c), needMiB(svcs)+laterMiB, needCPUMilli(svcs)+laterCPU, needsHPAMetrics(svcs), len(d.IDsOfKind("gateway")) != 0)
			printClusterChecks(a.out, cr)
			refused = refused || cr.Refused()
		}
	}
	if refused {
		return exitError{code: 2, err: errors.New("doctor found problems that block a run")}
	}
	return nil
}

// kubeStackLine is list's STACK line for a k8s stack, from its pods.
func (a *app) kubeStackLine(ctx context.Context, home, sim string, st stack.State) string {
	where := fmt.Sprintf("design %s on kind cluster %s", st.DesignID, st.Project)
	c, err := a.stateCluster(ctx, home, st)
	if err != nil {
		return fmt.Sprintf("%s (cluster unavailable: %v)", where, err)
	}
	pods, err := c.Client.CoreV1().Pods(c.Namespace).List(ctx, metav1.ListOptions{})
	if err != nil {
		return fmt.Sprintf("%s (cannot list pods: %v)", where, err)
	}
	if len(pods.Items) == 0 {
		return fmt.Sprintf("%s, stopped (cluster kept; run `failcraft up %s --target k8s --design %s` to start it)", where, sim, st.DesignID)
	}
	ready, err := c.ReadyPods(ctx, "")
	if err != nil {
		return fmt.Sprintf("%s (cannot list pods: %v)", where, err)
	}
	return fmt.Sprintf("%s, up %s, %d/%d pods ready", where, upFor(st), len(ready), len(pods.Items))
}

// stateCluster opens the cluster a k8s stack.json names; a name that is not failcraft's own is exit 2.
func (a *app) stateCluster(ctx context.Context, home string, st stack.State) (*kube.Cluster, error) {
	kube.Isolate()
	if st.Kube == nil {
		return nil, errors.New("stack.json has no Kubernetes section: run failcraft down --purge")
	}
	if err := kube.ValidateName(st.Kube.Cluster); err != nil {
		return nil, exitError{code: 2, err: fmt.Errorf("stack.json: %w", err)}
	}
	return a.openCluster(ctx, home, st.Kube.Cluster, a.kindManager(home))
}

// kubeServices renders the stack's services as `up --target k8s` did.
func kubeServices(d flashsale.Design, st stack.State) ([]stack.Service, error) {
	imgs, err := images.Load()
	if err != nil {
		return nil, err
	}
	return flashsale.Services(d, flashsale.RenderOptions{Images: imgs, Secrets: st.Secrets, Observability: st.Observability, Target: "k8s", Namespace: st.Kube.Namespace})
}

// kubeStackDeps connects to a stack on failcraft's kind cluster: the entry through the kind port mapping, the
// checkout pods and the payment and fault-proxy services through the API-server proxy, Postgres through a
// port-forward (ruling P8-2).
func (a *app) kubeStackDeps(ctx context.Context, st stack.State) (deps realrun.Deps, closeDB func(), err error) {
	home, err := stack.Home()
	if err != nil {
		return deps, nil, err
	}
	c, err := a.stateCluster(ctx, home, st)
	if err != nil {
		return deps, nil, err
	}
	d, err := flashsale.ParseDesign(st.Design)
	if err != nil {
		return deps, nil, err
	}
	svcs, err := kubeServices(d, st)
	if err != nil {
		return deps, nil, err
	}
	sel := func(box string) string { return "app.kubernetes.io/name=" + box }
	checkout, pay, pg := firstID(d, "checkout"), firstID(d, "payment"), firstID(d, "postgres")
	ep := realrun.Endpoints{LB: fmt.Sprintf("http://127.0.0.1:%d", st.Kube.EntryPort)}
	ep.ListCheckouts = func(ctx context.Context) ([]string, error) {
		pods, err := c.ReadyPods(ctx, sel(checkout))
		urls := make([]string, 0, len(pods))
		for _, p := range pods {
			urls = append(urls, c.PodProxyURL(p, servicePort))
		}
		return urls, err
	}
	if ep.Checkouts, err = ep.ListCheckouts(ctx); err != nil {
		return deps, nil, err
	}
	if pay != "" {
		ep.Fakepay = c.ServiceProxyURL(pay, servicePort)
	}
	// No Docker here: kill, restart, scale, cordon and deploy act through the API server, pause, loss and
	// partition through Chaos Mesh, latency and down through Toxiproxy.
	fx := &faults.Executor{Kube: c, Sim: st.Sim, Project: st.Project, Targets: faults.KubeTargets(d, false),
		ChaosMesh: slices.Contains(st.Kube.Addons, "chaos-mesh")}
	if slices.ContainsFunc(svcs, func(s stack.Service) bool { return s.Name == flashsale.ToxiproxyService }) {
		fx.Toxi = &faults.Toxiproxy{Base: c.ServiceProxyURL(flashsale.ToxiproxyService, flashsale.ToxiproxyAPIPort), HTTP: c.HTTP}
	}

	stop := func() {}
	connect := func(ctx context.Context) (*pgx.Conn, error) {
		pods, err := c.ReadyPods(ctx, pgSelector(d, pg))
		if err != nil {
			return nil, err
		}
		if len(pods) == 0 {
			return nil, fmt.Errorf("postgres %q has no ready pod: if the stack is down, run failcraft up %s --target k8s --design %s", pg, st.Sim, st.DesignID)
		}
		hostport, stopFwd, err := a.portForward(ctx, c, pods[0], postgresPort)
		if err != nil {
			return nil, err
		}
		conn, err := a.pgConnect(ctx, flashsale.SuperDSN(hostport, st.Secrets.PGSuper))
		if err != nil {
			stopFwd()
			return nil, err
		}
		stop = stopFwd
		return conn, nil
	}
	conn, err := connect(ctx)
	if err != nil {
		return deps, nil, fmt.Errorf("connect to postgres: %w", err)
	}
	closeDB = func() {
		_ = conn.Close(context.WithoutCancel(ctx))
		stop()
	}
	eng, err := a.eng(ctx)
	var env engine.Environment
	if err == nil {
		env, err = realrun.CaptureEnvironment(ctx, a.docker, svcs, version, "")
	}
	if err == nil {
		env.Target, env.ComposeVersion = "k8s", ""
		env.Kubernetes, err = a.kubeEnvironment(ctx, c, *st.Kube)
	}
	if err != nil {
		closeDB()
		return deps, nil, err
	}
	hc := *c.HTTP // client-cert auth to the API server, which proxies every admin call
	hc.Timeout = 10 * time.Second
	deps = realrun.Deps{Engine: eng, DB: conn, Endpoints: ep, Design: d, Env: env, HTTP: &hc, Faults: fx, SettleMax: 3 * time.Minute}
	// The async stores (stock KV, queue, pooler) are forwarded like Postgres and the workers go through the API
	// proxy, so the run seeds the stock and resets the workers as on Docker.
	eps, stopAsync, err := a.kubeAsyncEndpoints(ctx, c, svcs, fx.Toxi)
	if err == nil && len(ep.Checkouts) == 0 { // checkouts that read a store through a killed pod turn ready once its proxies are bounced
		deps.Endpoints.Checkouts, err = waitCheckouts(ctx, ep.ListCheckouts, 30*time.Second)
		if err != nil {
			err = fmt.Errorf("no checkout pod is ready: is the stack up? run `failcraft up %s --target k8s`: %w", st.Sim, err)
		}
	}
	if err == nil {
		deps.Async, deps.Endpoints.Jobs, err = asyncRunDeps(d, svcs, eps, st.Secrets, fx)
	}
	if err == nil {
		deps.Endpoints.Jobs, err = kubeJobPods(ctx, c, deps.Endpoints.Jobs)
	}
	if err != nil {
		stopAsync()
		closeDB()
		return deps, nil, err
	}
	closeDB = func() {
		_ = conn.Close(context.WithoutCancel(ctx))
		stop()
		stopAsync()
	}
	deps.KubeMetrics = kubeMetricReader(c, svcs)
	// A killed or restarted store is a new pod: its old forward is dead. Find the ready pod and forward again.
	deps.Reconnect = func(ctx context.Context) (*pgx.Conn, error) {
		stop()
		ctx, cancel := context.WithTimeout(ctx, 60*time.Second)
		defer cancel()
		for {
			conn, err := connect(ctx)
			if err == nil {
				return conn, nil
			}
			select {
			case <-ctx.Done():
				return nil, err
			case <-time.After(500 * time.Millisecond):
			}
		}
	}
	return deps, closeDB, nil
}

// kubeAsyncEndpoints is the endpoints map asyncRunDeps reads, as the Docker target publishes it: a stable local
// address (a relay that re-forwards when the pod is replaced) per port of each stateful async service (stock KV, queue, pooler), the API-proxy URL for each worker's
// admin port. stop closes every forward; it is safe to call on error.
func (a *app) kubeAsyncEndpoints(ctx context.Context, c *kube.Cluster, svcs []stack.Service, toxi *faults.Toxiproxy) (eps map[string]map[int]string, stop func(), err error) {
	eps = map[string]map[int]string{}
	var stops []func()
	var watchers sync.WaitGroup
	var once sync.Once
	// stop waits for the watchers too: none may still be polling the cluster when it returns.
	stop = func() {
		once.Do(func() {
			for _, s := range stops {
				s()
			}
			watchers.Wait()
		})
	}
	for _, s := range svcs {
		switch s.Kind {
		case "worker", "outbox_relay", "reservation_expiry", "reconciler", "order_saga":
			eps[s.Name] = map[int]string{servicePort: c.ServiceProxyURL(s.Name, servicePort)}
		case "cache_kv", "queue_stream", "nosql", "connection_pooler":
			sel, name := "app.kubernetes.io/name="+s.Name, s.Name
			eps[s.Name] = map[int]string{}
			for _, port := range s.Ports {
				upstream := net.JoinHostPort(name, strconv.Itoa(port))
				relay, hostport, err := startStoreRelay(ctx,
					func(ctx context.Context) ([]string, error) { return c.ReadyPods(ctx, sel) },
					func(ctx context.Context, pod string) (string, func(), error) { return a.portForward(ctx, c, pod, port) },
					nil)
				if err != nil {
					return nil, stop, fmt.Errorf("forward %s:%d: %w", name, port, err)
				}
				// A pod killed without a grace period leaves Toxiproxy's connections to it half open, and its Service
				// can black-hole new ones for minutes, so the workers' broker and store connections hang: bounce the
				// proxies at every start (a pod killed between runs) and whenever the ready pod changes (mid-run).
				cur := func(ctx context.Context) ([]string, error) { return c.ReadyPods(ctx, sel) }
				wctx, cancelWatch := context.WithCancel(context.WithoutCancel(ctx))
				watchers.Add(1)
				go func() {
					defer watchers.Done()
					watchReplaced(wctx, cur, time.Second, func() { bounceStore(wctx, toxi, upstream) })
				}()
				stops = append(stops, cancelWatch)
				bounceStore(ctx, toxi, upstream)
				stops = append(stops, relay.stop)
				eps[s.Name][port] = hostport
			}
		}
	}
	return eps, stop, nil
}

// watchReplaced calls onReplace whenever the ready pod behind pods is no longer the one it saw first, and then
// follows the new one. A poll that lists no ready pod or fails changes nothing.
func watchReplaced(ctx context.Context, pods func(context.Context) ([]string, error), every time.Duration, onReplace func()) {
	var seen string
	for {
		if ps, err := pods(ctx); err == nil && len(ps) > 0 && ps[0] != seen {
			if seen != "" {
				onReplace()
			}
			seen = ps[0]
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(every):
		}
	}
}

// bounceStore drops the connections of the Toxiproxy proxies in front of upstream, retrying while Toxiproxy cannot
// answer (its accept loop sits in a dial to a killed pod until that times out).
func bounceStore(ctx context.Context, toxi *faults.Toxiproxy, upstream string) {
	if toxi == nil {
		return
	}
	ctx, cancel := context.WithTimeout(ctx, 3*time.Minute)
	defer cancel()
	for toxi.Bounce(ctx, upstream) != nil {
		select {
		case <-ctx.Done():
			return
		case <-time.After(2 * time.Second):
		}
	}
}

// waitCheckouts polls until a checkout pod is ready.
func waitCheckouts(ctx context.Context, list func(context.Context) ([]string, error), limit time.Duration) ([]string, error) {
	ctx, cancel := context.WithTimeout(ctx, limit)
	defer cancel()
	for {
		if l, err := list(ctx); err == nil && len(l) > 0 {
			return l, nil
		}
		select {
		case <-ctx.Done():
			return nil, fmt.Errorf("none ready after %s", limit)
		case <-time.After(500 * time.Millisecond):
		}
	}
}

// kubeJobPods turns each job service into one endpoint per ready pod: reset, start and drain are per pod, and a
// Service would send each call to a different replica.
func kubeJobPods(ctx context.Context, c *kube.Cluster, jobs []realrun.JobEndpoint) ([]realrun.JobEndpoint, error) {
	var out []realrun.JobEndpoint
	for _, j := range jobs {
		pods, err := c.ReadyPods(ctx, "app.kubernetes.io/name="+j.Name)
		if err != nil {
			return nil, err
		}
		if len(pods) == 0 {
			return nil, fmt.Errorf("%s has no ready pod", j.Name)
		}
		for _, p := range pods {
			out = append(out, realrun.JobEndpoint{Name: p, URL: c.PodProxyURL(p, servicePort)})
		}
	}
	return out, nil
}

// kubeEnvironment describes the kind cluster for the run file.
func (a *app) kubeEnvironment(ctx context.Context, c *kube.Cluster, ks stack.KubeState) (*engine.KubeEnvironment, error) {
	sv, err := c.Client.Discovery().ServerVersion()
	if err != nil {
		return nil, err
	}
	nodes, err := c.Client.CoreV1().Nodes().List(ctx, metav1.ListOptions{})
	if err != nil {
		return nil, err
	}
	cat, err := addons.Load()
	if err != nil {
		return nil, err
	}
	runner := a.helmRunner(c)
	installed := map[string]string{}
	for _, n := range ks.Addons {
		ad, ok := cat[n]
		if !ok {
			continue
		}
		v, ok, err := runner.Installed(ad.Release, ad.Namespace)
		if err != nil {
			return nil, err
		}
		if ok {
			installed[n] = v
		}
	}
	return &engine.KubeEnvironment{KindVersion: kindversion.Version(), NodeImage: defaults.Image, ServerVersion: sv.GitVersion,
		Nodes: uint32(len(nodes.Items)), Profile: ks.Profile, Addons: installed}, nil //nolint:gosec // a handful of nodes
}

// kubeServiceViews is one view per rendered service: running when its workload exists, healthy when all its
// replicas are ready.
func (a *app) kubeServiceViews(ctx context.Context, home string, st stack.State, svcs []stack.Service) ([]server.ServiceView, error) {
	c, err := a.stateCluster(ctx, home, st)
	if err != nil {
		return nil, err
	}
	ready := map[string]bool{} // workload → all replicas ready
	add := func(name string, want *int32, got int32) {
		n := int32(1)
		if want != nil {
			n = *want
		}
		ready[name] = got == n
	}
	ds, err := c.Client.AppsV1().Deployments(c.Namespace).List(ctx, metav1.ListOptions{})
	if err != nil {
		return nil, err
	}
	for _, x := range ds.Items {
		add(x.Name, x.Spec.Replicas, x.Status.ReadyReplicas)
	}
	ss, err := c.Client.AppsV1().StatefulSets(c.Namespace).List(ctx, metav1.ListOptions{})
	if err != nil {
		return nil, err
	}
	for _, x := range ss.Items {
		add(x.Name, x.Spec.Replicas, x.Status.ReadyReplicas)
	}
	views := make([]server.ServiceView, 0, len(svcs))
	for _, s := range svcs {
		v := server.ServiceView{Name: s.Name, Box: s.Box, Kind: s.Kind, State: "missing"}
		if ok, exists := ready[s.Name]; exists {
			v.State, v.Health = "running", map[bool]string{true: "healthy", false: "starting"}[ok]
		}
		views = append(views, v)
	}
	return views, nil
}
