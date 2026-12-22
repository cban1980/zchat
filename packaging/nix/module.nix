# NixOS module: services.zchat-core.users = [ "alice" ];
# Runs one bouncer per listed user (config in ~alice/.config/zchat-core).
{ config, lib, pkgs, ... }:
let
  cfg = config.services.zchat-core;
in
{
  options.services.zchat-core = {
    users = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      description = "Users to run a zchat-core bouncer for.";
    };
    package = lib.mkOption {
      type = lib.types.package;
      description = "zchat-core package.";
    };
  };

  config = lib.mkIf (cfg.users != [ ]) {
    environment.systemPackages = [ cfg.package ];
    systemd.services = lib.listToAttrs (
      map (u: {
        name = "zchat-core-${u}";
        value = {
          description = "zchat IRC core (bouncer) for ${u}";
          wantedBy = [ "multi-user.target" ];
          after = [ "network-online.target" ];
          wants = [ "network-online.target" ];
          serviceConfig = {
            User = u;
            ExecStart = "${lib.getExe cfg.package} serve";
            Restart = "on-failure";
            RestartSec = 5;
            NoNewPrivileges = true;
            PrivateTmp = true;
            RestrictAddressFamilies = [ "AF_UNIX" "AF_INET" "AF_INET6" ];
          };
        };
      }) cfg.users
    );
  };
}
