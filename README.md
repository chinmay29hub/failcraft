<div align="center">

<img src=".github/assets/logo.svg" alt="Failcraft logo" width="84" height="84">

# Failcraft

### 💥 Break your system on purpose, before production does.

Design a system. Throw a crowd at it. Watch _exactly_ where and why it breaks.<br>
Then fix it, and run it again. Same seed, same result, every time.

<br>

<a href="https://failcraft.vercel.app/sim/flashsale/#preset=01-naive-rmw"><img alt="Try it live" src="https://img.shields.io/badge/%E2%96%B6%20%20TRY%20IT%20LIVE-22d3ee?style=for-the-badge&labelColor=0a0a0a"></a>
<a href="https://failcraft.vercel.app/docs/"><img alt="Docs" src="https://img.shields.io/badge/%F0%9F%93%96%20%20DOCS-1f1f1f?style=for-the-badge"></a>
<a href="https://failcraft.vercel.app/scenarios/"><img alt="Scenarios" src="https://img.shields.io/badge/%F0%9F%8E%AC%20%20SCENARIOS-1f1f1f?style=for-the-badge"></a>

<br>

<img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-22d3ee?style=flat-square">
<img alt="Status: early" src="https://img.shields.io/badge/status-early%20%C2%B7%200.2-f59e0b?style=flat-square">
<img alt="Runs in your browser" src="https://img.shields.io/badge/runs%20in-your%20browser-22d3ee?style=flat-square&logo=googlechrome&logoColor=white">
<img alt="Deterministic" src="https://img.shields.io/badge/results-deterministic-22c55e?style=flat-square">
<img alt="PRs welcome" src="https://img.shields.io/badge/PRs-welcome-22c55e?style=flat-square">

<img alt="Rust" src="https://img.shields.io/badge/Rust-engine-000000?style=flat-square&logo=rust&logoColor=white">
<img alt="WebAssembly" src="https://img.shields.io/badge/WebAssembly-654FF0?style=flat-square&logo=webassembly&logoColor=white">
<img alt="Next.js" src="https://img.shields.io/badge/Next.js-web-000000?style=flat-square&logo=nextdotjs&logoColor=white">
<img alt="Go" src="https://img.shields.io/badge/Go-CLI-00ADD8?style=flat-square&logo=go&logoColor=white">
<img alt="Docker" src="https://img.shields.io/badge/Docker-real%20mode-2496ED?style=flat-square&logo=docker&logoColor=white">
<img alt="Kubernetes" src="https://img.shields.io/badge/Kubernetes-kind-326CE5?style=flat-square&logo=kubernetes&logoColor=white">

<br><br>

<a href="https://failcraft.vercel.app/sim/flashsale/#preset=01-naive-rmw"><img src=".github/assets/failing-run.gif" alt="A flash sale of 500 units. 2,000 buyers arrive. The naive checkout sells 764 and the Oversold counter turns red at 264." width="820"></a>

<sub>🎞️ A recording. <b>Click it</b> to open the full workspace and run it yourself.</sub>

</div>

<br>

> 🛒 **The run above is real.** 2,000 buyers race for 500 units. A checkout that reads the stock, subtracts one and writes it back sells **764** of them. That is the bug that oversold a famous 2012 sale, and you can reproduce it in a few seconds, with no account and no server.

## ✨ Why you will like it

<table>
<tr>
<td width="33%" valign="top">

### 🧪 It is a lab, not a slideshow

Change a box, press **Run**, see what happens. Swap a lock for a queue. Add a cache. Kill a pod. The result tells you _the moment it first went wrong_.

</td>
<td width="33%" valign="top">

### 🌐 Runs in your browser

A Rust engine compiled to WebAssembly. No backend, no sign-up, nothing to install. Share a link and your friend sees the same failure.

</td>
<td width="33%" valign="top">

### 🎯 Deterministic

Same design + same seed = the same result, bit for bit, in native, wasm and the browser. A bug you find is a bug you can hand to someone.

</td>
</tr>
<tr>
<td valign="top">

### ⚡ Two engines

**Exact** replays every single event. **Flow** is a fast analytic estimate for huge scales, cross-checked against Exact.

</td>
<td valign="top">

### 🐳 Then do it for real

The same design runs on real Postgres, Redis, brokers and a throwaway local Kubernetes cluster. The same checks judge both, so you see how far to trust the model.

</td>
<td valign="top">

### 🧩 Embed anywhere

Drop a live, failing run into a blog post or a slide with one `<iframe>`. Readers can open it and change the design.

</td>
</tr>
</table>

## 🎮 A 30-second tour

