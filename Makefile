SHELL := /bin/bash
ROOT  := $(shell pwd)
VENV  := engine/.venv
PY    := $(VENV)/bin/python
JOBS  ?= $(shell nproc 2>/dev/null || echo 4)

.PHONY: setup native deps deps-local models desktop desktop-dev sidecar windows windows-engine docker docker-org build test ui-check dev local local-demo docker docker-check docker-up docker-down docker-logs docker-run doctor clean help

help: ## Show targets
	@grep -E '^[a-zA-Z_-]+:.*?## ' $(MAKEFILE_LIST) | awk 'BEGIN{FS=":.*## "} {printf "  %-14s %s\n", $$1, $$2}'

setup: native deps ## Build the C++ core and install Python dependencies
	@echo "setup complete — run 'make dev'"

native: ## Build the C++ audio core
	cmake -S native -B native/build -DCMAKE_BUILD_TYPE=Release
	cmake --build native/build -j$(JOBS)

deps: ## Create the engine virtualenv and install it (editable + dev)
	python3 -m venv $(VENV)
	$(VENV)/bin/pip install --quiet --upgrade pip
	$(VENV)/bin/pip install --quiet -e "engine[dev]"

deps-local: deps ## Also install the offline model runtimes (whisper.cpp, faster-whisper, Parakeet, Kokoro, Piper)
	$(VENV)/bin/pip install --quiet -e "engine[dev,local]"

models: ## Install the recommended starter models for this machine (needs a running gateway)
	cargo run --quiet -p notevoice-cli -- setup

sidecar: ## Freeze the engine into the desktop sidecar (needs pyinstaller in the venv)
	$(VENV)/bin/pip install --quiet pyinstaller
	$(PY) scripts/build-engine-sidecar.py

desktop-dev: native ## Run the desktop app from source (uses engine/.venv)
	cd desktop/src-tauri && cargo run

desktop: sidecar ## Build desktop installers for this OS (needs: cargo install tauri-cli --version "^2")
	cd desktop/src-tauri && cargo tauri build

windows-engine: ## Build the Windows embedded engine + ffmpeg (any OS)
	$(PY) scripts/build-windows-engine.py

windows: windows-engine ## Cross-build the Windows installer from Linux (needs: cargo-xwin, nsis, clang, lld)
	rustup target add x86_64-pc-windows-msvc
	cd desktop/src-tauri && cargo tauri build --runner cargo-xwin --target x86_64-pc-windows-msvc --bundles nsis
	@ls -la desktop/src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/

docker: ## Build the all-in-one image (notevoice:0.3.0)
	docker build -t notevoice:0.3.0 -t notevoice:local .

docker-org: ## Install / start the organisation server (deploy/org)
	cd deploy/org && ./install.sh

build: native ## Release build of the gateway and CLI
	cargo build --workspace --release

test: native ## Run every test suite
	./native/build/test_audio
	cargo test --workspace
	cd engine && .venv/bin/python -m pytest -q
	cd desktop/src-tauri && cargo test
	@command -v node >/dev/null && node scripts/check-ui.mjs || echo "node not installed — skipping console checks"
	python3 scripts/check-docker.py

ui-check: ## Check the console markup, styles and init path
	node scripts/check-ui.mjs

dev: native ## Run engine + gateway locally
	@bash scripts/dev.sh

local: ## One-command local run, no Docker (engine + gateway, loopback only)
	@bash scripts/run-local.sh

local-demo: ## Local run with demo engines (no model downloads, no heavy extras)
	@bash scripts/run-local.sh --demo

smoke: native ## End-to-end smoke test on a temporary data directory
	@bash scripts/smoke.sh

docker: docker-check ## Build the container image
	docker compose build

docker-check: ## Verify the Docker files without a Docker daemon
	python3 scripts/check-docker.py

docker-up: ## Generate .env if needed, build, start and wait for the stack
	bash scripts/docker-up.sh

docker-down: ## Stop the stack (the data volume is kept)
	docker compose down

docker-logs: ## Follow engine and gateway logs
	docker compose logs -f --tail=100

docker-run: ## Single-container quick start (engine + gateway, one volume)
	docker build -t notevoice:local .
	docker run --rm --name notevoice -p 127.0.0.1:17493:17493 -v notevoice-data:/data notevoice:local

doctor: ## Check a running installation
	cargo run --quiet -p notevoice-cli -- doctor

clean: ## Remove build artifacts and the virtualenv
	rm -rf native/build target desktop/src-tauri/target desktop/src-tauri/gen desktop/src-tauri/engine-windows desktop/src-tauri/ffmpeg-windows build/sidecar engine/.venv engine/.pytest_cache engine/notevoice_engine.egg-info
	find . -name '__pycache__' -type d -prune -exec rm -rf {} +
