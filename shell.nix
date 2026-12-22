# Build and test environment for NixOS (and any machine with Nix): the same system libraries the CI
# installs with apt (.github/workflows/ci.yml). Use: `nix-shell --run 'cargo build -p tether -p tether-app'`.
{ pkgs ? import <nixpkgs> { } }:

pkgs.mkShell rec {
  nativeBuildInputs = with pkgs; [ pkg-config ];
  buildInputs = with pkgs; [
    gtk3
    webkitgtk_4_1
    librsvg
    libsoup_3
    libayatana-appindicator
    dbus
    openssl
  ];
  # Window tests (testing/ui/wd.sh): WebKitWebDriver comes with webkitgtk_4_1; a virtual screen
  # and xdotool. tauri-driver is a `cargo install`; Python packages come through `uv`.
  packages = with pkgs; [ xdotool xvfb ];
  # The window loads WebKitGTK and GTK at run time; NixOS has no system library path for them.
  LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (buildInputs ++ (with pkgs; [
    glib gdk-pixbuf cairo pango harfbuzz atk at-spi2-atk libxkbcommon zlib
  ]));
}
