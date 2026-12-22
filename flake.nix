{
  description = "zchat — XChat/HexChat-style IRC client with Ruby scripting, and its zchat-core bouncer";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ];
      forAll = f: nixpkgs.lib.genAttrs systems (s: f nixpkgs.legacyPackages.${s});
    in
    {
      packages = forAll (pkgs: rec {
        zchat = pkgs.callPackage ./packaging/nix/package.nix { };
        zchat-core = pkgs.callPackage ./packaging/nix/package.nix { gui = false; };
        default = zchat;
      });

      apps = forAll (pkgs: {
        default = {
          type = "app";
          program = nixpkgs.lib.getExe self.packages.${pkgs.system}.zchat;
        };
      });

      devShells = forAll (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.system}.zchat ];
          packages = [ pkgs.clippy pkgs.rustfmt ];
        };
      });

      nixosModules.zchat-core =
        { pkgs, lib, ... }:
        {
          imports = [ ./packaging/nix/module.nix ];
          services.zchat-core.package = lib.mkDefault self.packages.${pkgs.system}.zchat-core;
        };
    };
}
