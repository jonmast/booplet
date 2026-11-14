{
  description = "beeper-lite — lightweight Beeper client (spike)";

  # The ref must name a branch that actually exists on GitHub — pinning a
  # not-yet-cut release branch (e.g. `nixos-26.11`) makes `nix develop` fail
  # at fetch time. flake.lock records the exact revision; keep it committed.
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs { inherit system; };
    in {
      devShells.${system}.default = pkgs.mkShell {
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

          git
        ];

        # A single shared target dir for every crate/worktree (PLAN.md disk rule).
        shellHook = ''
          export CARGO_TARGET_DIR="$PWD/target"
          export PATH="$CARGO_TARGET_DIR/debug:$PATH"
          export RUST_BACKTRACE="''${RUST_BACKTRACE:-1}"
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

      formatter.${system} = pkgs.nixpkgs-fmt;
    };
}
