{ lib, ... }:
{
  perSystem =
    { config, pkgs, ... }:
    let
      rustPlatform = pkgs.makeRustPlatform {
        rustc = config.maxwell.rustToolchain;
        cargo = config.maxwell.rustToolchain;
      };

      cargo-maxwell = rustPlatform.buildRustPackage {
        pname = "cargo-maxwell";
        version = "0.1.0";
        src = lib.cleanSource ../.;
        cargoLock.lockFile = ../Cargo.lock;
        doCheck = true;
        cargoBuildFlags = [
          "--package"
          "maxwell-cli"
          "--bin"
          "cargo-maxwell"
          "--locked"
        ];
        cargoTestFlags = [
          "--workspace"
          "--locked"
        ];
        strictDeps = true;
        meta = {
          description = "Cargo subcommand and process-per-test runner for Maxwell";
          license = with lib.licenses; [
            mit
            asl20
          ];
          mainProgram = "cargo-maxwell";
        };
      };
    in
    {
      packages.cargo-maxwell = cargo-maxwell;
      packages.default = cargo-maxwell;
    };
}
