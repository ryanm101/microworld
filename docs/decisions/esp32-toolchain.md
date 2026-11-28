# ESP32 Rust Toolchain — Installed (Task A1.4 Complete)

## Status

**Installed and verified 2026-11-28.** `platforms/esp32` cross-compiles
to a real Xtensa ELF binary. This doc records exactly what was installed
and why, including two things the original plan missed (found by
actually running it, not by re-reading docs harder).

## What was installed

1. **`rustup`** — via `https://sh.rustup.rs`, with `--no-modify-path` so
   it did not touch shell rc files. `espup` requires `rustup` to manage
   the custom `esp` toolchain; the original version of this doc assumed
   `espup` could install "alongside the system Rust" without `rustup` —
   that's wrong, `espup install` hard-fails without it.
   `~/.cargo/bin` already preceded `/usr/bin` in `PATH`, so once
   installed, `rustup`-managed `cargo`/`rustc` (1.100.1) transparently
   take precedence over the Fedora-packaged ones (1.100.0) for any shell
   that sources `~/.cargo/env`. The Fedora package is untouched.

2. **`espup`** (`cargo install espup --locked`), then
   `espup install --targets esp32s3`, which installs:
   - The `esp` rustup toolchain (Xtensa Rust 1.97.0, nightly channel
     under the hood — confirmed via `rustup run esp rustc --version`).
   - Xtensa LLVM and the `xtensa-esp-elf` GCC toolchain.
   - The `rust-src` component — **required**, see build-std note below.
   - `~/export-esp.sh`, which must be sourced in every new shell.

3. **ESP-IDF v5.3** — cloned to `~/esp-idf` (shallow, with submodules),
   then `./install.sh esp32s3`, then `~/esp-idf/export.sh` sourced per
   shell (sets `IDF_PATH`, adds `idf.py` and the IDF Python env to `PATH`).

4. **`ldproxy`** (`cargo install ldproxy --locked`) — linker shim
   `esp-idf-sys`'s build needs.

## What the original plan got wrong

- **Missed `rustup` as a hard prerequisite** (above).
- **Missed that `-espidf` targets need `build-std`.** The `esp` toolchain
  ships a prebuilt `std` for the bare-metal `xtensa-esp32s3-none-elf`
  (`no_std`) target, but **not** for `xtensa-esp32s3-espidf` (the `std`
  target this project uses, per the `std`-over-`no_std` decision in
  `SPEC-infrastructure.md`). That target is Tier 3 and std must be built
  from source using the `rust-src` component espup installs. Without
  this, the build fails with `error[E0463]: can't find crate for 'core'`.
  Fixed by adding to `platforms/esp32/.cargo/config.toml`:
  ```toml
  [unstable]
  build-std = ["std", "panic_abort"]
  ```
  This works without nightly-channel gymnastics because the `esp`
  toolchain's `rustc` *is* a nightly build under the hood (reports as
  `rustc 1.97.0-nightly ... (1.97.0.0)`), so unstable cargo flags are
  available on it directly.
- **`platforms/esp32` cannot be a member of the root Cargo workspace.**
  It needs its own toolchain (`esp`, pinned via its own
  `rust-toolchain.toml`), its own target and linker (pinned via its own
  `.cargo/config.toml`). Putting it in the shared workspace produced
  `error: current package believes it's in a workspace when it's not`.
  Fixed by adding `exclude = ["platforms/esp32"]` to the root
  `Cargo.toml`'s `[workspace]` table. It stays a sibling directory under
  `platforms/`, just not a Cargo workspace member.

## Reproducing this setup on a new machine

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path
. "$HOME/.cargo/env"
cargo install espup --locked
espup install --targets esp32s3
cargo install ldproxy --locked
git clone -b v5.3 --recursive --depth 1 --shallow-submodules \
  https://github.com/espressif/esp-idf.git ~/esp-idf
~/esp-idf/install.sh esp32s3
```

Every new shell that needs to build for ESP32 must source, in this
order (handled by `make build-esp32`):
```sh
. "$HOME/.cargo/env"
. "$HOME/export-esp.sh"
. "$HOME/esp-idf/export.sh"
```

## Verification performed

- `cd platforms/esp32 && cargo build --release` completed in ~59s
  (cold) with a clean exit.
- `file target/xtensa-esp32s3-espidf/release/esp32-platform` confirmed:
  `ELF 32-bit LSB executable, Tensilica Xtensa, ... statically linked`.
- `make build` (full workspace + ESP32) exits 0.

No physical board was used — this is the build-only smoke test A1.4
scoped for. Flashing/running on real hardware is `SPEC-physical-deployment.md`'s
job, not this task's.

## Known gotcha: stale CMake cache after switching invocation style

`esp-idf-sys` can build two ways: (1) via the manually-sourced
`~/esp-idf/export.sh` (what `make build-esp32` does, `IDF_PATH` set to
`~/esp-idf`), or (2) by running `cargo build --release` directly from
`platforms/esp32` in an unsourced shell, in which case `embuild`
auto-bootstraps and manages its own separate ESP-IDF checkout under
`platforms/esp32/.embuild/espressif/esp-idf/v5.3` (gitignored).

Both work fine **independently**, starting from a clean build cache.
But CMake's generated build directory
(`platforms/esp32/target/xtensa-esp32s3-espidf/release/build/`) bakes
in an absolute source path. If you build once via style (1) and then
once via style (2) (or vice versa — e.g. two different agents/sessions
verifying the same checkout differently), the second build fails with:

```
CMake Error: The source ".../.embuild/espressif/esp-idf/v5.3/components/bootloader/subproject/CMakeLists.txt"
does not match the source ".../esp-idf/components/bootloader/subproject/CMakeLists.txt"
used to generate cache. Re-run cmake with a different source directory.
```

This is a stale-cache artifact, not a code regression. Fix:

```sh
rm -rf platforms/esp32/target/xtensa-esp32s3-espidf/release/build
```

then rebuild with whichever style you're using. Encountered and fixed
this way twice during Phase B hardening (once after the migration
IndividualRecord-wiring pass, once after B5.1) — both times the actual
source code was unaffected; only the cache was stale.
