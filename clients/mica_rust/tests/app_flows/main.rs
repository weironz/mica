//! Headless end-to-end integration tests for Mica's pure-Rust M1~M4 client (`clients/mica_rust`),
//! split into domain submodules so every regression suite stays concise and easy to navigate.

mod block_boundaries;
mod board_and_e2e;
mod e2ee_flows;
mod e2ee_trust_flows;
mod editor_core;
mod extension_catalog;
#[cfg(target_os = "windows")]
mod extension_views;
mod images;
mod input_keys;
mod language;
mod settings_and_cloud;
mod short_windows;
mod sidebar_and_shell;
mod sync_focus;
mod tables;
