.PHONY: build build-linux build-esp32 test lint fmt cluster-up cluster-down demo demo-containers

build: build-linux build-esp32

build-linux:
	cargo build --workspace

# ESP32 cross-compile target (build-only, no flashing). Requires the
# Espressif Rust toolchain + ESP-IDF, see docs/decisions/esp32-toolchain.md
# for install steps and env files this sources.
build-esp32:
	. "$$HOME/.cargo/env" && \
	. "$$HOME/export-esp.sh" && \
	. "$$HOME/esp-idf/export.sh" && \
	cd platforms/esp32 && cargo build --release

test:
	cargo test --workspace

lint:
	cargo fmt --all -- --check
	cargo clippy --workspace --all-targets -- -D warnings

fmt:
	cargo fmt --all

cluster-up:
	podman-compose -f deployments/containers/compose.yaml up -d --build

cluster-down:
	podman-compose -f deployments/containers/compose.yaml down

demo:
	cargo test -p world-clock --test full_demo -- --nocapture

# Real six-container Podman cluster: proves discovery/election/ticking
# over actual UDP + container DNS, not the in-process simulated network.
demo-containers:
	deployments/containers/demo.sh
