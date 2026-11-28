#!/usr/bin/env bash
# Stands up the real six-container regional cluster (5 voters + 1
# learner) via Podman, verifies that it actually works over real UDP
# and real container DNS — not the in-process simulated network used
# by the Rust test suites — then tears it down. Exits non-zero and
# leaves diagnostic logs on any failure; always attempts cleanup.
set -uo pipefail

cd "$(dirname "$0")"
COMPOSE="podman-compose -f compose.yaml"
PROJECT="containers"
TIMEOUT_SECS=60
POLL_INTERVAL=2

fail() {
    echo "FAIL: $1" >&2
    echo "--- container logs ---" >&2
    for i in 1 2 3 4 5 6; do
        echo "=== region-$i ===" >&2
        podman logs "${PROJECT}_region-${i}_1" 2>&1 | tail -15 >&2
    done
    cleanup
    exit 1
}

cleanup() {
    # -v removes the named per-region volumes too: this script proves
    # a *fresh* cluster bootstraps correctly, not restart-with-existing-
    # state recovery (that's a separate scenario, covered by Phase A5's
    # restore tests). A leftover non-empty consensus log from a prior
    # run makes `raft.initialize` correctly refuse to re-initialize —
    # that's openraft behaving safely, not a bug — so each run of this
    # script must start from a guaranteed-empty volume.
    $COMPOSE down -v >/dev/null 2>&1 || true
}
trap cleanup EXIT

echo "Clearing any state left over from a previous run..."
cleanup

echo "Building and starting six-container cluster..."
$COMPOSE up -d --build || fail "podman-compose up failed"

echo "Waiting for leader election and tick progression (up to ${TIMEOUT_SECS}s)..."
elapsed=0
leader_confirmed=false
ticking_confirmed=false
while [ "$elapsed" -lt "$TIMEOUT_SECS" ]; do
    sleep "$POLL_INTERVAL"
    elapsed=$((elapsed + POLL_INTERVAL))

    running=$(podman ps --filter "name=${PROJECT}_region-" --format '{{.Names}}' | wc -l)
    if [ "$running" -ne 6 ]; then
        fail "expected 6 running containers, found $running (one may have crashed)"
    fi

    # Every node prints its own lifecycle/tick line; "Running" with a
    # nonzero tick on every node is sufficient evidence that a leader
    # was elected (tick authorization requires a committed Raft entry)
    # and that the tick barrier is actually advancing cluster-wide.
    all_running=true
    all_ticking=true
    for i in 1 2 3 4 5 6; do
        last_line=$(podman logs "${PROJECT}_region-${i}_1" 2>&1 | tail -1)
        case "$last_line" in
            *"lifecycle=Running authorized_tick="*) ;;
            *) all_running=false ;;
        esac
        tick=$(echo "$last_line" | grep -oE 'authorized_tick=[0-9]+' | cut -d= -f2)
        if [ -z "$tick" ] || [ "$tick" -eq 0 ]; then
            all_ticking=false
        fi
    done

    if $all_running && $all_ticking; then
        leader_confirmed=true
        ticking_confirmed=true
        break
    fi
done

if ! $leader_confirmed || ! $ticking_confirmed; then
    fail "cluster did not reach Running+ticking state on all 6 nodes within ${TIMEOUT_SECS}s"
fi

echo "PASS: all 6 regions discovered each other, elected a leader, and ticks advanced."

echo "Stopping cluster..."
$COMPOSE down || fail "podman-compose down failed"

remaining=$(podman ps -a --filter "name=${PROJECT}_region-" --format '{{.Names}}' | wc -l)
if [ "$remaining" -ne 0 ]; then
    fail "expected 0 containers after teardown, found $remaining"
fi

echo "PASS: all 6 containers stopped and removed cleanly."
trap - EXIT
exit 0
