{ self, ... }:
{
  perSystem = { system, ... }: {
    checks.workspace-tests = self.packages.${system}.workspace-tests;
    checks.clippy = self.packages.${system}.clippy;
    checks.default = self.packages.${system}.cargo-maxwell;
  };
}
