//! Build-only smoke target for task A1.4: proves the shared toolchain
//! decision (`std` via ESP-IDF, not `no_std`) actually cross-compiles
//! for the Xtensa ESP32-S3 target. No simulation logic lives here yet —
//! real platform adapters (Transport/Storage/Clock) land in later phases.

fn main() {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();
    log::info!("Genesis ESP32 platform target: build-only smoke test");
}
