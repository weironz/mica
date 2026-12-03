# Mica Note Calendar

Install [calendar.micaext](../../extensions/calendar.micaext) in Settings → Extensions on Windows. Enable the package, then grant page metadata access to the calendar tab and recent-notes sidebar in your workspace. Page opening has its own permission. Open either view from the workspace sidebar.

The calendar groups notes by their local creation or modification date. Switch months, select a date field or move to the next result page using the native controls. The sidebar lists ten recently modified notes per page by default. In the extension's settings, select 5, 10 or 15 notes per page. The host remembers that choice on this device. Both views resolve page identifiers through the host when a user opens a note.

The Rust guest uses the [public JSON ABI](../../../contracts/plugins/v1/runtime.md). To rebuild in this directory, install the `wasm32-unknown-unknown` Rust target and run `cargo build --locked --release --target wasm32-unknown-unknown`. Copy `target/wasm32-unknown-unknown/release/mica_example_calendar.wasm` to `calendar.wasm`. Import a development directory containing `manifest.toml` and the resulting module to try your changes.
