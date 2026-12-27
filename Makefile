.PHONY: dev setup schema schema-check wasm engine-assets test e2e lighthouse visual visual-update goldens ci cli go-test go-lint services-image patroni-image go-integration perf cli-sims wasi cli-wasm cli-web cli-assets e2e-real nightly-real scripts-test xval go-vet-k8s k8s-it freeze-goldens release-check release-snapshot services-image-multiarch

VERSION ?= dev
GORELEASER_VERSION ?= v2.20.3
ACTIONLINT_VERSION ?= v1.7.7
GORELEASER = $(shell command -v goreleaser >/dev/null 2>&1 && echo goreleaser || echo go run github.com/goreleaser/goreleaser/v2@$(GORELEASER_VERSION))
ACTIONLINT = $(shell command -v actionlint >/dev/null 2>&1 && echo actionlint || echo go run github.com/rhysd/actionlint/cmd/actionlint@$(ACTIONLINT_VERSION))
.DEFAULT_GOAL := dev
GO_MODULES := cli services

# Clean clone to a running web app: needs rustup, node, pnpm, go installed.
dev: setup engine-assets
	pnpm --filter @failcraft/web dev

setup:
	rustup target add wasm32-unknown-unknown wasm32-wasip1
	@v=$$(awk '/^name = "wasm-bindgen"$$/ {f=1; next} f && /^version = / {gsub(/"/,"",$$3); print $$3; exit}' Cargo.lock); \
	if [ -n "$$v" ]; then cargo install wasm-bindgen-cli --locked --version $$v; \
	else echo "wasm-bindgen not found in Cargo.lock; skipping wasm-bindgen-cli install"; fi
	go install github.com/golangci/golangci-lint/v2/cmd/golangci-lint@v2.15.0
	pnpm install
	pnpm --filter @failcraft/web exec playwright install

schema:
	cargo run --locked -p failcraft-schema --bin export-schemas && pnpm --filter @failcraft/schema-ts gen

schema-check:
	cargo run --locked -p failcraft-schema --bin export-schemas -- --check && pnpm --filter @failcraft/schema-ts gen --check

wasm:
	cargo build --locked -p failcraft-engine-wasm --target wasm32-unknown-unknown --release && wasm-bindgen --target web --out-dir packages/engine-wasm/pkg target/wasm32-unknown-unknown/release/failcraft_engine_wasm.wasm

wasi:
	cargo build --locked -p failcraft-engine-wasi --target wasm32-wasip1 --release

engine-assets:
	$(MAKE) wasm && pnpm --filter @failcraft/engine-client build-worker

test:
	cargo test --locked --workspace && $(MAKE) engine-assets && pnpm -r test

e2e:
	$(MAKE) engine-assets && pnpm --filter @failcraft/web build && pnpm --filter @failcraft/web e2e

lighthouse:
	@set -e; cd apps/web; test -f out/index.html; \
	if curl --silent --output /dev/null http://127.0.0.1:4173/; then echo 'Port 4173 is already serving HTTP'; exit 1; fi; \
	./node_modules/.bin/serve out --no-port-switching -l tcp://127.0.0.1:4173 & \
	server=$$!; \
	trap 'kill "$$server" 2>/dev/null || true; wait "$$server" 2>/dev/null || true' EXIT; \
	for attempt in 1 2 3 4 5 6 7 8 9 10; do \
		kill -0 "$$server"; \
		if curl --silent --fail --output /dev/null http://127.0.0.1:4173/; then break; fi; \
		sleep 1; \
	done; \
	curl --silent --show-error --fail --output /dev/null http://127.0.0.1:4173/; \
	node scripts/lighthouse.mjs http://127.0.0.1:4173 ../../tmp/lighthouse

visual:
	$(MAKE) engine-assets && pnpm --filter @failcraft/web build && FAILCRAFT_VISUAL=1 pnpm --filter @failcraft/web exec playwright test e2e/visual.spec.ts --project=chromium

visual-update:
	$(MAKE) engine-assets && pnpm --filter @failcraft/web build && FAILCRAFT_VISUAL=1 pnpm --filter @failcraft/web exec playwright test e2e/visual.spec.ts --project=chromium --update-snapshots

goldens:
	UPDATE_GOLDENS=1 cargo test --locked -p failcraft-registry --test golden

# Owner only, right before the first release of an engine version: copies testdata/goldens/*.json to
# testdata/goldens/released/<engine version>/ (refuses if any case was recorded on another version).
freeze-goldens:
	node scripts/release-check.mjs freeze

