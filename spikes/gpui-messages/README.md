# GPUI Messages test

The Messages screen drawn with GPUI, talking to a running Tether service over its socket. Results and
what they mean: `docs/gpui-spike.md`. Its own Cargo workspace and toolchain (Rust 1.100, in
`rust-toolchain.toml`), so `cargo build --workspace` and CI never build GPUI.

```sh
cd spikes/gpui-messages
cargo build --release                 # first build: ~570 crates
target/release/gpui-messages    # needs the service running and a paired phone
TETHER_BENCH=exit target/release/gpui-messages   # timed steps as JSON, then quits
```

Side by side with the WebKit window, isolated (virtual screen, fake phone, own service):

```sh
cargo build --release -p tether -p tether-app && cargo build -p tether-core --example fake_phone
spikes/gpui-messages/compare.py $CARGO_TARGET_DIR/release spikes/gpui-messages/target/release/gpui-messages --shots /tmp/shots
testing/ui/wd.sh testing/ui/perf_messages.py   # the web window's timed steps
```

Building needs the Vulkan and X11 headers (Debian/Ubuntu: `libvulkan-dev libxkbcommon-x11-dev
libxcb1-dev libfontconfig-dev`); running on a machine without a GPU needs `mesa-vulkan-drivers`.
