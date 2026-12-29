#!/usr/bin/env bash
# Test the screenshot script's curated session output and rendered PNG size.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
script="$root/scripts/screenshot.sh"
cd "$root"

passed=0
failed=0

pass() {
	passed=$((passed + 1))
	printf 'ok - %s\n' "$1"
}

fail() {
	failed=$((failed + 1))
	printf 'not ok - %s\n' "$1" >&2
}

check_contains() {
	local label=$1 haystack=$2 needle=$3
	if grep -Fq -- "$needle" <<<"$haystack"; then
		pass "$label"
	else
		fail "$label: missing [$needle]"
	fi
}

check_not_contains() {
	local label=$1 haystack=$2 needle=$3
	if grep -Fq -- "$needle" <<<"$haystack"; then
		fail "$label: unexpectedly found [$needle]"
	else
		pass "$label"
	fi
}

check_eq() {
	local label=$1 actual=$2 expected=$3
	if [[ $actual == "$expected" ]]; then
		pass "$label"
	else
		fail "$label: expected [$expected], got [$actual]"
	fi
}

strip_ansi() {
	sed -E $'s/\x1b\\[[0-9;?]*[[:alpha:]]//g'
}

cargo build --quiet --package maxwell-cli
cargo test --quiet --no-run --workspace
export PATH="$root/target/debug:$PATH"

session=$("$script" --session | strip_ansi)
first_line=$(head -n 1 <<<"$session")
check_eq "session prints the shown command" "$first_line" \
	'$ cargo maxwell -p maxwell -p maxwell-example'

check_contains "session includes the example native suite" "$session" \
	'maxwell-example::maxwell_example'
check_contains "session includes the facade feature suite" "$session" \
	'maxwell::features'
check_contains "session includes the native test suite" "$session" \
	'maxwell::native'

check_contains "session shows generated validity tests" "$session" \
	'derived_valid_generator_only_produces_valid_values'
check_contains "session shows a property test" "$session" \
	'reverse_twice_property'
check_contains "session shows a golden test" "$session" \
	'greeting_golden'
check_contains "session shows a spec example" "$session" \
	'A vector stack > pushes and pops'
check_contains "session shows a skipped spec example" "$session" \
	'A vector stack > reports its length (skipped: pending)'
check_contains "session shows a native test" "$session" \
	'plain_test_works'
check_contains "session shows an ignored native test" "$session" \
	'ignored_test (skipped: demonstration)'
check_contains "session ends with a passing summary" "$session" \
	'Summary: ok - 10 passed, 0 failed, 2 skipped (12 total'
check_not_contains "session omits the full property suite" "$session" \
	'maxwell-prop::'

line_count=$(wc -l <<<"$session" | tr -d ' ')
if ((line_count <= 24)); then
	pass "session output fits the 24-row screenshot ($line_count lines)"
else
	fail "session output fits the 24-row screenshot: got $line_count lines"
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
out="$tmp/screenshot.png"
SCREENSHOT_OUT="$out" "$script" >/dev/null

if [[ -s $out ]]; then
	pass "rendered screenshot exists and is non-empty"
else
	fail "rendered screenshot exists and is non-empty"
fi

magic=$(head -c 8 "$out" | od -An -tx1 | tr -d ' \n')
check_eq "rendered file has a PNG signature" "$magic" '89504e470d0a1a0a'

mapfile -t dims < <(od -An -tu1 -j16 -N8 "$out" | tr -s ' ' '\n' | sed '/^$/d')
width=$(((dims[0] << 24) | (dims[1] << 16) | (dims[2] << 8) | dims[3]))
height=$(((dims[4] << 24) | (dims[5] << 16) | (dims[6] << 8) | dims[7]))
check_eq "rendered screenshot width fits a README" "$width" 720
check_eq "rendered screenshot height fits a README" "$height" 480

printf '\n%d passed, %d failed\n' "$passed" "$failed"
((failed == 0))
