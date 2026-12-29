# Keep the screenshot tooling in its own flake-parts partition so headless-ghostty
# and its inputs stay out of the root flake.lock and are only fetched on demand.
{ inputs, ... }:
{
  imports = [ inputs.flake-parts.flakeModules.partitions ];

  partitionedAttrs = {
    packages = "screenshot";
    apps = "screenshot";
    devShells = "screenshot";
  };

  partitions.screenshot.extraInputsFlake = ./screenshot/_inputs;
}
