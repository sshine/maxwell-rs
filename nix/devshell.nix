{ ... }:
{
  perSystem = { config, lib, pkgs, ... }: {
    devShells.default = pkgs.mkShell {
      packages = [
        config.maxwell.rustToolchain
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
