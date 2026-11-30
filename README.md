# Failcraft

Failcraft is an open-source simulation platform for exploring how systems fail. A deterministic Rust engine (compiled to WASM) runs simulations in the browser, a static Next.js site presents them, and a Go CLI runs the same designs on real containers (Docker).

```sh
make setup   # install toolchain targets, wasm-bindgen-cli, JS deps and Playwright browsers
make test    # run Rust and JS tests
```

Real mode needs Go 1.26 and Docker with Compose 2.23.1 or newer. Quick start:

```sh
make cli services-image && ./bin/failcraft up flashsale --design 1
```

`--target k8s` runs the same design on failcraft's own local kind cluster instead of Compose (see the Kubernetes target section of CONTRIBUTING.md).

See [CONTRIBUTING.md](CONTRIBUTING.md) for every command.
