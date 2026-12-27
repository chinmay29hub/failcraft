package stack

import (
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"time"

	"github.com/gofrs/flock"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
)

// State is what `failcraft up` remembers about a sim's stack between commands.
type State struct {
	Sim, DesignID, Project string
	Design                 json.RawMessage
	Secrets                Secrets
	Observability          bool
	OwnMySQL               string     `json:",omitempty"` // the --mysql DSN as given (it holds the password)
	OwnPostgres            string     `json:",omitempty"` // the --postgres DSN as given (it holds the password); "" = the Docker postgres container
	Target                 string     `json:",omitempty"` // "" or "docker" = Compose; "k8s" = failcraft's kind cluster
	Kube                   *KubeState `json:",omitempty"` // set when Target is "k8s"
	CreatedAt              time.Time
}

// KubeState is what `up --target k8s` remembers about its kind cluster.
type KubeState struct {
	Cluster, Namespace, Profile string
	EntryPort                   int // 127.0.0.1:<EntryPort> is the entry; fixed when the cluster is created
	Addons                      []string
}

// ErrNoStack means there is no state file: no stack was brought up (or it was purged).
var ErrNoStack = errors.New("no stack is up")

// ErrCorruptState means stack.json exists but cannot be parsed.
var ErrCorruptState = errors.New("stack.json is not valid")

// nameRE is the shape of a sim id and of a Compose project name; it also keeps both inside the home directory.
var nameRE = regexp.MustCompile(`^[a-z0-9][a-z0-9_-]{0,62}$`)

// Home is $FAILCRAFT_HOME, else <user config dir>/failcraft. It is created with mode 0700.
func Home() (string, error) {
	dir := os.Getenv("FAILCRAFT_HOME")
	if dir == "" {
		cfg, err := os.UserConfigDir()
		if err != nil {
			return "", fmt.Errorf("find the config directory (set FAILCRAFT_HOME): %w", err)
		}
		dir = filepath.Join(cfg, "failcraft")
	}
	if err := os.MkdirAll(dir, 0o700); err != nil { //nolint:gosec // the user's own FAILCRAFT_HOME
		return "", err
	}
	return dir, nil
}

// ProjectName is the Compose project of a sim: $FAILCRAFT_PROJECT, else "failcraft-<sim>".
func ProjectName(sim string) (string, error) {
	name := os.Getenv("FAILCRAFT_PROJECT")
	if name == "" {
		name = "failcraft-" + sim
	}
	return name, CheckProject(name)
}

// CheckProject refuses a Compose project name that is not one of failcraft's: "failcraft-" then lowercase
// letters, digits, - and _. Commands such as `down --purge` must never reach another project.
func CheckProject(name string) error {
	if !nameRE.MatchString(name) || !strings.HasPrefix(name, "failcraft-") || len(name) == len("failcraft-") {
		return fmt.Errorf("invalid project name %q: use failcraft- then lowercase letters, digits, - and _ (at most 63 characters)", name)
	}
	return nil
}

func simDir(home, sim string) (string, error) {
	if !nameRE.MatchString(sim) {
		return "", fmt.Errorf("invalid sim name %q", sim)
	}
	return filepath.Join(home, "stacks", sim), nil
}

// Dir is the directory of a sim's stack: Compose's project directory. Callers pass a valid sim id.
func Dir(home, sim string) string { return filepath.Join(home, "stacks", sim) }

// ComposePath is where the Compose file of a sim's stack lives. Callers pass a valid sim id.
func ComposePath(home, sim string) string { return filepath.Join(Dir(home, sim), "compose.json") }

// writeAtomic writes data to dir/name with mode 0600 through a temp file and a rename.
func writeAtomic(dir, name string, data []byte) error {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return err
	}
	f, err := os.CreateTemp(dir, name+".*.tmp") // mode 0600
	if err != nil {
		return err
	}
	_, err = f.Write(data)
	if cerr := f.Close(); err == nil {
		err = cerr
	}
	if err == nil {
		err = os.Rename(f.Name(), filepath.Join(dir, name))
	}
	if err != nil {
		_ = os.Remove(f.Name())
	}
	return err
}

