{ lib, ... }:
{
  perSystem =
    { config, pkgs, ... }:
    let
      workspaceToml = builtins.fromTOML (builtins.readFile ../Cargo.toml);
      workspace = workspaceToml.workspace or { };
      workspaceLints = workspace.lints or { };
      msrv = workspace.package.rust-version or "1.85";

      memberNames = builtins.attrNames (
        lib.filterAttrs (_: kind: kind == "directory") (builtins.readDir ../crates)
      );

      memberFeatures =
        name:
        let
          manifest = builtins.fromTOML (builtins.readFile ../crates/${name}/Cargo.toml);
          features = manifest.features or { };
        in
        if features == { } then [ "default" ] else builtins.attrNames features;

      buildRustCrateForPkgs =
        lint:
        pkgs: crate:
        pkgs.buildRustCrate (
          crate
          // lib.optionalAttrs (lint && builtins.elem crate.crateName memberNames) {
            useClippy = true;
            capLints = "forbid";
            rust-version = msrv;
            lints = workspaceLints;
            extraRustcOpts = (crate.extraRustcOpts or [ ]) ++ [ "-D" "warnings" ];
          }
        );

      cargoNixFor = lint: import ../Cargo.nix {
        inherit pkgs;
        buildRustCrateForPkgs = buildRustCrateForPkgs lint;
      };

      normal = cargoNixFor false;
      linted = cargoNixFor true;

      perMember =
        cargoNix:
        fn:
        lib.mapAttrsToList (name: member: fn name member) cargoNix.workspaceMembers;

      clippyBuilds = perMember linted (
        name: member:
        member.build.override {
          features = memberFeatures name;
          runTests = true;
          testCrateFlags = [ "--list" ];
        }
      );

      workspaceTestBuilds = perMember normal (
        name: member:
        member.build.override {
          features = memberFeatures name;
          runTests = true;
        }
      );

      cargo-maxwell = normal.workspaceMembers.maxwell-cli.build;
    in
    {
      packages.cargo-maxwell = cargo-maxwell;
      packages.default = cargo-maxwell;

      packages.clippy = pkgs.symlinkJoin {
        name = "maxwell-clippy";
        paths = clippyBuilds;
      };

      packages.workspace-tests = pkgs.symlinkJoin {
        name = "maxwell-workspace-tests";
        paths = workspaceTestBuilds;
      };
    };
}
