.PHONY: build build-linux build-esp32 test lint fmt cluster-up cluster-down demo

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
	@echo "TODO: podman-compose up (lands with Phase A2+ deployment work)"

cluster-down:
	@echo "TODO: podman-compose down (lands with Phase A2+ deployment work)"

demo:
	@echo "TODO: full end-to-end demo script (lands with task A5.7)"
