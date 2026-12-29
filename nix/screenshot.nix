# headless-ghostty lives in the screenshot partition (nix/partitions.nix), so
# only the screenshot recipe and devshell pay for fetching it.
{ inputs, ... }:
{
  perSystem =
    { lib, system, ... }:
    lib.optionalAttrs (inputs ? headless-ghostty && inputs.headless-ghostty.packages ? ${system}) {
      packages.headless-ghostty = inputs.headless-ghostty.packages.${system}.default;
    };
}
