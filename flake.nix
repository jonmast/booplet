{
  description = "Booplet — lightweight Beeper client (spike)";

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

  # Builds the app package (nix/package.nix) with dependency caching.
  inputs.crane.url = "github:ipetkov/crane";

  outputs = { self, nixpkgs, rust-overlay, crane }:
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
      # Shared by both shells (PLAN.md / docs/AGENT-RULES.md disk rule): one
      # target dir for every crate *and worktree*, never one per checkout. A
      # linked worktree under /home/jon/beeper-lite-wt/* has its own $PWD, so
      # defaulting to `$PWD/target` would give each worktree a fresh ~6 GB
      # target dir. Ask git for the main checkout's .git instead. Outside a
      # git checkout (source tarball, `nix build` of this flake, an export)
      # `git rev-parse` fails and we fall back to $PWD.
      cargoTargetDirHook = ''
        if [[ -z "''${CARGO_TARGET_DIR:-}" ]]; then
          common="$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" || common=""
          case "$common" in
            *.git) CARGO_TARGET_DIR="$(dirname "$common")/target" ;;
            *) CARGO_TARGET_DIR="$PWD/target" ;;
          esac
          unset common
        fi
        export CARGO_TARGET_DIR
      '';
    in
    {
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

            # Rune's GUI stack. winit/wayland link these directly; fontique and
            # wgpu also dlopen fontconfig/vulkan at runtime. Keeping them in the
            # shell puts their lib dirs in NIX_LDFLAGS for `cargo test` and the app.
            libxkbcommon
            wayland
            vulkan-loader
            libGL
            fontconfig
            freetype
            # Rune's voice notes (Batch C) decode in Rust and write through
            # cpal's ALSA host. The devshell needs alsa.pc to build alsa-sys;
            # runtime ALSA is PipeWire's plugin on this host.
            alsa-lib

            git

            # Issue tracking (AGENTS.md): `nix develop -c bd ...`. bd runs the
            # Dolt engine embedded, so the `dolt` CLI is not needed for normal
            # commands — but `bd dolt push`/`pull` against this repo's git+ssh
            # remote (`.beads/config.yaml` sync.remote) hands the transfer to
            # the `dolt` CLI, and bd fails with "dolt command not found in
            # PATH" without it.
            beads
            dolt
          ];

          # A single shared target dir for every crate/worktree (PLAN.md disk rule).
          shellHook = cargoTargetDirHook + ''
            export PATH="$CARGO_TARGET_DIR/debug:$PATH"
            # Incremental compilation multiplies target/ size; rebuilds are
            # cheap without it (PLAN.md disk rule).
            export CARGO_INCREMENTAL=0
            export RUST_BACKTRACE="''${RUST_BACKTRACE:-1}"
            # Rune loads libraries by soname at runtime:
            # fontique dlopens libfontconfig.so.1 and wgpu dlopens
            # libvulkan/libEGL, and a Nix devShell puts no library directories on
            # the loader path. Keep them on the path for every process started
            # from this shell, including `cargo test` (the Rune crates link
            # xkbcommon directly). Without this, emoji render as tofu and the
            # test binaries fail to link with `cannot find -lxkbcommon`.
            export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath [
              pkgs.fontconfig
              pkgs.freetype
              pkgs.vulkan-loader
              pkgs.libGL
              pkgs.libxkbcommon
              pkgs.wayland
            ]}''${LD_LIBRARY_PATH:+:''${LD_LIBRARY_PATH}}"
            # A predictable font stack for headless snapshots: emoji/CJK/Arabic
            # fallback must not depend on the user's ~/.config/fontconfig.
            export FONTCONFIG_FILE=${pkgs.makeFontsConf {
              # Colour emoji before the monochrome "Noto Emoji" family: a
              # ZWJ sequence (family, couple) must shape from the colour font.
              fontDirectories = [
                pkgs.noto-fonts-color-emoji
                pkgs.noto-fonts
                pkgs.noto-fonts-cjk-sans
                pkgs.dejavu_fonts
              ];
            }}
            # Rune draws through wgpu/Vulkan; on NixOS the ICDs live outside the store.
            if [[ -z "''${VK_ICD_FILENAMES:-}" && -d /run/opengl-driver/share/vulkan/icd.d ]]; then
              export VK_ICD_FILENAMES=/run/opengl-driver/share/vulkan/icd.d/radeon_icd.x86_64.json:/run/opengl-driver/share/vulkan/icd.d/lvp_icd.x86_64.json
            fi
            # `booplet` is a workspace binary in the shared target dir; build it on
            # first entry so `nix develop -c booplet ...` works from a fresh clone.
            if [[ ! -x "$CARGO_TARGET_DIR/debug/booplet" ]]; then
              echo "booplet devshell — building booplet (first run)"
              cargo build -p booplet-cli || \
                echo "booplet devshell — booplet build failed; run: cargo build -p booplet-cli"
            fi
            echo "booplet devshell — $(rustc --version), cargo $(cargo --version)"
            echo "CARGO_TARGET_DIR=$CARGO_TARGET_DIR"
          '';
        };

        # Cross-check core and the Rune UI for macOS without a Mac. Provides an
        # official rust toolchain (host + aarch64-apple-darwin std, ~1.4 GB
        # closure) and Zig as the Darwin C compiler for aws-lc-sys/blake3:
        #   nix develop .#macos-check -c \
        #     cargo check -p booplet-core --target aarch64-apple-darwin
        #   nix develop .#macos-check -c \
        #     cargo check -p booplet-rune --features live --target aarch64-apple-darwin
        # `cargo check` does not link, so no macOS SDK is needed. Building or
        # running the binary still requires a real Mac (or osxcross), and the
        # .app bundle is scripts/mac-app; see docs/port/macos.md (P10).
        macos-check = macPkgs.mkShell {
          packages = [
            macToolchain
            macPkgs.zig
            macPkgs.pkg-config
            macPkgs.cmake
            macPkgs.perl
            macPkgs.openssl
            macPkgs.sqlite
            # Issue tracking, same as the default shell (bd + dolt CLI).
            macPkgs.beads
            macPkgs.dolt
          ];

          shellHook = cargoTargetDirHook + ''
            export CARGO_INCREMENTAL=0
            export RUST_BACKTRACE="''${RUST_BACKTRACE:-1}"
            export CC_aarch64_apple_darwin=${zigCc}/bin/zig-cc-darwin
            export CXX_aarch64_apple_darwin=${zigCxx}/bin/zig-cxx-darwin
            export AR_aarch64_apple_darwin=${zigAr}/bin/zig-ar-darwin
            export CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER="$CC_aarch64_apple_darwin"
            echo "booplet macos-check — $(${macToolchain}/bin/rustc --version), zig $(${macPkgs.zig}/bin/zig version)"
          '';
        };
      };

      # The Rune desktop app: `nix run .`, or `nix profile install .` to get
      # it in the app launcher (booplet.desktop + icon).
      packages.${system} = rec {
        booplet = pkgs.callPackage ./nix/package.nix { craneLib = crane.mkLib pkgs; };
        default = booplet;
      };

      apps.${system}.default = {
        type = "app";
        program = "${self.packages.${system}.booplet}/bin/booplet";
      };

      overlays.default = final: _prev: {
        booplet = final.callPackage ./nix/package.nix { craneLib = crane.mkLib final; };
      };

      formatter.${system} = pkgs.nixpkgs-fmt;
    };
}
