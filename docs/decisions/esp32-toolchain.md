# ESP32 Rust Toolchain — Installation Required (Task A1.4 Blocked)

## Status

**Blocked, pending explicit approval to install system-level tooling.**
Task A1.4 (ESP32 build-only cross-compilation target) cannot proceed
until the toolchain below is installed. This does not block any other
A1 task or Checkpoint A1 — see `tasks/todo.md` for how A1.4 is tracked
separately.

## What's missing

Checked on this machine (2026-11-28):

- `rustc`/`cargo` 1.100.0 are the Fedora-packaged distribution build, not
  `rustup`-managed.
- `rustup` itself is not installed.
- `espup` (the Espressif Rust toolchain installer) is not installed.
- No `~/.rustup/toolchains` directory exists.
- No ESP-IDF checkout and no `idf.py`/`IDF_PATH` present.
- `rustc --print target-list` does list `xtensa-esp32s3-espidf` and
  related Xtensa targets — these are *known target names* baked into
  upstream rustc's target registry, but std for them is not buildable
  without the `esp-rs` fork toolchain (LLVM with Xtensa codegen support)
  installed via `espup`. Listing the target name is not the same as
  being able to compile for it.

Per `SPEC-infrastructure.md`'s decision, this project targets `std` via
ESP-IDF (not `no_std`), which specifically requires the `esp-idf-svc`/
`esp-idf-hal` stack plus a real ESP-IDF SDK checkout.

## Required installation steps

1. **Install `espup`** (Espressif's Rust toolchain manager):
   ```
   cargo install espup --locked
   espup install
   ```
   This installs the Xtensa-enabled Rust toolchain (`esp` toolchain) and
   the `xtensa-esp32s3-espidf` target's compiler support alongside the
   system Rust install — it does not replace or conflict with the
   Fedora-packaged `rustc`.

2. **Source the generated environment file** before building for ESP32:
   ```
   . "$HOME/export-esp.sh"
   ```

3. **Install ESP-IDF** (the C SDK; required for `std` support and for
   `esp-idf-sys`/`esp-idf-hal`/`esp-idf-svc` to build):
   ```
   git clone -b v5.3 --recursive https://github.com/espressif/esp-idf.git ~/esp-idf
   cd ~/esp-idf && ./install.sh esp32s3
   . ~/esp-idf/export.sh
   ```
   (Version pin TBD — v5.3 is this doc's placeholder; confirm against
   the `esp-idf-hal`/`esp-idf-svc` crate versions actually used once
   `platforms/esp32` is scaffolded.)

4. **Install `ldproxy`** (linker shim required by `esp-idf-sys`'s build):
   ```
   cargo install ldproxy
   ```

5. Verify with a trivial `cargo build --target xtensa-esp32s3-espidf`
   against a `std`+`esp-idf-svc` "hello world" crate before relying on
   it for this project's `platforms/esp32` crate.

## Why this isn't done automatically

This is a system-level toolchain installation (modifies `~/.cargo`,
adds a multi-GB ESP-IDF checkout, installs additional system packages
ESP-IDF's `install.sh` may pull in). Per this project's operating rules,
actions with that kind of footprint get done with the user's explicit
go-ahead, not silently by an agent mid-task.

## Unblocking

Once steps 1–4 are run (by the user, or by an agent with explicit
approval to do so), re-open task A1.4 in `tasks/todo.md` and proceed
with scaffolding `platforms/esp32` and wiring `make build-esp32`.
