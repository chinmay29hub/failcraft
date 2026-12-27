# Embedded assets

Build output embedded into the CLI binary. Everything here except this file is git-ignored.

- `engine.wasm`: the WASI engine (`make cli-wasm`)
- `web/`: the static web UI (`make cli-web`)
- `<sim>/`: sim data, for example `flashsale/{presets,scenarios}` (`make cli-sims`)
