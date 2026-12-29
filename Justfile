# Run recipes from inside `nix develop`.

# List available recipes.
default:
    @just --list

# Regenerate docs/screenshot.png with headless Ghostty.
[group('docs')]
screenshot:
    ./scripts/screenshot.sh

# Test the screenshot session output and rendered PNG dimensions.
[group('docs')]
test-screenshot:
    ./tests/screenshot.sh
