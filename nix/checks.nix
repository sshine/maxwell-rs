{ self, ... }:
{
  perSystem = { system, ... }: {
    checks.workspace-tests = self.packages.${system}.cargo-maxwell;
    checks.default = self.packages.${system}.cargo-maxwell;
  };
}
