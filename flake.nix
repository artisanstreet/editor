{
  description = "Artisan: Forge and ae for Linux, macOS and Windows, the native Aqua Editor for Windows and macOS, releases and development tools";
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay.url = "github:oxalica/rust-overlay";
    rust-overlay.inputs.nixpkgs.follows = "nixpkgs";
    crane.url = "github:ipetkov/crane";
    blaze.url = "github:indexable-inc/blaze";
  };
  outputs =
    {
      self,
      nixpkgs,
      rust-overlay,
      crane,
      blaze,
      ...
    }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      perSystem = nixpkgs.lib.genAttrs systems (
        system:
        let
          overlays = [ rust-overlay.overlays.default ];
          pkgs = import nixpkgs {
            inherit system overlays;
            config.microsoftVisualStudioLicenseAccepted = true;
            config.allowUnfreePredicate =
              package:
              (package.pname or "") == "windows-sdk-fxc" && (package.version or "") == "10.0.26100.1"
              || builtins.elem (nixpkgs.lib.getName package) [
                "win-sdk"
                "xwin-fetch-msvc"
              ];
          };
        in
        import ./nix/workspace.nix {
          inherit
            self
            pkgs
            crane
            blaze
            ;
          # Windows binaries are cross-built with the MinGW-w64 toolchain
          # (Rust target x86_64-pc-windows-gnu), which nixpkgs builds and caches.
          windowsPkgs = import nixpkgs {
            localSystem = system;
            crossSystem = pkgs.lib.systems.examples.mingwW64;
            inherit overlays;
          };
        }
      );
      collect = name: nixpkgs.lib.mapAttrs (_: value: value.${name}) perSystem;
    in
    {
      packages = collect "packages";
      apps = collect "apps";
      checks = collect "checks";
      devShells = collect "devShells";
      formatter = collect "formatter";
      nixosModules.forge = import ./nix/forge-service.nix self;
      nixosModules.remote-desktop = import ./nix/remote-desktop.nix self;
      nixosModules.default = self.nixosModules.forge;
    };
}
