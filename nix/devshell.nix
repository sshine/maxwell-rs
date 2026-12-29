{ ... }:
{
  perSystem = { config, pkgs, ... }: {
    devShells.default = pkgs.mkShell {
      packages = [
        config.maxwell.rustToolchain
        pkgs.git
        pkgs.jq
      ];

      shellHook = ''
        echo "Maxwell devshell"
        echo "  rustc $(rustc --version)"
        echo "  cargo $(cargo --version)"
      '';
    };
  };
}
