{ lib, ... }:
{
  perSystem = { pkgs, ... }: {
    options.maxwell.rustToolchain = lib.mkOption {
      type = lib.types.package;
      default = pkgs.rust-bin.stable.latest.default.override {
        extensions = [
          "rustfmt"
          "clippy"
        ];
      };
      description = "Rust toolchain used by the devshell and package build.";
    };
  };
}