// SaveState writes stacks/<sim>/stack.json (mode 0600; it holds the database passwords).
func SaveState(home string, s State) error {
	dir, err := simDir(home, s.Sim)
	if err != nil {
		return err
	}
	b, err := json.Marshal(s)
	if err != nil {
		return err
	}
	return writeAtomic(dir, "stack.json", append(b, '\n'))
}

// WriteCompose writes the stack's Compose file (mode 0600: it holds the database passwords).
func WriteCompose(home, sim string, b []byte) error {
	dir, err := simDir(home, sim)
	if err != nil {
		return err
	}
	return writeAtomic(dir, "compose.json", b)
}

// WriteManifests writes the stack's rendered Kubernetes objects (mode 0600: the Secrets hold the database passwords).
func WriteManifests(home, sim string, b []byte) error {
	dir, err := simDir(home, sim)
	if err != nil {
		return err
	}
	return writeAtomic(dir, "manifests.yaml", b)
}

// LoadState reads stacks/<sim>/stack.json; a missing file wraps ErrNoStack.
func LoadState(home, sim string) (State, error) {
	dir, err := simDir(home, sim)
	if err != nil {
		return State{}, err
	}
	s, err := readState(dir, sim)
	if err != nil || s.Secrets.hasAsyncSecrets() {
		return s, err
	}
	// A second CLI may be loading the same legacy state. Reread under the upgrade lock so
	// each process uses the credentials that were persisted by the first successful upgrade.
	lock := flock.New(filepath.Join(dir, "stack.json.lock"), flock.SetPermissions(0o600))
	if err := lock.Lock(); err != nil {
		return State{}, fmt.Errorf("lock legacy stack credentials: %w", err)
	}
	defer func() { _ = lock.Close() }()
	s, err = readState(dir, sim)
	if err != nil || s.Secrets.hasAsyncSecrets() {
		return s, err
	}
	if err := s.Secrets.fillAsyncSecrets(); err != nil {
		return State{}, err
	}
	b, err := json.Marshal(s)
	if err != nil {
		return State{}, err
	}
	if err := writeAtomic(dir, "stack.json", append(b, '\n')); err != nil {
		return State{}, fmt.Errorf("persist upgraded stack credentials: %w", err)
	}
	return s, nil
}

func readState(dir, sim string) (State, error) {
	b, err := os.ReadFile(filepath.Join(dir, "stack.json")) //nolint:gosec // dir is built from a validated sim id
	if errors.Is(err, fs.ErrNotExist) {
		return State{}, fmt.Errorf("%s: %w", sim, ErrNoStack)
	}
	if err != nil {
		return State{}, err
	}
	var s State
	if err := json.Unmarshal(b, &s); err != nil {
		return State{}, fmt.Errorf("%s/stack.json: %w: %w", dir, ErrCorruptState, err)
	}
	return s, nil
}

// RemoveState deletes the state, the Compose file and the manifests of a sim; there is nothing to do when they are gone.
func RemoveState(home, sim string) error {
	dir, err := simDir(home, sim)
	if err != nil {
		return err
	}
	for _, name := range []string{"stack.json", "compose.json", "manifests.yaml"} {
		if err := os.Remove(filepath.Join(dir, name)); err != nil && !errors.Is(err, fs.ErrNotExist) {
			return err
		}
	}
	return nil
}

// Endpoints maps service → container port → "127.0.0.1:<published port>" for every published port.
// Ports are published on 127.0.0.1 only (Compose renders "127.0.0.1::<port>").
func Endpoints(cs []docker.Container) map[string]map[int]string {
	out := map[string]map[int]string{}
	for _, c := range cs {
		for _, p := range c.Publishers {
			if p.PublishedPort == 0 {
				continue
			}
			if out[c.Service] == nil {
				out[c.Service] = map[int]string{}
			}
			out[c.Service][p.TargetPort] = "127.0.0.1:" + strconv.Itoa(p.PublishedPort)
		}
	}
	return out
}
