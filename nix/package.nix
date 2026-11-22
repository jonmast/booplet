# The Rune desktop app (`booplet-rune`) as an installable package: release
# binary, a launcher wrapper that puts Rune's dlopen'd libraries on the loader
# path, a `booplet.desktop` entry (matches `rune::set_app_id("booplet")`) and
# the app icon.
#
# Built with crane in two derivations so iterating is cheap:
#   deps  every crates.io dependency plus the vendored Rune tree. Rebuilt only
#         when Cargo.toml/Cargo.lock, vendor/ or the feature set changes.
#   app   the workspace crates on top of the cached deps.
#
# The default feature set mirrors `.github/workflows/release.yml`. Override it
# with e.g. `booplet.override { features = [ "live" "heic" ]; }`.
{ lib
, craneLib
, pkg-config
, cmake
, perl
, makeWrapper
, copyDesktopItems
, makeDesktopItem
, aws-lc
, openssl
, sqlite
, dbus
, alsa-lib
, libheif
, libxkbcommon
, wayland
, vulkan-loader
, libGL
, fontconfig
, freetype
, libx11
, libxcursor
, libxi
, libxrandr
, libxcb
, makeFontsConf
, noto-fonts-color-emoji
, noto-fonts
, noto-fonts-cjk-sans
, dejavu_fonts
, runtimeShell
, util-linux
, libnotify
, features ? [ "live" "live-write" "heic" ]
}:

let
  cargoToml = lib.importTOML ../Cargo.toml;

  # Libraries Rune/winit/wgpu/fontique open with dlopen at runtime; they are
  # not in the binary's DT_NEEDED, so the rpath alone does not find them.
  runtimeLibs = [
    fontconfig
    freetype
    vulkan-loader
    libGL
    libxkbcommon
    wayland
    libx11
    libxcursor
    libxi
    libxrandr
    libxcb
  ];

  # The devshell's font stack, so emoji/CJK fallback (colour emoji first for
  # ZWJ sequences) does not depend on ~/.config/fontconfig.
  fontsConf = makeFontsConf {
    fontDirectories = [ noto-fonts-color-emoji noto-fonts noto-fonts-cjk-sans dejavu_fonts ];
  };

  sourceOf = files: lib.fileset.toSource {
    root = ./..;
    fileset = lib.fileset.unions files;
  };

  # Only what cargo needs, so editing docs/ or .beads/ does not trigger a rebuild.
  src = sourceOf [ ../Cargo.toml ../Cargo.lock ../crates ../vendor ];

  # mkDummySrc would also stub out the vendored Rune crates (they are path
  # dependencies), making every app build recompile Rune, winit and wgpu-hal.
  # Dummy only the workspace, then drop the real vendor/ tree in beside it.
  vendorSrc = sourceOf [ ../vendor ];
  dummySrc = craneLib.mkDummySrc {
    src = sourceOf [ ../Cargo.toml ../Cargo.lock ../crates ];
    extraDummyScript = ''
      cp -r ${vendorSrc}/vendor $out/vendor
    '';
  };

  cargoExtraArgs = "--locked -p booplet-rune"
    + lib.optionalString (features != [ ]) " --features ${lib.concatStringsSep "," features}";

  commonArgs = {
    pname = "booplet";
    version = cargoToml.workspace.package.version;
    inherit src cargoExtraArgs;
    strictDeps = true;

    # The test suite renders headless scenes and needs a GPU/fontconfig setup
    # the sandbox lacks; run `cargo test --workspace` in the devshell instead.
    doCheck = false;

    nativeBuildInputs = [ pkg-config cmake perl ];
    buildInputs = [
      aws-lc
      openssl
      sqlite
      dbus
      alsa-lib
      libxkbcommon
      wayland
      fontconfig
      freetype
    ] ++ lib.optional (lib.elem "heic" features) libheif;

    # Link nixpkgs' AWS-LC instead of compiling its C sources in every deps build.
    AWS_LC_SYS_USE_SYSTEM = "1";
  };

  cargoArtifacts = craneLib.buildDepsOnly (removeAttrs commonArgs [ "src" ] // {
    inherit dummySrc;
    # Skip the default `cargo check` pass: only the release build is reused.
    buildPhaseCargoCommand = "cargo build --profile release ${cargoExtraArgs}";
  });
in
craneLib.buildPackage (commonArgs // {
  inherit cargoArtifacts;

  nativeBuildInputs = commonArgs.nativeBuildInputs ++ [ makeWrapper copyDesktopItems ];

  desktopItems = [
    (makeDesktopItem {
      name = "booplet";
      desktopName = "Booplet";
      genericName = "Chat client";
      comment = "Lightweight read-only Beeper client";
      exec = "booplet";
      icon = "booplet";
      startupWMClass = "booplet";
      categories = [ "Network" "InstantMessaging" "Chat" ];
      keywords = [ "beeper" "matrix" "chat" "messages" ];
    })
  ];

  postInstall = ''
    install -Dm644 crates/ui-rune/assets/AppIcon.png \
      $out/share/icons/hicolor/512x512/apps/booplet.png
    wrapProgram $out/bin/booplet-rune \
      --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath runtimeLibs} \
      --set-default FONTCONFIG_FILE ${fontsConf}

    # The launcher (desktop entry, `booplet`): one live process at a time via
    # /tmp/blqa/live.lock, the lock QA runs hold (docs/AGENT-RULES.md), so the
    # app never shares the store with an agent's live session. Output goes to
    # ~/.local/state/booplet/run.log.
    #
    # With close-to-tray, a running app holds the lock while its window is
    # hidden, so a second launch is normal: hand it to the running instance
    # (`--reopen`) without taking the lock. Only when nothing answers does the
    # lock holder count as another process and the launch fail.
    cat > $out/bin/booplet <<EOF
    #!${runtimeShell}
    mkdir -p /tmp/blqa "\$HOME/.local/state/booplet"
    exec 9>/tmp/blqa/live.lock
    if ! ${util-linux}/bin/flock -n 9; then
      # 9>&-: the handoff process must not keep the running app's lock open.
      if $out/bin/booplet-rune --reopen 9>&- >>"\$HOME/.local/state/booplet/run.log" 2>&1; then
        exit 0
      fi
      ${libnotify}/bin/notify-send -a Booplet Booplet \
        "Another live Booplet process holds the store (QA agent or another window)." 2>/dev/null
      echo "booplet: live lock held by another process, and no running Booplet answered" >&2
      exit 1
    fi
    exec $out/bin/booplet-rune "\$@" >>"\$HOME/.local/state/booplet/run.log" 2>&1
    EOF
    chmod +x $out/bin/booplet
  '';

  passthru.deps = cargoArtifacts;

  meta = {
    description = "Lightweight read-only Beeper desktop client";
    license = lib.licenses.agpl3Plus;
    mainProgram = "booplet";
    platforms = lib.platforms.linux;
  };
})