# Everything a release needs: script tests, frozen goldens + consistent versions + no untracked files,
# schemas in sync, workflow lint, GoReleaser config.
release-check: scripts-test
	node scripts/release-check.mjs check
	$(MAKE) schema-check
	$(ACTIONLINT) .github/workflows/*.yml
	$(GORELEASER) check

# Local dry run: builds every platform archive under dist/. Publishes and signs nothing.
release-snapshot: cli-assets
	node scripts/engine-archive.mjs pack dist-engine --base https://example.invalid/
	$(GORELEASER) release --snapshot --clean --skip=publish,sign

# Single-platform builds, no push (the release job builds both with QEMU and pushes by digest).
services-image-multiarch:
	docker buildx build --platform linux/amd64 -t failcraft-services:multiarch-amd64 services
	docker buildx build --platform linux/arm64 -t failcraft-services:multiarch-arm64 services

perf:
	cargo test --release --locked -p failcraft-sim-flashsale --test perf -- --ignored --nocapture
	$(MAKE) wasm
	FAILCRAFT_PERF=1 pnpm --filter @failcraft/engine-wasm exec vitest run test/perf.test.ts

xval:
	cargo test --release --locked -p failcraft-sim-flashsale --test xval -- --ignored --nocapture

ci:
	cargo fmt --check
	cargo clippy --locked --workspace --all-targets -- -D warnings
	$(MAKE) schema-check
	$(MAKE) test
	$(MAKE) xval
	pnpm typecheck
	pnpm lint
	$(MAKE) e2e
	$(MAKE) go-lint
	$(MAKE) go-test
	$(MAKE) scripts-test

scripts-test:
	node --test scripts/*.test.mjs

cli: cli-assets
	cd cli && go build -trimpath -ldflags "-X main.version=$(VERSION)" -o ../bin/failcraft ./cmd/failcraft

cli-sims:
	rm -rf cli/internal/assets/dist/flashsale
	mkdir -p cli/internal/assets/dist/flashsale
	cp -R testdata/flashsale/presets testdata/flashsale/scenarios testdata/flashsale/profiles cli/internal/assets/dist/flashsale/

cli-wasm: wasi
	mkdir -p cli/internal/assets/dist
	cp target/wasm32-wasip1/release/failcraft-engine-wasi.wasm cli/internal/assets/dist/engine.wasm

cli-web: engine-assets
	pnpm --filter @failcraft/web build
	rm -rf cli/internal/assets/dist/web
	cp -R apps/web/out cli/internal/assets/dist/web

cli-assets: cli-wasm cli-sims cli-web

go-test: cli-wasm cli-sims
	for m in $(GO_MODULES); do (cd $$m && go test -race ./...) || exit 1; done

go-lint:
	for m in $(GO_MODULES); do (cd $$m && golangci-lint run ./...) || exit 1; done

# Compile-checks the owner-only k8s-tagged code (go-lint lints it via .golangci.yml build-tags). Runs no test.
go-vet-k8s:
	cd cli && go vet -tags k8s ./...

# Owner only (rulings P8-4, P8-5): creates a real kind cluster on local Docker. Refuses when run by automation.
# The refusal runs before anything builds, also under make -j.
k8s-it:
	@test -z "$$CLAUDECODE" || { echo "k8s-it is owner-only: run it from your own terminal"; exit 1; }
	$(MAKE) cli-wasm cli-sims services-image
	cd cli && FAILCRAFT_K8S_IT=1 go test -tags k8s -count=1 -timeout 60m ./...

services-image:
	docker build -t failcraft-services:dev services

patroni-image:
	docker build -t failcraft-patroni:dev cli/internal/flashsale/patroni

go-integration: services-image
	for m in $(GO_MODULES); do (cd $$m && go test -race -tags integration -count=1 ./...) || exit 1; done

e2e-real: cli services-image
	cd cli && go test -tags e2e -count=1 -timeout 45m ./e2e/...

NIGHTLY_DIR ?= $(CURDIR)/tmp/nightly
NIGHTLY_ENV = FAILCRAFT_HOME="$(NIGHTLY_DIR)/home" FAILCRAFT_PROJECT=failcraft-nightly

nightly-real: cli services-image
	mkdir -p "$(NIGHTLY_DIR)" && rm -f "$(NIGHTLY_DIR)/accuracy.jsonl" "$(NIGHTLY_DIR)/summary.md"
	$(NIGHTLY_ENV) ./bin/failcraft up flashsale --design 4 --yes --no-ui && \
	  $(NIGHTLY_ENV) ./bin/failcraft calibrate flashsale --quick --out "$(NIGHTLY_DIR)/profile.json"; status=$$?; \
	  $(NIGHTLY_ENV) ./bin/failcraft down --purge --yes; cleanup=$$?; \
	  if [ $$status -ne 0 ]; then exit $$status; fi; exit $$cleanup
	cd cli && FAILCRAFT_PROFILE="$(NIGHTLY_DIR)/profile.json" FAILCRAFT_ACCURACY_OUT="$(NIGHTLY_DIR)/accuracy.jsonl" \
	  go test -tags e2e -count=1 -timeout 45m ./e2e/...; gate=$$?; \
	  go run ./cmd/accuracy-report -in "$(NIGHTLY_DIR)/accuracy.jsonl" -history "$(NIGHTLY_DIR)/accuracy-history.jsonl" \
	    -summary "$(NIGHTLY_DIR)/summary.md" || exit 1; exit $$gate
