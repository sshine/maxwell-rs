# maxwell-golden

Explicit golden tests for any Rust test, inspired by `tasty-golden`.

```rust
use maxwell_golden::{Golden, GoldenFailure, Mode, normalize_crlf};

fn check_output() -> Result<(), GoldenFailure> {
    Golden::new("tests/golden/output.txt")
        .normalize_text(normalize_crlf) // optional, opt-in
        .actual_suffix("new")           // candidate: output.txt.new
        .assert_text("generated output\n")?;
    Ok(())
}
```

Or use the convenience functions:

```rust
fn checks() -> Result<(), maxwell_golden::GoldenFailure> {
    maxwell_golden::assert_text("tests/golden/output.txt", "generated output\n")?;
    maxwell_golden::assert_bytes("tests/golden/output.bin", b"\x00\x01")?;
    Ok(())
}
```

## Behavior

- **Default (`Mode::Compare`)**: a missing golden fails and creates nothing. A
  mismatch fails with a unified line diff (text) or first-offset plus hex dumps
  (bytes) and atomically writes the actual bytes to `<golden>.new` (or the
  configured suffix). The golden file is unchanged.
- **Accept (`Mode::Accept` or truthy `MAXWELL_GOLDEN_ACCEPT`)**: creates parent
  directories, atomically writes the golden file via temp file + rename, reports
  `Created`, `Updated`, or `Match`, and removes stale candidate files.
- **Read-only (`Mode::ReadOnly`)**: compares without writing golden or candidate
  files.
- Relative paths resolve against runtime `CARGO_MANIFEST_DIR`, falling back to
  the current directory; paths are normalized lexically. Absolute paths are
  allowed.
- Comparison is exact bytes unless `.normalize_text(...)` is set. Helpers:
  `normalize_crlf`, `normalize_workspace_paths`, `normalize_path_prefix`.
- No global state: independent golden files can be accepted in parallel from
  multiple tests or processes.

Accept a run with:

```sh
MAXWELL_GOLDEN_ACCEPT=1 cargo test -p your-crate
```

`MAXWELL_GOLDEN_ACCEPT` accepts `1`, `true`, `yes`, and `on`
(case-insensitive).
