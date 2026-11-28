.PHONY: build build-linux build-esp32 test lint fmt cluster-up cluster-down demo

build: build-linux build-esp32

build-linux:
	cargo build --workspace

# ESP32 cross-compile target. Requires the Espressif Rust toolchain
# (see docs/decisions/esp32-toolchain.md). No-ops with a warning until
# that toolchain is installed and task A1.4 is unblocked.
build-esp32:
	@if [ -f platforms/esp32/Cargo.toml ]; then \
		cargo +esp build -p esp32-platform --target xtensa-esp32s3-espidf; \
	else \
		echo "skip: esp32 target not yet set up (blocked, see docs/decisions/esp32-toolchain.md)"; \
	fi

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
