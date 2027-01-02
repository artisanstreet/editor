{ pkgs }:
pkgs.stdenv.mkDerivation (self: {
  pname = "transcribe-cpp";
  version = "0.6.0";
  src = pkgs.fetchurl {
    name = "transcribe-cpp-sys-${self.version}.tar.gz";
    url = "https://static.crates.io/crates/transcribe-cpp-sys/transcribe-cpp-sys-${self.version}.crate";
    hash = "sha256-fyCsp38B4HpwgO6FAoawNRjmVRS3R4NIKH0senxpRz4=";
  };
  nativeBuildInputs = [ pkgs.cmake ];
  cmakeFlags = [
    (pkgs.lib.cmakeBool "TRANSCRIBE_BUILD_TESTS" false)
    (pkgs.lib.cmakeBool "TRANSCRIBE_BUILD_EXAMPLES" false)
    (pkgs.lib.cmakeBool "TRANSCRIBE_BUILD_TOOLS" false)
    (pkgs.lib.cmakeBool "TRANSCRIBE_BUILD_SHARED" false)
    (pkgs.lib.cmakeBool "TRANSCRIBE_METAL" false)
    (pkgs.lib.cmakeBool "TRANSCRIBE_USE_OPENMP" false)
    (pkgs.lib.cmakeBool "TRANSCRIBE_USE_SYSTEM_BLAS" false)
    (pkgs.lib.cmakeBool "GGML_NATIVE" false)
    (pkgs.lib.cmakeBool "GGML_CCACHE" false)
    (pkgs.lib.cmakeBool "CMAKE_POSITION_INDEPENDENT_CODE" true)
  ];
  installPhase = ''
    runHook preInstall
    mkdir -p $out/lib $out/share/licenses
    archives=()
    while IFS= read -r archive; do archives+=("-Wl,-force_load,$archive"); done < <(find . -name 'lib*.a' | sort)
    $CXX -dynamiclib "''${archives[@]}" -framework Accelerate -framework Foundation \
      -Wl,-exported_symbol,'_transcribe_*' -Wl,-dead_strip -Wl,-install_name,@rpath/libtranscribe.dylib \
      -o $out/lib/libtranscribe.dylib
    cp ../LICENSE $out/share/licenses/transcribe.cpp
    cp ../THIRD-PARTY-LICENSES.md $out/share/licenses/transcribe.cpp-third-party
    runHook postInstall
  '';
  meta.license = pkgs.lib.licenses.mit;
  meta.platforms = [ "aarch64-darwin" ];
})
