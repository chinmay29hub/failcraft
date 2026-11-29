.PHONY: setup schema schema-check wasm engine-assets test e2e goldens ci cli go-test go-lint services-image go-integration

VERSION ?= dev
GO_MODULES := cli services

setup:
	rustup target add wasm32-unknown-unknown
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

engine-assets:
	$(MAKE) wasm && pnpm --filter @failcraft/engine-client build-worker

test:
	cargo test --locked --workspace && $(MAKE) engine-assets && pnpm -r test

e2e:
	$(MAKE) engine-assets && pnpm --filter @failcraft/web build && pnpm --filter @failcraft/web e2e

goldens:
	UPDATE_GOLDENS=1 cargo test --locked -p failcraft-registry --test golden

ci:
	cargo fmt --check
	cargo clippy --locked --workspace --all-targets -- -D warnings
	$(MAKE) schema-check
	$(MAKE) test
	pnpm typecheck
	pnpm lint
	$(MAKE) e2e

cli:
	cd cli && go build -trimpath -ldflags "-X main.version=$(VERSION)" -o ../bin/failcraft ./cmd/failcraft

go-test:
	for m in $(GO_MODULES); do (cd $$m && go test -race ./...) || exit 1; done

go-lint:
	for m in $(GO_MODULES); do (cd $$m && golangci-lint run ./...) || exit 1; done

services-image:
	docker build -t failcraft-services:dev services

go-integration: services-image
	for m in $(GO_MODULES); do (cd $$m && go test -race -tags integration ./...) || exit 1; done
