{
  description = "beeper-lite — lightweight Beeper client (spike)";

  # The ref must name a branch that actually exists on GitHub — pinning a
  # not-yet-cut release branch (e.g. `nixos-26.11`) makes `nix develop` fail
  # at fetch time. flake.lock records the exact revision; keep it committed.
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  # Binary Rust toolchains including non-host `rust-std` components. Used only
  # by the optional `macos-check` shell; the default shell stays on nixpkgs rustc.
  inputs.rust-overlay = {
    url = "github:oxalica/rust-overlay";
    inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs = { self, nixpkgs, rust-overlay }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs { inherit system; };
      # Same nixpkgs plus binary rust toolchains. rust-overlay is not applied to
      # the default shell so current build artifacts stay valid.
      macPkgs = import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
      };
      # Keep in sync with the nixpkgs rustc version (rustc --version). The
      # official rust-std binaries are only metadata-compatible with the
      # official rustc build of the same release, not nixpkgs' source build.
      rustVersion = "1.99.1";
      macToolchain = macPkgs.rust-bin.stable.${rustVersion}.minimal.override {
        targets = [ "aarch64-apple-darwin" ];
      };
      # cc-rs passes `--target=arm64-apple-macosx`; Zig only knows `aarch64`.
      zigCc = macPkgs.writeShellScriptBin "zig-cc-darwin" ''
        args=()
        skip=0
        for a in "$@"; do
          if [ "$skip" = 1 ]; then skip=0; continue; fi
          case "$a" in
            --target=*) ;;
            -target) skip=1 ;;
            *) args+=("$a") ;;
          esac
        done
        exec ${macPkgs.zig}/bin/zig cc -target aarch64-macos.11.0 "''${args[@]}"
      '';
      zigCxx = macPkgs.writeShellScriptBin "zig-cxx-darwin" ''
        args=()
        skip=0
        for a in "$@"; do
          if [ "$skip" = 1 ]; then skip=0; continue; fi
          case "$a" in
            --target=*) ;;
            -target) skip=1 ;;
            *) args+=("$a") ;;
          esac
        done
        exec ${macPkgs.zig}/bin/zig c++ -target aarch64-macos.11.0 "''${args[@]}"
      '';
      zigAr = macPkgs.writeShellScriptBin "zig-ar-darwin" ''
        exec ${macPkgs.zig}/bin/zig ar "$@"
      '';
    in {
      devShells.${system} = {
        default = pkgs.mkShell {
          packages = with pkgs; [
            # Rust toolchain (Nix-managed; rustup is not used on this host).
            rustc
            cargo
            clippy
            rustfmt
  
            # Build-time dependencies.
            pkg-config
            cmake
            perl
            openssl
            sqlite
            dbus
  
            # GUI stack, needed from phase 2 onwards (kept here so the shell is stable).
            gtk4
            gtk4.dev
            libadwaita
            libadwaita.dev
            # Runtime icon theme — part of the ad-hoc shell crates/app was built
            # with (docs/STATUS.md "App shell"); not needed to compile.
            adwaita-icon-theme
            gobject-introspection
  
            # Media: voice-note playback (playbin) and GtkVideo. Plugins must be
            # on GST_PLUGIN_SYSTEM_PATH below for the app's pool.
            gst_all_1.gstreamer
            gst_all_1.gst-plugins-base
            gst_all_1.gst-plugins-good
  
            git
          ];
  
          # A single shared target dir for every crate/worktree (PLAN.md disk rule).
          shellHook = ''
            export CARGO_TARGET_DIR="''${CARGO_TARGET_DIR:-$PWD/target}"
            export PATH="$CARGO_TARGET_DIR/debug:$PATH"
            # Incremental compilation multiplies target/ size; rebuilds are
            # cheap without it (PLAN.md disk rule).
            export CARGO_INCREMENTAL=0
            export RUST_BACKTRACE="''${RUST_BACKTRACE:-1}"
            # GStreamer plugins for voice notes / GtkVideo (nix store paths).
            export GST_PLUGIN_SYSTEM_PATH_1_0="${
              pkgs.lib.makeSearchPathOutput "lib" "lib/gstreamer-1.0" (with pkgs.gst_all_1; [
                gstreamer
                gst-plugins-base
                gst-plugins-good
              ])
            }"
            # `bl` is a workspace binary in the shared target dir; build it on
            # first entry so `nix develop -c bl ...` works from a fresh clone.
            if [[ ! -x "$CARGO_TARGET_DIR/debug/bl" ]]; then
              echo "beeper-lite devshell — building bl (first run)"
              cargo build -p beeper-lite-cli || \
                echo "beeper-lite devshell — bl build failed; run: cargo build -p beeper-lite-cli"
            fi
            echo "beeper-lite devshell — $(rustc --version), cargo $(cargo --version)"
            echo "CARGO_TARGET_DIR=$CARGO_TARGET_DIR"
          '';
      };

      # Cross-check core for macOS without a Mac. Provides an official rust
      # toolchain (host + aarch64-apple-darwin std, ~1.4 GB closure) and Zig as
      # the Darwin C compiler for aws-lc-sys/blake3:
      #   nix develop .#macos-check -c \
      #     cargo check -p beeper-lite-core --target aarch64-apple-darwin
      # `cargo check` does not link, so no macOS SDK is needed. Building or
      # running the binary still requires a real Mac (or osxcross).
        macos-check = macPkgs.mkShell {
          packages = [
            macToolchain
            macPkgs.zig
            macPkgs.pkg-config
            macPkgs.cmake
            macPkgs.perl
            macPkgs.openssl
            macPkgs.sqlite
          ];
  
          shellHook = ''
            export CARGO_TARGET_DIR="''${CARGO_TARGET_DIR:-$PWD/target}"
            export CARGO_INCREMENTAL=0
            export RUST_BACKTRACE="''${RUST_BACKTRACE:-1}"
            export CC_aarch64_apple_darwin=${zigCc}/bin/zig-cc-darwin
            export CXX_aarch64_apple_darwin=${zigCxx}/bin/zig-cxx-darwin
            export AR_aarch64_apple_darwin=${zigAr}/bin/zig-ar-darwin
            export CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER="$CC_aarch64_apple_darwin"
            echo "beeper-lite macos-check — $(${macToolchain}/bin/rustc --version), zig $(${macPkgs.zig}/bin/zig version)"
          '';
        };
      };

      formatter.${system} = pkgs.nixpkgs-fmt;
    };
}
