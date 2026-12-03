.PHONY: build build-linux build-esp32 test lint fmt cluster-up cluster-down reset cluster-up-diagram cluster-down-diagram reset-diagram demo demo-containers experiment-compare experiment-communication experiment-communication-influence experiment-cognitive-evolution experiment-scarcity experiment-culture experiment-cooperation experiment-technology observability-up observability-down observability-integration-test

build: build-linux build-esp32

build-linux:
	cargo build --workspace

# ESP32 cross-compile target (build-only, no flashing). Requires the
# Espressif Rust toolchain + ESP-IDF, see docs/decisions/esp32-toolchain.md
# for install steps and env files this sources.
#
# The esp-idf-sys build script's CMake cache embeds absolute paths from
# whichever IDF_PATH/IDF_TOOLS_PATH were active on the invocation that
# generated it. Building this crate from different shells/environments
# (this target's sourced ~/esp-idf vs. a bare `cargo build` elsewhere,
# which resolves to the project-local .embuild checkout instead) leaves
# a stale cache pointing at the other one, and CMake refuses to proceed
# ("source does not match the source used to generate cache") — not a
# code regression. Clearing it before every build makes this target
# self-healing regardless of how/where ESP32 builds have been run
# before. See docs/decisions/esp32-toolchain.md for the full history.
build-esp32:
	rm -rf platforms/esp32/target/xtensa-esp32s3-espidf/*/build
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

# Full reset of the six-region simulation cluster: tears down containers
# AND their per-node data volumes (Raft log, population checkpoint), then
# rebuilds and brings the cluster back up fresh (new bootstrap, new
# founder population). Use when the population has died out with no
# recovery mechanism, or consensus state needs a clean slate. Does NOT
# touch the observability stack or ../../data/replay-snapshots — the old
# population's replay history survives for the Historic view.
reset:
	podman-compose -f deployments/containers/compose.yaml down -v
	podman-compose -f deployments/containers/compose.yaml up -d --build
	# Best-effort: observatory-api's bind-mounted view of
	# data/replay-snapshots can go stale across a reset that recreates
	# the directory's contents out from under a long-running process.
	# `podman-compose stop` + `up -d` was observed to sometimes still
	# leave the stale container in place (podman-compose can skip
	# recreation even when told to) — an actual `rm -f` of the container
	# before `up -d` is what reliably forces a genuine fresh one.
	# Harmless/no-op if the observability stack isn't up; it's optional
	# and never required for the simulation itself to run.
	-podman rm -f observability_observatory-api_1
	-podman-compose -f deployments/observability/compose.yaml up -d observatory-api

cluster-up-diagram:
	podman-compose -f deployments/containers/compose.diagram.yaml up -d --build

cluster-down-diagram:
	podman-compose -f deployments/containers/compose.diagram.yaml down

# The ten-region continent/island world (SPEC-world-topology-and-
# seafaring.md's WorldTopology::diagram_reference()) — a separate
# compose project from `reset`'s flat six-region grid, see
# deployments/containers/compose.diagram.yaml's own header comment.
reset-diagram:
	podman-compose -f deployments/containers/compose.diagram.yaml down -v
	podman-compose -f deployments/containers/compose.diagram.yaml up -d --build
	-podman rm -f observability_observatory-api_1
	-podman-compose -f deployments/observability/compose.yaml up -d observatory-api

demo:
	cargo test -p world-clock --test full_demo -- --nocapture

# Real six-container Podman cluster: proves discovery/election/ticking
# over actual UDP + container DNS, not the in-process simulated network.
demo-containers:
	deployments/containers/demo.sh

# B5.3 scientific comparison. `make experiment-compare` (no SEED): full
# 5-seed random-vs-tabular-SARSA comparison, writes
# docs/experiments/survival-learning-comparison.md. `make
# experiment-compare SEED=<n>`: quick single-seed spot check printed
# to stdout only, doesn't touch the report file.
experiment-compare:
	cargo run -p experiment-runner --bin experiment-runner --release $(if $(SEED),-- --seed $(SEED))

# C4.3 communication falsifiability comparison. `make
# experiment-communication` (no SEED): full 5-seed on-vs-randomized
# comparison, writes docs/experiments/communication-falsifiability.md.
# `make experiment-communication SEED=<n>`: quick single-seed spot
# check printed to stdout only, doesn't touch the report file.
experiment-communication:
	cargo run -p experiment-runner --bin experiment-runner --release -- --communication $(if $(SEED),--seed $(SEED))

# C8.1 cognitive-evolution comparison (natural evolution vs. fixed-
# tabular control). `make experiment-cognitive-evolution` (no SEED):
# full 5-seed comparison, writes
# docs/experiments/cognitive-evolution-comparison.md. `make
# experiment-cognitive-evolution SEED=<n>`: quick single-seed spot
# check printed to stdout only, doesn't touch the report file.
experiment-cognitive-evolution:
	cargo run -p experiment-runner --bin experiment-runner --release -- --cognitive-evolution $(if $(SEED),--seed $(SEED))

# Communication-influence: does perceiving a signal change a listener's
# *next action*, not just its internal prediction (a stronger claim than
# experiment-communication above). `make experiment-communication-influence`
# (no SEED): full 5-seed on-vs-randomized comparison, writes
# docs/experiments/communication-influence.md. `make
# experiment-communication-influence SEED=<n>`: quick single-seed spot
# check printed to stdout only, doesn't touch the report file.
experiment-communication-influence:
	cargo run -p experiment-runner --bin experiment-runner --release -- --communication-influence $(if $(SEED),--seed $(SEED))

# Scarcity: does resource depletion change learned *behaviour*, not
# just survival outcome (master acceptance criterion). `make
# experiment-scarcity`: full 5-seed abundant-vs-scarce comparison,
# writes docs/experiments/scarcity-behavior.md. No single-seed mode —
# this experiment reports aggregate behavioural statistics, not a
# per-seed spot check.
experiment-scarcity:
	cargo run -p experiment-runner --bin experiment-runner --release -- --scarcity

# Culture: does a learned sound->outcome association persist in the
# living population after every generation-0 founder dies (master
# acceptance criterion "learned behaviour persists across generations",
# NOT genetic inheritance). `make experiment-culture` (no SEED): full
# 5-seed run, writes docs/experiments/culture-persistence.md. `make
# experiment-culture SEED=<n>`: quick single-seed spot check printed to
# stdout only, doesn't touch the report file.
experiment-culture:
	cargo run -p experiment-runner --bin experiment-runner --release -- --culture $(if $(SEED),--seed $(SEED))

# Cooperation acceptance-criterion experiment: does voluntary resource
# sharing (never directly rewarded) emerge and actually help the
# recipient? `make experiment-cooperation` (no SEED): full 5-seed
# comparison, writes docs/experiments/cooperation.md. `make
# experiment-cooperation SEED=<n>`: quick single-seed spot check
# printed to stdout only, doesn't touch the report file. Standalone
# binary (not a main.rs mode) — see src/bin/cooperation_experiment.rs.
experiment-cooperation:
	cargo run -p experiment-runner --bin cooperation_experiment --release -- $(if $(SEED),--seed $(SEED))

# Technology-discovery acceptance-criterion experiment: does a learning
# brain discover a measurable preference for sharp materials through
# exploration, vs. random action? `make experiment-technology` (no
# SEED): full 5-seed comparison, writes
# docs/experiments/technology-discovery.md. `make experiment-technology
# SEED=<n>`: quick single-seed spot check printed to stdout only.
# Standalone binary — see src/bin/technology_experiment.rs.
experiment-technology:
	cargo run -p experiment-runner --bin technology_experiment --release -- $(if $(SEED),--seed $(SEED))

# Web-observatory (SPEC-web-observatory.md) support infra, independent
# of the simulation cluster (cluster-up/cluster-down above) — the
# observatory must never be required for the simulation to run, and
# vice versa. Brings up the full observation stack: Mosquitto, Postgres,
# the containerized collector (bridges Mosquitto -> Postgres), the
# containerized observatory-api (http://localhost:8081), and the
# containerized frontend (http://localhost:8082) — not just the
# broker/database.
observability-up:
	podman-compose -f deployments/observability/compose.yaml up -d

observability-down:
	podman-compose -f deployments/observability/compose.yaml down -v

# Real end-to-end proof: publish -> real Mosquitto -> collector ->
# real Postgres -> query. Requires `make observability-up` first.
observability-integration-test: observability-up
	sleep 3
	GENESIS_OBSERVABILITY_INTEGRATION=1 cargo test -p collector --test collector_integration -- --nocapture
