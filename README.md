# Failcraft

Failcraft is an open-source simulation platform for exploring how systems fail. A deterministic Rust engine (compiled to WASM) runs simulations in the browser, a static Next.js site presents them, and a Go CLI will follow.

```sh
make setup   # install toolchain targets, wasm-bindgen-cli, JS deps and Playwright browsers
make test    # run Rust and JS tests
```
