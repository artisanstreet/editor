{
  self,
  pkgs,
  windowsPkgs,
  crane,
  blaze,
}:
let
  inherit (pkgs) lib;
  inherit (pkgs.stdenv.hostPlatform) isLinux;
  hostSystem = if isLinux then "linux" else "macos";
  manifest = builtins.fromTOML (builtins.readFile ../Cargo.toml);
  inherit (manifest.workspace.package) version;
  rust = pkgs.rust-bin.fromRustupToolchainFile ../rust-toolchain.toml;
  craneLib = (crane.mkLib pkgs).overrideToolchain rust;
  shaderTools = import ./shaders.nix { inherit pkgs; };

  roots = [
    "crates"
    "assets/daemon"
    "extension/tests/protocol/wire.json"
    "computer-helper"
    "notices"
    "vendor/mermaid-rs-renderer"
    "skills"
    ".cargo"
    ".config"
  ];
  topFiles = [
    "LICENSE.md"
    "Cargo.toml"
    "Cargo.lock"
    "clippy.toml"
    "rust-toolchain.toml"
    "rustfmt.toml"
  ];
  src = lib.cleanSourceWith {
    src = ../.;
    filter =
      path: type:
      let
        relative = lib.removePrefix (toString ../. + "/") (toString path);
        under =
          root:
          relative == root
          || lib.hasPrefix "${root}/" relative
          || (type == "directory" && lib.hasPrefix "${relative}/" root);
        parts = lib.splitString "/" relative;
      in
      (builtins.elem relative topFiles || builtins.any under roots)
      && !(builtins.any (
        part:
        builtins.elem part [
          "target"
          ".git"
        ]
      ) parts);
  };

  icucore = pkgs.writeTextDir "lib/libicucore.tbd" ''
    --- !tapi-tbd
    tbd-version: 4
    targets: [ arm64-macos ]
    install-name: '/usr/lib/libicucore.A.dylib'
    exports:
      - targets: [ arm64-macos ]
        symbols: [ _ubrk_close, _ubrk_first, _ubrk_next, _ubrk_open ]
    ...
  '';

  libraries =
    with pkgs;
    lib.optionals isLinux [
      fontconfig
      freetype
      wayland
      libxkbcommon
      pipewire.dev
      libva.dev
      libX11
      libxcb
    ]
    ++ lib.optionals (!isLinux) [
      apple-sdk_26
      icucore
    ]
    ++ [
      openssl
      sqlite
    ];
  libraryPath = lib.makeLibraryPath libraries;
  nativeTools = with pkgs; [
    git
    pkg-config
    clang
    cmake
    perl
  ];
  # Vendor build scripts can copy immutable inputs into their OUT_DIR.
  # Limit permission repair to build-script outputs; never scan object files,
  # incremental caches or the rest of the restored Cargo target artifacts.
  writableTarget = ''
    reform_target="''${CARGO_TARGET_DIR:-target}"
    for reform_output in "$reform_target"/*/build/*/out "$reform_target"/*/*/build/*/out; do
      if [ -d "$reform_output" ]; then
        find "$reform_output" -type f ! -perm -u=w -exec chmod u+w {} +
      fi
    done
  '';
  rerunnableBuild = {
    preBuild = writableTarget;
    cargoBuildCommand = "cargoWithProfile build";
  };

  # Commit for `ae --version` (the sandbox has no .git).
  commit =
    let
      rev = self.rev or self.dirtyRev or null;
    in
    if rev == null then "unknown" else builtins.substring 0 10 rev;

  platforms = {
    linux = rec {
      exe = name: name;
      craneLib = (crane.mkLib pkgs).overrideToolchain (
        p: p.rust-bin.fromRustupToolchainFile ../rust-toolchain.toml
      );
      build = craneLib.buildPackage;
      deps = craneLib.buildDepsOnly;
      environment = {
        nativeBuildInputs = nativeTools ++ [ pkgs.directx-shader-compiler ];
        buildInputs = libraries;
        LIBCLANG_PATH = "${pkgs.llvmPackages.libclang.lib}/lib";
        AQUA_DXC_SPIRV = "${pkgs.directx-shader-compiler}/bin/dxc";
      };
      fastLinker = environment // {
        nativeBuildInputs = environment.nativeBuildInputs ++ [ pkgs.mold ];
        NIX_CFLAGS_LINK = "-fuse-ld=mold";
      };
    };
    windows = rec {
      target = "x86_64-pc-windows-gnu";
      exe = name: "${name}.exe";
      craneLib = (crane.mkLib windowsPkgs).overrideToolchain (
        p: p.rust-bin.fromRustupToolchainFile ../rust-toolchain.toml
      );
      build = attrs: windowsPkgs.callPackage ({ ... }: craneLib.buildPackage attrs) { };
      deps = attrs: windowsPkgs.callPackage ({ ... }: craneLib.buildDepsOnly attrs) { };
      rustflags = [
        "-C target-cpu=x86-64-v3"
        "-C target-feature=+crt-static"
        "-C split-debuginfo=off"
        "-C link-arg=-Wl,--start-group,-l:libstdc++.a,-l:libgcc_eh.a,-l:libgcc.a,-l:libmcfgthread.a,-lmsvcrt,-lmingwex,--end-group"
        "-C link-arg=-lntdll"
        "-C link-arg=-lkernel32"
      ];
      environment =
        let
          cc = windowsPkgs.stdenv.cc;
        in
        {
          depsBuildBuild = [ pkgs.stdenv.cc ];
          nativeBuildInputs = nativeTools ++ [
            pkgs.vkd3d
            pkgs.directx-shader-compiler
            shaderTools.fxc
          ];
          AQUA_DXC = "${pkgs.directx-shader-compiler}/bin/dxc";
          AQUA_FXC = "${shaderTools.fxc}/bin/aqua-fxc";
          CARGO_BUILD_TARGET = target;
          TRANSCRIBE_CMAKE_ARGS = "-DGGML_NATIVE=OFF -DGGML_CCACHE=OFF -DCMAKE_STATIC_LIBRARY_PREFIX_C=lib -DCMAKE_STATIC_LIBRARY_PREFIX_CXX=lib";
          buildInputs = [
            windowsPkgs.windows.pthreads
            windowsPkgs.windows.mcfgthreads
          ];
          CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS = lib.concatStringsSep " " rustflags;
          CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = "${cc}/bin/${cc.targetPrefix}cc";
          TARGET_CC = "${cc}/bin/${cc.targetPrefix}cc";
          TARGET_CXX = "${cc}/bin/${cc.targetPrefix}c++";
          TARGET_AR = "${cc.bintools.bintools}/bin/${cc.targetPrefix}ar";
          # The Editor's build script compiles its icon resource.
          TARGET_WINDRES = "${cc.bintools.bintools}/bin/${cc.targetPrefix}windres";
          HOST_CC = "${pkgs.stdenv.cc}/bin/cc";
          HOST_CXX = pkgs.writeShellScript "native-c++" ''
            unset NIX_CC_WRAPPER_TARGET_HOST_${pkgs.stdenv.cc.suffixSalt}
            exec ${pkgs.stdenv.cc}/bin/c++ "$@"
          '';
          LD_LIBRARY_PATH = "${pkgs.stdenv.cc.cc.lib}/lib";
          LIBCLANG_PATH = "${pkgs.llvmPackages.libclang.lib}/lib";
        };
      # Keep the release GNU linker in the development shell too. With the
      # two windows-targets import-library versions in this dependency graph,
      # lld places some ntdll imports after their descriptor's terminator.
      # Linking succeeds, but Windows leaves those call targets unbound and
      # the Editor crashes before main. The same inputs link correctly here.
      fastLinker = environment;
    };
  };

  binary =
    {
      platform,
      package,
      name,
      bin ? name,
      features ? "",
    }:
    let
      host = platforms.${platform};
      common =
        host.environment
        // rerunnableBuild
        // {
          inherit src version;
          pname = "${name}-${if platform == "linux" then hostSystem else platform}";
          preBuild =
            writableTarget
            + lib.optionalString (platform == "windows" && package == "editor-aqua") shaderTools.prepare;
          postBuild = lib.optionalString (
            platform == "windows" && package == "editor-aqua"
          ) shaderTools.cleanup;
          strictDeps = true;
          CARGO_PROFILE = "release";
          cargoExtraArgs = "--locked --offline -p ${package} --bin ${bin}${
            lib.optionalString (features != "") " --no-default-features --features ${features}"
          }";
          doCheck = false;
        };
      profileDirectory = "target/${lib.optionalString (platform == "windows") "${host.target}/"}release";
    in
    host.build (
      common
      // {
        cargoArtifacts = host.deps (
          common
          // {
            pname = "${name}-${platform}-dependencies";
            # Only `cargo build` reads the cache; crane's extra `check` pass
            # costs minutes.
            cargoCheckCommand = "true";
          }
        );
        ARTISAN_COMMIT = commit;
        EDITOR_COMMIT = commit;
        doNotPostBuildInstallCargoBinaries = true;
        installPhaseCommand = ''
          mkdir -p "$out/bin"
          install -m755 "${profileDirectory}/${host.exe bin}" "$out/bin/${host.exe name}"
        '';
        meta.mainProgram = name;
      }
    );

  ae = binary {
    platform = "linux";
    package = "ae";
    name = "ae";
  };
  forge = binary {
    platform = "linux";
    package = "forge";
    name = "forge";
  };
  desktopService = binary {
    platform = "linux";
    package = "desktop-service";
    name = "artisan-desktop-service";
    features = "service";
  };
  desktopHelper = binary {
    platform = "linux";
    package = "forge-desktop";
    name = "artisan-desktop-helper";
    features = "helper";
  };
  computer = craneLib.buildPackage (
    platforms.linux.environment
    // {
      pname = "artisan-computer";
      inherit version;
      src = lib.cleanSource ../computer-helper;
      strictDeps = true;
      cargoExtraArgs = "--locked --offline --bin artisan-computer";
      doCheck = false;
      buildInputs =
        libraries
        ++ (with pkgs; [
          libxext
          libxfixes
          libxi
          libxrender
          libxtst
          xorgproto
        ]);
      meta.mainProgram = "artisan-computer";
    }
  );
  remote-desktop =
    pkgs.runCommand "artisan-remote-desktop-${version}"
      {
        nativeBuildInputs = [ pkgs.jq ];
        passthru = { inherit forge; };
      }
      ''
        programs="$out/programs"
        mkdir -p "$programs" "$out/lib/systemd/system"
        install -m755 ${lib.getExe desktopService} ${lib.getExe desktopHelper} ${lib.getExe computer} ${lib.getExe forge} "$programs/"
        printf '%s' ${lib.escapeShellArg version} > "$programs/version"
        hash() { sha256sum "$1" | cut -d' ' -f1; }
        jq -n --arg version ${lib.escapeShellArg version} \
          --arg forge "$(hash "$programs/forge")" \
          --arg computer "$(hash "$programs/artisan-computer")" \
          '{version: $version, programs: {forge: $forge, computer: $computer}}' > "$programs/programs.json"
        install -m644 ${../crates/desktop-service/src/platform/linux/artisan-desktop.service} \
          "$out/lib/systemd/system/artisan-desktop.service"
      '';
  windows = lib.optionalAttrs pkgs.stdenv.hostPlatform.isx86_64 {
    ae-windows = binary {
      platform = "windows";
      package = "ae";
      name = "ae";
    };
    forge-windows = binary {
      platform = "windows";
      package = "forge";
      name = "forge";
    };
    artisan-editor-windows = binary {
      platform = "windows";
      package = "editor-aqua";
      name = "artisan-editor";
      bin = "editor-aqua";
    };
  };
  checkBase = platforms.linux.environment // {
    inherit src version;
    pname = "artisan-workspace";
    strictDeps = true;
    CARGO_PROFILE = "dev";
    cargoExtraArgs = "--locked --offline --workspace --all-targets";
  };
  checkDeps = craneLib.buildDepsOnly (
    checkBase
    // rerunnableBuild
    // {
      pname = "artisan-workspace-dependencies";
      # The build already covers every target; Crane's check adds a second
      # --all-targets and Cargo rejects the duplicated option.
      cargoCheckCommand = "true";
    }
  );
  checks = {
    # Cargo.toml owns lint policy. The commit rides only the final
    # derivation: the shared dependency cache below stays commit-free.
    clippy = craneLib.cargoClippy (
      checkBase
      // {
        cargoArtifacts = checkDeps;
        cargoClippyExtraArgs = "";
        EDITOR_COMMIT = commit;
      }
    );
    tests = craneLib.cargoTest (
      checkBase
      // {
        cargoArtifacts = checkDeps;
        # Snapshot mismatches fail instead of writing `.snap.new` files.
        INSTA_UPDATE = "no";
        CI = "true";
        EDITOR_COMMIT = commit;
      }
    );
  };

  shell =
    extra:
    craneLib.devShell {
      packages = [
        pkgs.nixfmt
        pkgs.nix-direnv
        pkgs.cargo-nextest
        pkgs.python3
        pkgs.shellcheck
      ]
      ++ nativeTools
      ++ extra;
      buildInputs = libraries;
      inherit (platforms.linux.environment) LIBCLANG_PATH;
      shellHook = ''
        export LD_LIBRARY_PATH="${libraryPath}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
      '';
    };
  # Shells for the dev loop's Cargo builds (`nix develop .#cargo-<platform>`):
  # each platform's toolchain, libraries, fast linker and cross environment
  # as the packages have them, outside the sandbox so a persistent target
  # directory compiles incrementally. The Windows shell builds for its target
  # by default.
  cargoShells = {
    linux = pkgs.mkShell (
      platforms.linux.fastLinker
      // {
        nativeBuildInputs = platforms.linux.fastLinker.nativeBuildInputs ++ [
          rust
          (pkgs.lib.getBin pkgs.ffmpeg-headless)
        ];
      }
    );
    macos = pkgs.mkShell (
      platforms.linux.environment
      // {
        nativeBuildInputs = platforms.linux.environment.nativeBuildInputs ++ [ rust ];
      }
    );
    windows = windowsPkgs.mkShell (
      platforms.windows.fastLinker
      // {
        nativeBuildInputs = platforms.windows.fastLinker.nativeBuildInputs ++ [ rust ];
      }
    );
  };
  releaseWindows =
    let
      sdk = pkgs.windows.sdk;
      llvm = pkgs.llvmPackages;
      headers = [
        "${sdk}/crt/include"
        "${sdk}/sdk/include/ucrt"
        "${sdk}/sdk/include/um"
        "${sdk}/sdk/include/shared"
        "${sdk}/sdk/include/winrt"
      ];
      system = map (directory: "/imsvc${directory}") (
        [
          "${lib.getLib llvm.clang-unwrapped}/lib/clang/${lib.versions.major llvm.clang-unwrapped.version}/include"
        ]
        ++ headers
      );
      flags = lib.concatStringsSep " " (
        system
        ++ [
          "-msse4.1"
          "-Wno-unused-command-line-argument"
        ]
      );
    in
    pkgs.mkShell {
      nativeBuildInputs = [
        llvm.clang-unwrapped
        llvm.lld
        llvm.llvm
        pkgs.cmake
        pkgs.nasm
        pkgs.ninja
        pkgs.pkg-config
      ];
      AQUA_FXC = "${shaderTools.fxc}/bin/aqua-fxc";
      CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = "lld-link";
      CC_x86_64_pc_windows_msvc = "clang-cl";
      CXX_x86_64_pc_windows_msvc = "clang-cl";
      AR_x86_64_pc_windows_msvc = "llvm-lib";
      RC_x86_64_pc_windows_msvc = "llvm-rc";
      CFLAGS_x86_64_pc_windows_msvc = flags;
      CXXFLAGS_x86_64_pc_windows_msvc = "${flags} /EHsc";
      CMAKE_ARGS = "-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded";
      CMAKE_GENERATOR = "Ninja";
      INCLUDE = lib.concatStringsSep ";" headers;
      LIB = lib.concatStringsSep ";" [
        "${sdk}/crt/lib/x64"
        "${sdk}/sdk/lib/um/x64"
        "${sdk}/sdk/lib/ucrt/x64"
      ];
      LD_LIBRARY_PATH = "${pkgs.stdenv.cc.cc.lib}/lib";
      shellHook = ''
        export AQUA_FXC_WINEPREFIX="''${XDG_CACHE_HOME:-$HOME/.cache}/aqua-fxc"
        if [ ! -d "$AQUA_FXC_WINEPREFIX/drive_c" ]; then
          ${shaderTools.fxc}/bin/aqua-fxc --initialize
        fi
      '';
    };
  dev = import ./dev.nix { inherit pkgs; };
  # Upstream release packaging rejects Nix glibc; build its pinned source here.
  devfast = import ./dev.nix {
    inherit pkgs;
    blazePackage =
      let
        upstream = import blaze.inputs.nixpkgs {
          system = pkgs.stdenv.hostPlatform.system;
          overlays = [ blaze.inputs.rust-overlay.overlays.default ];
        };
        pin = upstream.lib.removePrefix "nightly-" (
          upstream.lib.trim (builtins.readFile "${blaze.outPath}/harness/toolchain")
        );
        toolchain = upstream.rust-bin.nightly.${pin}.default.override { extensions = [ "rust-src" ]; };
        platform = upstream.makeRustPlatform {
          cargo = toolchain;
          rustc = toolchain;
        };
      in
      platform.buildRustPackage {
        pname = "artisan-blaze";
        version = "0.1.0";
        src = blaze.outPath;
        cargoLock.lockFile = "${blaze.outPath}/Cargo.lock";
        cargoBuildFlags = [
          "-p"
          "ra-jit"
        ];
        doCheck = false;
        nativeBuildInputs = [ upstream.makeWrapper ];
        postFixup = ''
          for bin in "$out"/bin/*; do
            wrapProgram "$bin" --prefix PATH : ${toolchain}/bin
          done
        '';
      };
  };
  devLoopWithReleaseProfile = import ./dev.nix {
    inherit pkgs;
    profile = "release";
  };
in
{
  checks = lib.optionalAttrs isLinux checks;
  formatter = pkgs.writeShellApplication {
    name = "artisan-nixfmt";
    runtimeInputs = [ pkgs.nixfmt ];
    text = ''
      if [ "$#" -eq 0 ]; then
        set -- flake.nix nix/*.nix
      fi
      exec nixfmt "$@"
    '';
  };
  devShells = {
    default = shell [ ];
    maintenance = shell [ pkgs.gh ];
    performance = shell ([ pkgs.hyperfine ] ++ lib.optionals isLinux [ pkgs.perf ]);
  }
  // (
    if isLinux then
      {
        cargo-linux = cargoShells.linux;
        cargo-windows = cargoShells.windows;
        release-windows = releaseWindows;
      }
    else
      {
        cargo-macos = cargoShells.macos;
      }
  );
  packages = {
    default = ae;
    inherit ae forge;
  }
  // lib.optionalAttrs isLinux { inherit remote-desktop; }
  // lib.optionalAttrs (!isLinux) { transcribe = import ./transcribe.nix { inherit pkgs; }; }
  // windows;
  apps = {
    default = dev;
    inherit dev;
    release = devLoopWithReleaseProfile;
  }
  // lib.optionalAttrs isLinux { inherit devfast; };
}