1. **Open** the [workspace](https://failcraft.vercel.app/sim/flashsale/#preset=01-naive-rmw). It loads the broken checkout, but nothing runs yet.
2. **Press Run.** Watch **Oversold** turn red and the stock go negative.
3. **Click "Show where it broke."** It jumps to the very first oversell on the timeline.
4. **Click "Try the fix."** It loads the design with one atomic `UPDATE`. Press Run again: **Oversold drops to 0**. 🟢

## 🎬 17 presets, ready to play

Every title opens the workspace on that design. There are 17 presets and 16 story pages.

|     | Story                     | Open                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| :-: | ------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 🐛  | **The bug and its fixes** | [`01` naive read-modify-write](https://failcraft.vercel.app/sim/flashsale/#preset=01-naive-rmw) · [`02` `SELECT … FOR UPDATE`](https://failcraft.vercel.app/sim/flashsale/#preset=02-select-for-update) · [`03` optimistic retry](https://failcraft.vercel.app/sim/flashsale/#preset=03-optimistic-retry) · [`04` conditional `UPDATE`](https://failcraft.vercel.app/sim/flashsale/#preset=04-conditional-update)                                                                                                                                                                                                                                                                                                                     |
| 🚀  | **Scaling the fix**       | [`05` group commit](https://failcraft.vercel.app/sim/flashsale/#preset=05-group-commit) · [`06` row per unit](https://failcraft.vercel.app/sim/flashsale/#preset=06-row-per-unit) · [`07` bucketed stock](https://failcraft.vercel.app/sim/flashsale/#preset=07-bucketed) · [`08` Redis queue](https://failcraft.vercel.app/sim/flashsale/#preset=08-redis-queue)                                                                                                                                                                                                                                                                                                                                                                     |
| 🎟️  | **Taming the crowd**      | [`09` waiting room](https://failcraft.vercel.app/sim/flashsale/#preset=09-waiting-room) · [`10` lottery](https://failcraft.vercel.app/sim/flashsale/#preset=10-lottery)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| ☸️  | **Kubernetes incidents**  | [`11` HPA spike](https://failcraft.vercel.app/sim/flashsale/#preset=11-k8s-hpa-spike) · [`12` rolling-update headroom](https://failcraft.vercel.app/sim/flashsale/#preset=12-k8s-rolling-headroom) · [`13` sidecar limit](https://failcraft.vercel.app/sim/flashsale/#preset=13-k8s-sidecar-limit) · [`14` replica connections](https://failcraft.vercel.app/sim/flashsale/#preset=14-k8s-replica-connections) · [`15` smaller deploy](https://failcraft.vercel.app/sim/flashsale/#preset=15-k8s-deploy-smaller) · [`16` liveness probe on the DB](https://failcraft.vercel.app/sim/flashsale/#preset=16-k8s-liveness-db) · [`17` retry amplification](https://failcraft.vercel.app/sim/flashsale/#preset=17-k8s-retry-amplification) |

<p align="center">
  <img src=".github/assets/workspace-failing.png" alt="The Failcraft workspace after a failing run: a FAIL banner, red Oversold and Stock-left counters, and the design drawn as connected boxes." width="900">
</p>

## 🧩 Put a failing run in your own page

GitHub cannot show an `<iframe>`, but your blog, docs and slides can. This is the same player the GIF above was recorded from:

```html
<iframe
  src="https://failcraft.vercel.app/embed/?preset=01-naive-rmw"
  title="Failcraft: naive checkout oversells"
  width="960" height="300" style="border:0" loading="lazy"></iframe>
```

`?preset=` takes any id from the table above. The player stores nothing and has an **Open in Failcraft** link, so readers can change the design themselves.

## 🛠️ Run it on your machine

You need [Rust](https://rustup.rs), Node 22.12+ with pnpm 11.22, and Go 1.26 (Go only for real mode). Exact versions are in [CONTRIBUTING.md](CONTRIBUTING.md#prerequisites).

```sh
git clone https://github.com/chinmay29hub/failcraft
cd failcraft
make setup                                    # wasm targets, wasm-bindgen-cli, pnpm install, Playwright
make engine-assets                            # build the wasm engine and worker the site loads
pnpm --filter @failcraft/web dev              # http://127.0.0.1:3000
```

## 📦 Install the CLI

The browser lab needs no install. The `failcraft` CLI runs the same design on real containers.

```sh
brew install --cask chinmay29hub/tap/failcraft    # macOS and Linux with Homebrew
```

```sh
curl -fsSL https://github.com/chinmay29hub/failcraft/releases/latest/download/install.sh | sh   # installs to ~/.local/bin
```

The script checks the SHA-256 checksum, and the cosign signature when `cosign` is installed. Set `FAILCRAFT_VERSION` to pin a version and `FAILCRAFT_INSTALL_DIR` to change the folder. Archives for macOS, Linux and Windows are on the [releases page](https://github.com/chinmay29hub/failcraft/releases).

## 🐳 Real mode: the same design on real containers

With the CLI installed, `failcraft doctor flashsale` and `failcraft up flashsale --design 1` work as shown below. To build it from source instead:

```sh
make cli services-image                       # bin/failcraft and the failcraft-services:dev image
./bin/failcraft doctor flashsale              # can this machine run it?
./bin/failcraft up flashsale --design 1       # start the stack and open the lab UI
./bin/failcraft down                          # stop it (down --purge also removes data)
```

`--target k8s` runs it on Failcraft's own throwaway [kind](https://kind.sigs.k8s.io) cluster instead of Compose. Docker needs about 8 GB of memory. Which technologies run on real software, and which stay model-only, is in the [real-mode catalogue](apps/web/content/docs/real-catalogue.mdx).

## 🏗️ How it fits together

```mermaid
flowchart LR
  S[schema/ Rust types] --> E[engine/ + sims/ Rust]
  E -->|wasm-bindgen| W[packages/engine-wasm + engine-client]
  W --> A[apps/web Next.js static site]
  E -->|WASI + wazero| C[cli/ failcraft]
  C -->|Compose or kind| R[services/ real containers]
  C -->|local API + embedded UI| A
  T[testdata/ goldens, conformance] -.-> E
  T -.-> R
```

The same design JSON runs in the model (Exact or Flow) and on real software. The engine judges both with the same checks, and golden hashes keep native, wasm and browser results identical.

| Folder                             | What                                                                                            |
| ---------------------------------- | ----------------------------------------------------------------------------------------------- |
| [`schema/`](schema/README.md)      | Wire and file contracts (Rust is the source of truth; JSON Schema and TypeScript are generated) |
| [`engine/`](engine/README.md)      | Deterministic engine: core, flow, registry, wasm and WASI builds                                |
| [`sims/`](sims/README.md)          | Simulations: a toy queue and the Flash Sale model, UI logic and content                         |
| [`packages/`](packages)            | `schema-ts`, `engine-wasm`, `engine-client` (TypeScript)                                        |
| [`apps/web/`](apps/web/README.md)  | Next.js static site, the workspace UI, docs and Playwright e2e                                  |
| [`cli/`](cli/README.md)            | The `failcraft` CLI (Go): real mode, local API, calibration                                     |
| [`services/`](services/README.md)  | Real-mode services (Go), built into `failcraft-services:dev`                                    |
| [`testdata/`](testdata/README.md)  | Goldens, conformance vectors, presets, cross-validation spec                                    |
| [`research/`](research/README.md)  | Research notes the box pages cite as sources                                                    |
| [`scripts/`](scripts/README.md)    | Node scripts (engine archive, installer tests)                                                  |
| [`.github/`](.github/WORKFLOWS.md) | CI, release, CodeQL and Kubernetes workflows, issue and PR templates                            |

## 🧪 Testing

`make ci` is what CI runs on a pull request. The rest of the matrix (`make e2e`, `make xval`, `make go-test`, `make go-integration`, `make e2e-real` and more) is in [CONTRIBUTING.md](CONTRIBUTING.md#commands).

## 🔒 Safety first

- Real mode runs only on your **local Docker** or on Failcraft's own **`kind-failcraft-*`** cluster. It never uses a remote or ambient cluster: no `--kube-context`, no `~/.kube`, no bring-your-own kubeconfig. This is enforced in code and tested.
- The local API listens on **loopback only**, with a session token, Host and Origin checks and CSRF protection. Stack admin endpoints are unauthenticated and bound to random loopback ports.
- With `--postgres <dsn>`, Failcraft touches only the `failcraft_flashsale` schema on that instance.

Found a vulnerability? Please follow [SECURITY.md](SECURITY.md) and do not open a public issue.

## 🚧 Status

Failcraft is **early** (engine 0.2.0). Designs, checks and results can still change between versions, and the engine version is bumped when behaviour changes. The CLI is published for macOS, Linux and Windows (see [Install the CLI](#-install-the-cli)). See the [changelog](CHANGELOG.md) for what is new.

## 🤝 Contributing

Bug reports, new boxes, new failure scenarios and docs fixes are all welcome. New here? Pick a [good first issue](https://github.com/chinmay29hub/failcraft/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22). Start with [CONTRIBUTING.md](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md). Open an [issue](https://github.com/chinmay29hub/failcraft/issues/new/choose) before a large change so we can agree on the approach.

Got a real outage story? A public post-mortem makes the best scenario. Tell us about it. 📝

## 📄 Licence

Apache-2.0, see [LICENSE](LICENSE). Dependencies must be OSI-licensed. Failcraft is not affiliated with the companies named in its stories, which summarise public sources.

<div align="center">

<br>

**If this made you wince at your own checkout code, a ⭐ helps others find it.**

<sub>Built with 🦀 Rust, 🌐 WebAssembly and a healthy fear of the word "should".</sub>

</div>
