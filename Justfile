# Run recipes from inside `nix develop`.

# List available recipes.
default:
    @just --list

# Regenerate docs/screenshot.png with headless Ghostty.
[group('docs')]
screenshot:
    ./scripts/screenshot.sh
