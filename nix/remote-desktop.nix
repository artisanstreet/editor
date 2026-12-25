self:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.artisan-remote-desktop;
  owner = config.users.users.${cfg.owner};
  settings = pkgs.writeText "artisan-desktop-settings.json" (
    builtins.toJSON {
      owner = toString owner.uid;
      access = if cfg.unattended then "Unattended" else "AskSomeone";
    }
  );
  programs = "/usr/local/libexec/artisan-desktop";
in
{
  options.services.artisan-remote-desktop = {
    enable = lib.mkEnableOption "Artisan remote desktop, including the lock and sign-in screens";
    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.remote-desktop;
      defaultText = lib.literalExpression "artisan.packages.\${system}.remote-desktop";
      description = "The remote desktop programs.";
    };
    owner = lib.mkOption {
      type = lib.types.str;
      example = "alice";
      description = "The user whose Forge may share this computer's screen. The user needs a fixed uid.";
    };
    unattended = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Let the owner's own computers connect when nobody is here to approve.";
    };
  };
  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = owner.uid != null;
        message = "services.artisan-remote-desktop needs users.users.${cfg.owner}.uid to be set.";
      }
    ];
    users.users.${cfg.owner}.linger = true;
    systemd.packages = [ cfg.package ];
    systemd.services.artisan-desktop-programs = {
      description = "Artisan remote desktop programs";
      before = [ "artisan-desktop.service" ];
      requiredBy = [ "artisan-desktop.service" ];
      restartTriggers = [
        cfg.package
        settings
      ];
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
      };
      script = ''
        rm -rf ${programs}
        mkdir -p ${dirOf programs}
        cp -r --no-preserve=ownership,timestamps ${cfg.package}/programs ${programs}
        chmod 755 ${programs}
        install -D -m644 ${settings} /var/lib/artisan-desktop/settings.json
      '';
    };
    systemd.services.artisan-desktop = {
      wantedBy = [ "multi-user.target" ];
      restartTriggers = [
        cfg.package
        settings
      ];
    };
  };
}
