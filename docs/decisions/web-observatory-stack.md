# Web Observatory stack: what's missing and why nothing was installed

Checked on this machine while starting `SPEC-web-observatory.md`:

```
$ which mosquitto psql pg_isready mosquitto_pub
(all: not found)
```

Neither the Mosquitto MQTT broker nor PostgreSQL (client or server) is
installed. Per this project's standing rule — the same one applied to
the ESP32 Espressif toolchain earlier — installing new system-level
services requires explicit human approval before doing it, not a
unilateral decision mid-task.

## What this blocks

- `applications/collector`'s *real* MQTT subscription (needs a broker
  to subscribe to).
- `applications/observatory-api`'s *real* historical-archive reads
  (needs Postgres to read from).
- End-to-end testing of the telemetry pipeline against real
  infrastructure rather than in-memory test doubles.

## What this does NOT block

- Designing and documenting the telemetry wire types, topic structure,
  and Postgres schema (`docs/schemas/`) — all paper/code design work,
  no running service required.
- Building and testing the `TelemetrySink` trait, collector
  subscribe/archive logic, and Axum API logic against in-memory/file
  test doubles that satisfy the same trait boundaries the real
  Mosquitto/Postgres integrations will use. This proves the design is
  sound; swapping in the real broker/DB later should mean implementing
  one new trait impl each, not redesigning anything.

## To install when approved

- **Mosquitto:** `sudo dnf install mosquitto` (Fedora 45) — broker only,
  no TLS/auth configuration decided yet (separate decision, see
  SPEC-web-observatory.md's admin-auth requirement).
- **PostgreSQL:** `sudo dnf install postgresql postgresql-server`, then
  `postgresql-setup --initdb` and `systemctl enable --now postgresql`.

Neither was run. Ask before doing so.
