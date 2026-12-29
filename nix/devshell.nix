{ inputs, ... }:
{
  perSystem = { config, lib, pkgs, system, ... }: {
    devShells.default = pkgs.mkShell {
      packages = [
        config.maxwell.rustToolchain
        inputs.crate2nix.packages.${system}.default
        pkgs.git
        pkgs.jq
        pkgs.just
      ] ++ lib.optionals (config.packages ? headless-ghostty) [
        config.packages.headless-ghostty
      ];

      shellHook = ''
        echo "Maxwell devshell"
        echo "  rustc $(rustc --version)"
        echo "  cargo $(cargo --version)"
      '';
    };
  };
}
