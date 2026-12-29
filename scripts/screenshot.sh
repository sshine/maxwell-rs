#!/usr/bin/env bash
# Render docs/screenshot.png with headless Ghostty.
#
# The --session branch runs inside headless-ghostty's PTY: it prints the
# command prompt and runs a representative package selection covering native,
# property, golden, spec and validity tests without repeating the whole
# workspace suite.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
cd "$root"

cols=72
rows=24
cell_width=10
cell_height=20
font_size=16
out=${SCREENSHOT_OUT:-$root/docs/screenshot.png}

demo=(cargo maxwell -p maxwell -p maxwell-example)

if [[ ${1:-} == --session ]]; then
	unset NO_COLOR
	printf '\033[1;32m$\033[0m'
	printf ' %s' "${demo[@]}"
	printf '\n'
	"${demo[@]}"
	printf '\033[?25l'
	exit 0
fi

cargo build --quiet --package maxwell-cli
cargo test --quiet --no-run --workspace

headless=$(command -v headless-ghostty || true)
if [[ -z $headless ]]; then
	headless="$(nix build "$root#headless-ghostty" --no-link --print-out-paths)/bin/headless-ghostty"
fi

mkdir -p "$(dirname "$out")"
"$headless" \
	--cwd "$root" \
	--cols "$cols" --rows "$rows" \
	--cell-width "$cell_width" --cell-height "$cell_height" --font-size "$font_size" \
	--env "PATH=$root/target/debug:$PATH" \
	--timeout 30 \
	--step 'wait:Summary:' \
	--step 'sleep:0.15' \
	--assert-text 'maxwell-example::maxwell_example' \
	--assert-text 'maxwell::features' \
	--assert-text 'maxwell::native' \
	--assert-text 'derived_valid_generator_only_produces_valid_values' \
	--assert-text 'reverse_twice_property' \
	--assert-text 'greeting_golden' \
	--assert-text 'A vector stack > pushes and pops' \
	--assert-text 'plain_test_works' \
	--assert-text 'Summary: ok' \
	--output "$out" \
	-- "$0" --session

printf 'wrote %s\n' "$out"
