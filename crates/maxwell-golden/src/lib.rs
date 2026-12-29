//! Explicit, [`tasty-golden`]-inspired golden tests that work from any Rust test.
//!
//! Golden tests compare freshly produced output against a checked-in file. This
//! crate is deliberately explicit: a missing golden file fails instead of being
//! created behind your back, and a mismatch writes the actual output to a
//! candidate file next to the golden so you can inspect it. Accepting a new
//! golden is an intentional action: set `MAXWELL_GOLDEN_ACCEPT` to a truthy
//! value (`1`, `true`, `yes`, `on`; case-insensitive) or use [`Mode::Accept`].
//!
//! [`tasty-golden`]: https://crates.io/crates/tasty-golden
//!
//! # Usage
//!
//! ```no_run
//! use maxwell_golden::{Golden, GoldenFailure, Mode, normalize_crlf};
//!
//! fn render_report() -> String {
//!     "a report\n".to_string()
//! }
//!
//! fn check_report() -> Result<(), GoldenFailure> {
//!     Golden::new("tests/golden/report.txt")
//!         // Optional, opt-in normalization applied to both sides.
//!         .normalize_text(normalize_crlf)
//!         // Where a mismatch is written (default: `report.txt.new`).
//!         .actual_suffix("actual")
//!         // Omit `.mode(..)` to honor `MAXWELL_GOLDEN_ACCEPT` at assert time.
//!         // `.mode(Mode::Accept)` forces accept; `.mode(Mode::ReadOnly)`
//!         // disables both accepting and candidate files.
//!         .assert_text(render_report())?;
//!     Ok(())
//! }
//! ```
//!
//! The same flow is available through the convenience functions
//! [`assert_text`] and [`assert_bytes`]:
//!
//! ```no_run
//! maxwell_golden::assert_text("tests/golden/report.txt", "a report\n")?;
//! # Ok::<(), maxwell_golden::GoldenFailure>(())
//! ```
//!
//! # Paths
//!
//! Relative paths resolve against the `CARGO_MANIFEST_DIR` environment variable
//! at runtime, falling back to the current directory when it is absent. This
//! keeps tests independent of Cargo's working directory. Absolute paths are
//! allowed and all paths are normalized lexically before use or display.
//!
//! # Failure output and candidates
//!
//! * Text mismatches include a unified line diff with surrounding context.
//! * Byte mismatches report the first differing offset and hex dumps around it.
//! * In the default mode a mismatch writes the actual bytes atomically to the
//!   candidate path (`<golden>.new`, or a suffix configured with
//!   [`Golden::actual_suffix`]) and leaves the golden file untouched.
//! * In accept mode the golden file is written atomically via a temporary file
//!   and rename, parent directories are created if necessary, and stale
//!   candidate files are removed. Each assertion touches only its own file, so
//!   parallel tests and test processes do not share mutable state.
//!
//! Comparison is exact bytes unless a normalizer is supplied. Line endings are
//! not silently normalized; [`normalize_crlf`] and
//! [`normalize_workspace_paths`] are opt-in helpers.

use std::env;
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::process;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// Environment variable that makes the default mode accept goldens when truthy.
pub const ACCEPT_ENV: &str = "MAXWELL_GOLDEN_ACCEPT";

type TextNormalizer = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// How a golden assertion should behave.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Compare against the golden file. Missing or differing files fail; a
    /// mismatch writes a candidate file unless this is overridden.
    #[default]
    Compare,
    /// Write the actual output to the golden file atomically (creating parent
    /// directories as needed) and succeed with [`Status::Created`] or
    /// [`Status::Updated`] (or [`Status::Match`] when unchanged).
    Accept,
    /// Compare without writing anything: neither create a golden file nor a
    /// candidate file.
    ReadOnly,
}

impl Mode {
    /// The environment-driven default: [`Mode::Accept`] when
    /// `MAXWELL_GOLDEN_ACCEPT` is truthy, otherwise [`Mode::Compare`].
    pub fn from_env() -> Self {
        if accept_enabled() {
            Mode::Accept
        } else {
            Mode::Compare
        }
    }
}

/// Whether `MAXWELL_GOLDEN_ACCEPT` is currently set to a truthy value.
pub fn accept_enabled() -> bool {
    env::var(ACCEPT_ENV)
        .map(|value| is_truthy(&value))
        .unwrap_or(false)
}

/// Recognizes the truthy values `1`, `true`, `yes`, and `on`
/// (case-insensitive, surrounding whitespace ignored).
pub fn is_truthy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Outcome of a successful golden assertion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoldenReport {
    /// Whether the golden matched, was updated, or was created.
    pub status: Status,
    /// The normalized path of the golden file.
    pub path: PathBuf,
    /// The candidate path written by this assertion, if any. Successful
    /// assertions never leave a candidate behind, so this is currently always
    /// `None`; it is kept in the report for forward-compatible callers.
    pub candidate: Option<PathBuf>,
}

/// The result of a golden assertion that succeeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The actual output matched the existing golden file.
    Match,
    /// Accept mode rewrote an existing golden file whose contents differed.
    Updated,
    /// Accept mode created a golden file that did not exist.
    Created,
}

impl Status {
    /// True for [`Status::Match`].
    pub fn is_match(self) -> bool {
        matches!(self, Status::Match)
    }

    /// True for [`Status::Updated`] or [`Status::Created`].
    pub fn is_change(self) -> bool {
        !self.is_match()
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Status::Match => "match",
            Status::Updated => "updated",
            Status::Created => "created",
        })
    }
}

/// A failed golden assertion with a readable explanation, diff, and guidance.
///
/// Implements [`std::error::Error`], so it composes with `?` and test runners.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoldenFailure {
    path: PathBuf,
    candidate: Option<PathBuf>,
    diff: Option<String>,
    display: String,
}

impl GoldenFailure {
    /// The normalized path of the golden file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The candidate path that was written, if a mismatch wrote one.
    pub fn candidate(&self) -> Option<&Path> {
        self.candidate.as_deref()
    }

    /// The unified text diff or byte/hex diff, when the failure is a mismatch.
    pub fn diff(&self) -> Option<&str> {
        self.diff.as_deref()
    }
}

impl fmt::Display for GoldenFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display)
    }
}

impl std::error::Error for GoldenFailure {}

/// A configured golden assertion.
///
/// ```no_run
/// use maxwell_golden::Golden;
///
/// let report = Golden::new("tests/golden/widget.txt")
///     .actual_suffix("new")
///     .assert_text("widget\n")?;
/// assert!(report.status.is_match());
/// # Ok::<(), maxwell_golden::GoldenFailure>(())
/// ```
pub struct Golden {
    path: PathBuf,
    normalizer: Option<TextNormalizer>,
    actual_suffix: String,
    mode: Option<Mode>,
}

impl fmt::Debug for Golden {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Golden")
            .field("path", &self.path)
            .field("actual_suffix", &self.actual_suffix)
            .field("mode", &self.mode)
            .field("normalizer", &self.normalizer.is_some())
            .finish()
    }
}

impl Golden {
    /// Create a golden assertion for `path`.
    ///
    /// Relative paths resolve against `CARGO_MANIFEST_DIR` at runtime (falling
    /// back to the current directory), and the final path is normalized
    /// lexically. Absolute paths are used as given (after lexical
    /// normalization).
    pub fn new(path: impl AsRef<Path>) -> Self {
        Self {
            path: resolve_path(path.as_ref()),
            normalizer: None,
            actual_suffix: "new".to_string(),
            mode: None,
        }
    }

    /// Apply a normalization function to both the expected and actual text in
    /// [`Golden::assert_text`].
    ///
    /// The normalizer is opt-in and is not applied to [`Golden::assert_bytes`]
    /// or [`Golden::assert`]. It is also applied before writing in accept mode.
    pub fn normalize_text<F>(mut self, normalizer: F) -> Self
    where
        F: Fn(&str) -> String + Send + Sync + 'static,
    {
        self.normalizer = Some(Arc::new(normalizer));
        self
    }

    /// Set the suffix appended to the golden path for candidate files.
    ///
    /// A leading dot is optional: both `"actual"` and `".actual"` produce
    /// `<golden>.actual`. The default is `"new"`.
    pub fn actual_suffix(mut self, suffix: impl AsRef<str>) -> Self {
        let suffix = suffix.as_ref().trim().trim_start_matches('.');
        self.actual_suffix = if suffix.is_empty() {
            "new".to_string()
        } else {
            suffix.to_string()
        };
        self
    }

    /// Force a mode, overriding `MAXWELL_GOLDEN_ACCEPT`.
    ///
    /// Without an explicit mode, assertions read the environment at assert
    /// time: truthy values mean [`Mode::Accept`], anything else means
    /// [`Mode::Compare`].
    pub fn mode(mut self, mode: Mode) -> Self {
        self.mode = Some(mode);
        self
    }

    /// The resolved, lexically normalized golden path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The path where mismatches write actual output.
    pub fn candidate_path(&self) -> PathBuf {
        let mut name = self.path.as_os_str().to_os_string();
        name.push(".");
        name.push(&self.actual_suffix);
        PathBuf::from(name)
    }

    /// The mode this assertion will use, honoring the environment if no
    /// explicit mode was set.
    pub fn effective_mode(&self) -> Mode {
        self.mode.unwrap_or_else(Mode::from_env)
    }

    /// Assert that `actual` bytes match the golden file exactly.
    ///
    /// This is an alias for [`Golden::assert_bytes`].
    pub fn assert(&self, actual: impl AsRef<[u8]>) -> Result<GoldenReport, GoldenFailure> {
        self.assert_bytes(actual)
    }

    /// Assert that `actual` bytes match the golden file exactly.
    ///
    /// No text normalizer is applied.
    pub fn assert_bytes(&self, actual: impl AsRef<[u8]>) -> Result<GoldenReport, GoldenFailure> {
        self.assert_core(actual.as_ref(), None)
    }

    /// Assert that `actual` text matches the golden file, applying the
    /// configured normalizer (if any) to both sides.
    pub fn assert_text(&self, actual: impl AsRef<str>) -> Result<GoldenReport, GoldenFailure> {
        let normalized = self.normalize(actual.as_ref());
        self.assert_core(normalized.as_bytes(), Some(&normalized))
    }

    fn normalize(&self, text: &str) -> String {
        match &self.normalizer {
            Some(normalizer) => normalizer(text),
            None => text.to_string(),
        }
    }

    fn assert_core(
        &self,
        actual: &[u8],
        actual_text: Option<&str>,
    ) -> Result<GoldenReport, GoldenFailure> {
        let mode = self.effective_mode();
        let existing = match fs::read(&self.path) {
            Ok(bytes) => Some(bytes),
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => {
                return Err(self.io_failure("failed to read golden file", &err));
            }
        };

        match mode {
            Mode::Accept => self.accept(existing.as_deref(), actual),
            Mode::Compare | Mode::ReadOnly => {
                let Some(expected) = existing.as_deref() else {
                    return Err(self.missing_failure(mode));
                };

                if let Some(actual_text) = actual_text {
                    let expected_raw = match std::str::from_utf8(expected) {
                        Ok(text) => text,
                        Err(err) => {
                            let mut display = format!(
                                "golden file is not valid UTF-8: {}\n  {err}\n",
                                self.path.display()
                            );
                            display.push_str(&self.guidance(None, mode));
                            return Err(GoldenFailure {
                                path: self.path.clone(),
                                candidate: None,
                                diff: None,
                                display,
                            });
                        }
                    };
                    let expected_text = self.normalize(expected_raw);
                    if expected_text == actual_text {
                        return Ok(self.match_report());
                    }

                    let (candidate, write_error) = self.write_candidate(mode, actual);
                    let new_label = match &candidate {
                        Some(path) => path.display().to_string(),
                        None => "actual".to_string(),
                    };
                    let diff = unified_diff(
                        &expected_text,
                        actual_text,
                        &self.path.display().to_string(),
                        &new_label,
                        3,
                    );
                    let display = self.mismatch_display(
                        "golden text mismatch",
                        &diff,
                        candidate.as_deref(),
                        write_error.as_ref(),
                        mode,
                    );
                    return Err(GoldenFailure {
                        path: self.path.clone(),
                        candidate,
                        diff: Some(diff),
                        display,
                    });
                }

                if expected == actual {
                    return Ok(self.match_report());
                }

                let (candidate, write_error) = self.write_candidate(mode, actual);
                let diff = byte_diff(expected, actual);
                let display = self.mismatch_display(
                    "golden byte mismatch",
                    &diff,
                    candidate.as_deref(),
                    write_error.as_ref(),
                    mode,
                );
                Err(GoldenFailure {
                    path: self.path.clone(),
                    candidate,
                    diff: Some(diff),
                    display,
                })
            }
        }
    }

    fn accept(
        &self,
        existing: Option<&[u8]>,
        actual: &[u8],
    ) -> Result<GoldenReport, GoldenFailure> {
        match existing {
            Some(expected) if expected == actual => {
                self.remove_candidate_best_effort();
                Ok(self.match_report())
            }
            Some(_) => {
                if let Err(err) = atomic_write(&self.path, actual) {
                    return Err(self.io_failure("failed to write golden file", &err));
                }
                self.remove_candidate_best_effort();
                Ok(GoldenReport {
                    status: Status::Updated,
                    path: self.path.clone(),
                    candidate: None,
                })
            }
            None => {
                if let Err(err) = atomic_write(&self.path, actual) {
                    return Err(self.io_failure("failed to create golden file", &err));
                }
                self.remove_candidate_best_effort();
                Ok(GoldenReport {
                    status: Status::Created,
                    path: self.path.clone(),
                    candidate: None,
                })
            }
        }
    }

    fn match_report(&self) -> GoldenReport {
        GoldenReport {
            status: Status::Match,
            path: self.path.clone(),
            candidate: None,
        }
    }

    fn write_candidate(
        &self,
        mode: Mode,
        actual: &[u8],
    ) -> (Option<PathBuf>, Option<(PathBuf, io::Error)>) {
        if mode != Mode::Compare {
            return (None, None);
        }
        let candidate = self.candidate_path();
        match atomic_write(&candidate, actual) {
            Ok(()) => (Some(candidate), None),
            Err(err) => (None, Some((candidate, err))),
        }
    }

    fn remove_candidate_best_effort(&self) {
        let candidate = self.candidate_path();
        if candidate != self.path {
            let _ = fs::remove_file(candidate);
        }
    }

    fn missing_failure(&self, mode: Mode) -> GoldenFailure {
        let mut display = format!("golden file missing: {}\n", self.path.display());
        display.push_str(&self.guidance(None, mode));
        GoldenFailure {
            path: self.path.clone(),
            candidate: None,
            diff: None,
            display,
        }
    }

    fn mismatch_display(
        &self,
        title: &str,
        diff: &str,
        candidate: Option<&Path>,
        write_error: Option<&(PathBuf, io::Error)>,
        mode: Mode,
    ) -> String {
        let mut display = format!("{title}: {}\n", self.path.display());
        if let Some((path, err)) = write_error {
            display.push_str(&format!(
                "failed to write candidate {}: {err}\n",
                path.display()
            ));
        }
        display.push_str(diff);
        if !diff.ends_with('\n') {
            display.push('\n');
        }
        display.push('\n');
        display.push_str(&self.guidance(candidate, mode));
        display
    }

    fn guidance(&self, candidate: Option<&Path>, mode: Mode) -> String {
        match mode {
            Mode::ReadOnly => {
                let mut out = String::from(
                    "read-only mode: no candidate file was written and the golden file was not modified.",
                );
                out.push('\n');
                out
            }
            Mode::Compare | Mode::Accept => match candidate {
                Some(candidate) => format!(
                    "actual output saved to: {}\ninspect the candidate and rename it over the golden file, or rerun with {ACCEPT_ENV}=1 to accept.\n",
                    candidate.display()
                ),
                None => format!(
                    "rerun with {ACCEPT_ENV}=1 to accept the actual output (or create the golden file manually).\n"
                ),
            },
        }
    }

    fn io_failure(&self, action: &str, err: &io::Error) -> GoldenFailure {
        let display = format!("{action} {}: {err}\n", self.path.display());
        GoldenFailure {
            path: self.path.clone(),
            candidate: None,
            diff: None,
            display,
        }
    }
}

/// Assert that `actual` text matches the golden file at `path`.
///
/// Equivalent to `Golden::new(path).assert_text(actual).map(|_| ())`.
pub fn assert_text(path: impl AsRef<Path>, actual: impl AsRef<str>) -> Result<(), GoldenFailure> {
    Golden::new(path).assert_text(actual).map(|_| ())
}

/// Assert that `actual` bytes match the golden file at `path` exactly.
///
/// Equivalent to `Golden::new(path).assert_bytes(actual).map(|_| ())`.
pub fn assert_bytes(path: impl AsRef<Path>, actual: impl AsRef<[u8]>) -> Result<(), GoldenFailure> {
    Golden::new(path).assert_bytes(actual).map(|_| ())
}

/// Normalize CRLF and lone CR line endings to LF.
///
/// This is opt-in; pass it to [`Golden::normalize_text`] if a golden should
/// tolerate different line endings.
pub fn normalize_crlf(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    out
}

/// Replace every occurrence of `prefix` in `input` with `replacement`.
///
/// An empty prefix leaves the input unchanged.
pub fn normalize_path_prefix(input: &str, prefix: &str, replacement: &str) -> String {
    if prefix.is_empty() {
        input.to_string()
    } else {
        input.replace(prefix, replacement)
    }
}

/// Replace occurrences of the runtime `CARGO_MANIFEST_DIR` path with
/// `<CARGO_MANIFEST_DIR>`.
///
/// If `CARGO_MANIFEST_DIR` is unset or empty, the input is returned unchanged.
/// Use this opt-in normalizer when golden output embeds paths to the crate
/// being tested.
pub fn normalize_workspace_paths(input: &str) -> String {
    match env::var("CARGO_MANIFEST_DIR") {
        Ok(dir) if !dir.is_empty() => normalize_path_prefix(input, &dir, "<CARGO_MANIFEST_DIR>"),
        _ => input.to_string(),
    }
}

fn resolve_path(path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        resolution_base().join(path)
    };
    lexical_normalize(&joined)
}

fn resolution_base() -> PathBuf {
    env::var_os("CARGO_MANIFEST_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    let mut rooted = false;
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => result.push(prefix.as_os_str()),
            Component::RootDir => {
                rooted = true;
                result.push(component.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                let can_pop = matches!(result.components().next_back(), Some(Component::Normal(_)));
                if can_pop {
                    result.pop();
                } else if !rooted {
                    result.push("..");
                }
            }
            Component::Normal(part) => result.push(part),
        }
    }
    if result.as_os_str().is_empty() {
        result.push(".");
    }
    result
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent)?;

    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("path has no file name: {}", path.display()),
        )
    })?;

    let mut last_exists_error = None;
    for attempt in 0u32..1000 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let mut temp_name = OsString::from(".");
        temp_name.push(file_name);
        temp_name.push(format!(".tmp-{}-{nanos}-{attempt}", process::id()));
        let temp_path = parent.join(temp_name);

        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(mut file) => {
                let write_result = file.write_all(bytes).and_then(|_| file.flush());
                drop(file);
                if let Err(err) = write_result {
                    let _ = fs::remove_file(&temp_path);
                    return Err(err);
                }
                if let Err(err) = fs::rename(&temp_path, path) {
                    let _ = fs::remove_file(&temp_path);
                    return Err(err);
                }
                return Ok(());
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                last_exists_error = Some(err);
            }
            Err(err) => return Err(err),
        }
    }

    Err(last_exists_error.unwrap_or_else(|| {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not create a unique temporary file",
        )
    }))
}

fn byte_diff(expected: &[u8], actual: &[u8]) -> String {
    let first_diff = expected
        .iter()
        .zip(actual.iter())
        .position(|(left, right)| left != right)
        .unwrap_or(expected.len().min(actual.len()));

    let max_len = expected.len().max(actual.len());
    let window_start = (first_diff / 16).saturating_sub(2) * 16;
    let aligned_end = align_up(max_len).max((first_diff / 16 + 1) * 16);
    let window_end = align_up(first_diff.saturating_add(64)).min(aligned_end);

    let mut out = format!(
        "  expected {} bytes, actual {} bytes\n  first difference at byte {first_diff} (0x{first_diff:x})\n",
        expected.len(),
        actual.len()
    );
    out.push_str(&format_hex_dump(
        "golden",
        expected,
        window_start,
        window_end,
    ));
    out.push_str(&format_hex_dump("actual", actual, window_start, window_end));
    out
}

fn align_up(value: usize) -> usize {
    value.div_ceil(16) * 16
}

fn format_hex_dump(label: &str, bytes: &[u8], window_start: usize, window_end: usize) -> String {
    let mut out = format!("  {label}:\n");
    if bytes.is_empty() {
        out.push_str("    <empty>\n");
        return out;
    }
    let end = window_end.min(align_up(bytes.len()));
    if window_start >= bytes.len() {
        out.push_str("    <data ended before this window>\n");
        return out;
    }
    let mut offset = window_start;
    while offset < end {
        let row_end = (offset + 16).min(bytes.len()).min(end);
        let row = &bytes[offset..row_end];
        let mut hex = String::with_capacity(48);
        for byte in row {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x} ");
        }
        let ascii: String = row
            .iter()
            .map(|&byte| {
                if (0x20..=0x7e).contains(&byte) {
                    byte as char
                } else {
                    '.'
                }
            })
            .collect();
        out.push_str(&format!("    {offset:08x}  {hex:<48}  |{ascii}|\n"));
        offset += 16;
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffOp<'a> {
    Equal(&'a str),
    Delete(&'a str),
    Insert(&'a str),
}

impl DiffOp<'_> {
    fn is_change(self) -> bool {
        !matches!(self, DiffOp::Equal(_))
    }
}

fn split_diff_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        Vec::new()
    } else {
        text.split_inclusive('\n').collect()
    }
}

fn unified_diff(old: &str, new: &str, old_label: &str, new_label: &str, context: usize) -> String {
    let old_lines = split_diff_lines(old);
    let new_lines = split_diff_lines(new);
    let ops = diff_ops(&old_lines, &new_lines);

    let mut out = format!("--- {old_label}\n+++ {new_label}\n");

    let changes: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter(|(_, op)| op.is_change())
        .map(|(index, _)| index)
        .collect();
    if changes.is_empty() {
        out.push_str("\\ No line-level differences could be represented\n");
        return out;
    }

    let mut groups: Vec<(usize, usize)> = Vec::new();
    for index in changes {
        if let Some(last) = groups.last_mut() {
            if index - last.1 <= 2 * context + 1 {
                last.1 = index;
                continue;
            }
        }
        groups.push((index, index));
    }

    let mut old_pos = vec![0usize; ops.len() + 1];
    let mut new_pos = vec![0usize; ops.len() + 1];
    for (index, op) in ops.iter().enumerate() {
        let advances_old = matches!(op, DiffOp::Equal(_) | DiffOp::Delete(_));
        let advances_new = matches!(op, DiffOp::Equal(_) | DiffOp::Insert(_));
        old_pos[index + 1] = old_pos[index] + usize::from(advances_old);
        new_pos[index + 1] = new_pos[index] + usize::from(advances_new);
    }

    for (first, last) in groups {
        let start = first.saturating_sub(context);
        let end = (last + 1 + context).min(ops.len());
        let old_count = old_pos[end] - old_pos[start];
        let new_count = new_pos[end] - new_pos[start];
        let old_start = if old_count == 0 {
            old_pos[start]
        } else {
            old_pos[start] + 1
        };
        let new_start = if new_count == 0 {
            new_pos[start]
        } else {
            new_pos[start] + 1
        };
        use std::fmt::Write as _;
        let _ = writeln!(
            out,
            "@@ -{old_start},{old_count} +{new_start},{new_count} @@"
        );
        for op in &ops[start..end] {
            match op {
                DiffOp::Equal(line) => push_diff_line(&mut out, ' ', line),
                DiffOp::Delete(line) => push_diff_line(&mut out, '-', line),
                DiffOp::Insert(line) => push_diff_line(&mut out, '+', line),
            }
        }
    }
    out
}

fn push_diff_line(out: &mut String, marker: char, raw_line: &str) {
    let (body, has_newline) = match raw_line.strip_suffix('\n') {
        Some(body) => (body, true),
        None => (raw_line, false),
    };
    out.push(marker);
    for ch in body.chars() {
        if ch == '\r' {
            out.push_str("\\r");
        } else {
            out.push(ch);
        }
    }
    out.push('\n');
    if !has_newline {
        out.push_str("\\ No newline at end of file\n");
    }
}

fn diff_ops<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<DiffOp<'a>> {
    let mut prefix = 0;
    while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old.len() - prefix
        && suffix < new.len() - prefix
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_mid = &old[prefix..old.len() - suffix];
    let new_mid = &new[prefix..new.len() - suffix];

    let mut ops = Vec::with_capacity(old.len().max(new.len()));
    for line in &old[..prefix] {
        ops.push(DiffOp::Equal(line));
    }
    append_middle_ops(old_mid, new_mid, &mut ops);
    for line in &old[old.len() - suffix..] {
        ops.push(DiffOp::Equal(line));
    }
    ops
}

fn append_middle_ops<'a>(old: &[&'a str], new: &[&'a str], ops: &mut Vec<DiffOp<'a>>) {
    let cells = (old.len() + 1).saturating_mul(new.len() + 1);
    const MAX_LCS_CELLS: usize = 4_000_000;
    if cells > MAX_LCS_CELLS {
        for line in old {
            ops.push(DiffOp::Delete(line));
        }
        for line in new {
            ops.push(DiffOp::Insert(line));
        }
        return;
    }

    let cols = new.len() + 1;
    let mut table = vec![0u32; cells];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            table[i * cols + j] = if old[i] == new[j] {
                table[(i + 1) * cols + (j + 1)] + 1
            } else {
                table[(i + 1) * cols + j].max(table[i * cols + (j + 1)])
            };
        }
    }

    let (mut i, mut j) = (0usize, 0usize);
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            ops.push(DiffOp::Equal(old[i]));
            i += 1;
            j += 1;
        } else if table[(i + 1) * cols + j] >= table[i * cols + (j + 1)] {
            ops.push(DiffOp::Delete(old[i]));
            i += 1;
        } else {
            ops.push(DiffOp::Insert(new[j]));
            j += 1;
        }
    }
    while i < old.len() {
        ops.push(DiffOp::Delete(old[i]));
        i += 1;
    }
    while j < new.len() {
        ops.push(DiffOp::Insert(new[j]));
        j += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, MutexGuard};

    static ENV_LOCK: Mutex<()> = Mutex::new(());
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            let path = env::temp_dir().join(format!(
                "maxwell-golden-test-{label}-{}-{nanos}-{id}",
                process::id()
            ));
            fs::create_dir_all(&path).expect("golden test setup");
            Self { path }
        }

        fn join(&self, path: impl AsRef<Path>) -> PathBuf {
            self.path.join(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    struct EnvGuard {
        key: &'static str,
        previous: Option<OsString>,
        _lock: MutexGuard<'static, ()>,
    }

    impl EnvGuard {
        fn set(key: &'static str, value: &str) -> Self {
            let lock = ENV_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
            let previous = env::var_os(key);
            // SAFETY: tests that touch process environment serialize on ENV_LOCK.
            unsafe { env::set_var(key, value) };
            Self {
                key,
                previous,
                _lock: lock,
            }
        }

        fn remove(key: &'static str) -> Self {
            let lock = ENV_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
            let previous = env::var_os(key);
            // SAFETY: tests that touch process environment serialize on ENV_LOCK.
            unsafe { env::remove_var(key) };
            Self {
                key,
                previous,
                _lock: lock,
            }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            // SAFETY: EnvGuard still holds ENV_LOCK until after this drop body.
            unsafe {
                match &self.previous {
                    Some(value) => env::set_var(self.key, value),
                    None => env::remove_var(self.key),
                }
            }
        }
    }

    #[test]
    fn matching_text_reports_match_and_writes_no_candidate() {
        let dir = TempDir::new("match-text");
        let golden = dir.join("golden.txt");
        fs::write(&golden, "hello\nworld\n").expect("golden test setup");

        let report = Golden::new(&golden)
            .mode(Mode::Compare)
            .assert_text("hello\nworld\n")
            .expect("golden test setup");
        assert_eq!(report.status, Status::Match);
        assert_eq!(report.path, golden);
        assert!(report.candidate.is_none());
        assert!(!dir.join("golden.txt.new").exists());
    }

    #[test]
    fn matching_bytes_reports_match() {
        let dir = TempDir::new("match-bytes");
        let golden = dir.join("golden.bin");
        fs::write(&golden, [0u8, 1, 2, 255]).expect("golden test setup");

        let report = Golden::new(&golden)
            .mode(Mode::Compare)
            .assert_bytes([0u8, 1, 2, 255])
            .expect("golden test setup");
        assert_eq!(report.status, Status::Match);

        let report = Golden::new(&golden)
            .mode(Mode::Compare)
            .assert([0u8, 1, 2, 255])
            .expect("golden test setup");
        assert_eq!(report.status, Status::Match);
    }

    #[test]
    fn text_mismatch_fails_with_unified_diff_and_candidate() {
        let dir = TempDir::new("mismatch-text");
        let golden = dir.join("golden.txt");
        let original = "line one\nline two\nline three\nline four\nline five\n";
        fs::write(&golden, original).expect("golden test setup");

        let actual = "line one\nline two changed\nline three\nline four\nline five\nline six\n";
        let failure = Golden::new(&golden)
            .mode(Mode::Compare)
            .assert_text(actual)
            .expect_err("expected golden failure");

        assert_eq!(failure.path(), golden);
        let candidate = dir.join("golden.txt.new");
        assert_eq!(failure.candidate(), Some(candidate.as_path()));
        assert!(candidate.exists());
        assert_eq!(
            fs::read_to_string(&candidate).expect("golden test setup"),
            actual
        );
        assert_eq!(
            fs::read_to_string(&golden).expect("golden test setup"),
            original
        );

        let diff = failure.diff().expect("text failure has diff");
        assert!(diff.contains("--- "), "{diff}");
        assert!(diff.contains("+++ "), "{diff}");
        assert!(diff.contains("@@ -"), "{diff}");
        assert!(diff.contains("-line two"), "{diff}");
        assert!(diff.contains("+line two changed"), "{diff}");
        assert!(diff.contains(" line one"), "{diff}");
        assert!(diff.contains("+line six"), "{diff}");

        let rendered = failure.to_string();
        assert!(rendered.contains("golden text mismatch"));
        assert!(rendered.contains(ACCEPT_ENV));
        assert!(rendered.contains("golden.txt.new"));
    }

    #[test]
    fn custom_actual_suffix_is_used_for_candidates() {
        let dir = TempDir::new("suffix");
        let golden = dir.join("golden.txt");
        fs::write(&golden, "old").expect("golden test setup");

        let failure = Golden::new(&golden)
            .mode(Mode::Compare)
            .actual_suffix(".actual")
            .assert_text("new")
            .expect_err("expected golden failure");
        let candidate = dir.join("golden.txt.actual");
        assert_eq!(failure.candidate(), Some(candidate.as_path()));
        assert_eq!(
            fs::read_to_string(&candidate).expect("golden test setup"),
            "new"
        );

        let failure = Golden::new(&golden)
            .mode(Mode::Compare)
            .actual_suffix("candidate")
            .assert_text("new")
            .expect_err("expected golden failure");
        assert!(dir.join("golden.txt.candidate").exists());
        assert!(
            failure
                .candidate()
                .expect("golden test setup")
                .ends_with("golden.txt.candidate")
        );
    }

    #[test]
    fn missing_golden_fails_without_creating_anything() {
        let dir = TempDir::new("missing");
        let golden = dir.join("nested").join("golden.txt");

        let failure = Golden::new(&golden)
            .mode(Mode::Compare)
            .assert_text("actual")
            .expect_err("expected golden failure");

        assert_eq!(failure.path(), golden);
        assert_eq!(failure.candidate(), None);
        assert_eq!(failure.diff(), None);
        assert!(!golden.exists());
        assert!(!dir.join("nested").exists());
        let rendered = failure.to_string();
        assert!(rendered.contains("golden file missing"));
        assert!(rendered.contains(ACCEPT_ENV));
    }

    #[test]
    fn accept_creates_missing_golden_and_parent_directories() {
        let dir = TempDir::new("accept-create");
        let golden = dir.join("nested").join("deeper").join("golden.txt");

        let report = Golden::new(&golden)
            .mode(Mode::Accept)
            .assert_text("created\n")
            .expect("golden test setup");

        assert_eq!(report.status, Status::Created);
        assert_eq!(report.path, golden);
        assert_eq!(
            fs::read_to_string(&golden).expect("golden test setup"),
            "created\n"
        );
        assert!(!Golden::new(&golden).candidate_path().exists());
    }

    #[test]
    fn accept_overwrites_and_removes_stale_candidate() {
        let dir = TempDir::new("accept-update");
        let golden = dir.join("golden.txt");
        let candidate = dir.join("golden.txt.new");
        fs::write(&golden, "old").expect("golden test setup");
        fs::write(&candidate, "stale candidate").expect("golden test setup");

        let report = Golden::new(&golden)
            .mode(Mode::Accept)
            .assert_text("new")
            .expect("golden test setup");

        assert_eq!(report.status, Status::Updated);
        assert_eq!(
            fs::read_to_string(&golden).expect("golden test setup"),
            "new"
        );
        assert!(!candidate.exists());
    }

    #[test]
    fn accept_matching_content_reports_match_and_removes_stale_candidate() {
        let dir = TempDir::new("accept-match");
        let golden = dir.join("golden.txt");
        let candidate = dir.join("golden.txt.new");
        fs::write(&golden, "same").expect("golden test setup");
        fs::write(&candidate, "stale").expect("golden test setup");

        let report = Golden::new(&golden)
            .mode(Mode::Accept)
            .assert_text("same")
            .expect("golden test setup");
        assert_eq!(report.status, Status::Match);
        assert!(!candidate.exists());
    }

    #[test]
    fn read_only_mode_never_writes_candidates_or_goldens() {
        let dir = TempDir::new("read-only");
        let golden = dir.join("golden.txt");
        fs::write(&golden, "old").expect("golden test setup");

        let failure = Golden::new(&golden)
            .mode(Mode::ReadOnly)
            .assert_text("new")
            .expect_err("expected golden failure");
        assert_eq!(failure.candidate(), None);
        assert!(!dir.join("golden.txt.new").exists());
        assert_eq!(
            fs::read_to_string(&golden).expect("golden test setup"),
            "old"
        );
        assert!(failure.to_string().contains("read-only mode"));

        let missing = dir.join("missing.txt");
        let failure = Golden::new(&missing)
            .mode(Mode::ReadOnly)
            .assert_text("new")
            .expect_err("expected golden failure");
        assert!(!missing.exists());
        assert!(failure.to_string().contains("read-only mode"));
    }

    #[test]
    fn byte_mismatch_reports_offset_hex_dump_and_candidate() {
        let dir = TempDir::new("bytes-diff");
        let golden = dir.join("golden.bin");
        let expected: Vec<u8> = (0..64u8).collect();
        fs::write(&golden, &expected).expect("golden test setup");

        let mut actual = expected.clone();
        actual[37] = 0xff;
        let failure = Golden::new(&golden)
            .mode(Mode::Compare)
            .assert_bytes(&actual)
            .expect_err("expected golden failure");

        let diff = failure.diff().expect("byte failure has diff");
        assert!(diff.contains("first difference at byte 37"), "{diff}");
        assert!(diff.contains("0x25"), "{diff}");
        assert!(diff.contains("00000020"), "{diff}");
        assert!(diff.contains("|"), "{diff}");
        assert!(diff.contains("golden:"), "{diff}");
        assert!(diff.contains("actual:"), "{diff}");

        let candidate = dir.join("golden.bin.new");
        assert_eq!(failure.candidate(), Some(candidate.as_path()));
        assert_eq!(fs::read(&candidate).expect("golden test setup"), actual);
        assert_eq!(fs::read(&golden).expect("golden test setup"), expected);

        // Length differences are also reported at the first missing offset.
        let failure = Golden::new(&golden)
            .mode(Mode::Compare)
            .assert_bytes(&expected[..10])
            .expect_err("expected golden failure");
        let diff = failure.diff().expect("golden test setup");
        assert!(
            diff.contains("expected 64 bytes, actual 10 bytes"),
            "{diff}"
        );
        assert!(diff.contains("first difference at byte 10"), "{diff}");
    }

    #[test]
    fn normalizer_is_opt_in_and_applied_to_both_sides() {
        let dir = TempDir::new("normalize");
        let golden = dir.join("golden.txt");
        fs::write(&golden, "alpha\r\nbeta\r\n").expect("golden test setup");

        // Without normalization CRLF is not silently changed.
        let failure = Golden::new(&golden)
            .mode(Mode::Compare)
            .assert_text("alpha\nbeta\n")
            .expect_err("expected golden failure");
        let diff = failure.diff().expect("golden test setup");
        assert!(diff.contains("-alpha\\r"), "{diff}");
        assert!(diff.contains("+alpha"), "{diff}");

        // With normalize_crlf both sides compare equal and no candidate exists.
        let report = Golden::new(&golden)
            .mode(Mode::Compare)
            .normalize_text(normalize_crlf)
            .assert_text("alpha\nbeta\n")
            .expect("golden test setup");
        assert_eq!(report.status, Status::Match);

        // A custom normalizer runs on the expected file too.
        let report = Golden::new(&golden)
            .mode(Mode::Compare)
            .normalize_text(|text| text.to_uppercase().replace('\r', ""))
            .assert_text("ALPHA\nBETA\n")
            .expect("golden test setup");
        assert_eq!(report.status, Status::Match);

        // Accept mode stores the normalized actual output.
        let created = dir.join("normalized.txt");
        Golden::new(&created)
            .mode(Mode::Accept)
            .normalize_text(normalize_crlf)
            .assert_text("x\r\ny\r\n")
            .expect("golden test setup");
        assert_eq!(
            fs::read_to_string(&created).expect("golden test setup"),
            "x\ny\n"
        );
    }

    #[test]
    fn missing_trailing_newline_diff_is_visible() {
        let dir = TempDir::new("newline");
        let golden = dir.join("golden.txt");
        fs::write(&golden, "same").expect("golden test setup");

        let failure = Golden::new(&golden)
            .mode(Mode::Compare)
            .assert_text("same\n")
            .expect_err("expected golden failure");
        let diff = failure.diff().expect("golden test setup");
        assert!(diff.contains("\\ No newline at end of file"), "{diff}");
        assert!(diff.contains("-same"), "{diff}");
        assert!(diff.contains("+same"), "{diff}");
    }

    #[test]
    fn byte_comparison_does_not_apply_text_normalizer() {
        let dir = TempDir::new("bytes-ignore-normalizer");
        let golden = dir.join("golden.bin");
        fs::write(&golden, "a\r\nb\r\n").expect("golden test setup");

        let failure = Golden::new(&golden)
            .mode(Mode::Compare)
            .normalize_text(normalize_crlf)
            .assert_bytes("a\nb\n")
            .expect_err("expected golden failure");
        assert!(
            failure
                .diff()
                .expect("golden test setup")
                .contains("first difference")
        );
    }

    #[test]
    fn relative_paths_resolve_against_cargo_manifest_dir() {
        let dir = TempDir::new("path-resolution");
        let _env = EnvGuard::set(
            "CARGO_MANIFEST_DIR",
            dir.path.to_str().expect("golden test setup"),
        );
        let nested = dir.join("fixtures").join("golden.txt");
        fs::create_dir_all(nested.parent().expect("golden test setup")).expect("golden test setup");
        fs::write(&nested, "resolved\n").expect("golden test setup");

        let report = Golden::new("fixtures/./sub/../golden.txt")
            .mode(Mode::ReadOnly)
            .assert_text("resolved\n")
            .expect("golden test setup");
        assert_eq!(report.status, Status::Match);
        assert_eq!(report.path, nested);

        // Absolute paths are allowed and lexically normalized too.
        let absolute = format!("{}/fixtures/../fixtures/golden.txt", dir.path.display());
        let report = Golden::new(&absolute)
            .mode(Mode::ReadOnly)
            .assert_text("resolved\n")
            .expect("golden test setup");
        assert_eq!(report.path, nested);
    }

    #[test]
    fn relative_path_falls_back_to_current_dir_when_env_absent() {
        let _env = EnvGuard::remove("CARGO_MANIFEST_DIR");
        let cwd = env::current_dir().expect("golden test setup");
        let golden = Golden::new("some/relative/file.txt");
        assert_eq!(
            golden.path(),
            lexical_normalize(&cwd.join("some/relative/file.txt"))
        );
    }

    #[test]
    fn env_accept_creates_and_then_matches_via_convenience_api() {
        let dir = TempDir::new("env-accept");
        let golden = dir.join("nested").join("golden.txt");

        {
            let _env = EnvGuard::set(ACCEPT_ENV, "YeS");
            assert!(accept_enabled());
            assert_text(&golden, "accepted\n").expect("golden test setup");
            assert_eq!(
                fs::read_to_string(&golden).expect("golden test setup"),
                "accepted\n"
            );
            assert!(Golden::new(&golden).effective_mode() == Mode::Accept);
        }

        {
            let _env = EnvGuard::set(ACCEPT_ENV, "0");
            assert!(!accept_enabled());
            assert_text(&golden, "accepted\n").expect("golden test setup");
        }

        {
            let _env = EnvGuard::set(ACCEPT_ENV, "off");
            let failure = assert_text(&golden, "different\n").expect_err("expected golden failure");
            assert!(failure.candidate().is_some());
            assert!(failure.to_string().contains(ACCEPT_ENV));
            assert_eq!(
                fs::read_to_string(&golden).expect("golden test setup"),
                "accepted\n"
            );
        }
    }

    #[test]
    fn truthy_values_are_case_insensitive() {
        for value in ["1", "true", "TRUE", " yes ", "On"] {
            assert!(is_truthy(value), "{value:?} should be truthy");
        }
        for value in ["", "0", "false", "no", "off", "2", "y"] {
            assert!(!is_truthy(value), "{value:?} should be falsy");
        }
    }

    #[test]
    fn top_level_assert_bytes_matches_and_fails() {
        let dir = TempDir::new("top-level-bytes");
        let golden = dir.join("golden.bin");
        fs::write(&golden, [1u8, 2, 3]).expect("golden test setup");

        let env = EnvGuard::set(ACCEPT_ENV, "0");
        assert_bytes(&golden, [1u8, 2, 3]).expect("golden test setup");
        let failure = assert_bytes(&golden, [1u8, 9, 3]).expect_err("expected golden failure");
        assert!(failure.candidate().is_some());
        drop(env);
    }

    #[test]
    fn workspace_path_normalizer_replaces_manifest_dir() {
        let dir = TempDir::new("workspace-paths");
        let _env = EnvGuard::set(
            "CARGO_MANIFEST_DIR",
            dir.path.to_str().expect("golden test setup"),
        );
        let manifest = dir.path.to_str().expect("golden test setup");
        let input = format!("file: {manifest}/src/lib.rs");
        assert_eq!(
            normalize_workspace_paths(&input),
            "file: <CARGO_MANIFEST_DIR>/src/lib.rs"
        );
        assert_eq!(normalize_path_prefix("a/b/a", "a", "X"), "X/b/X");
        assert_eq!(normalize_path_prefix("abc", "", "X"), "abc");
    }

    #[test]
    fn parallel_accepts_do_not_interfere() {
        let dir = TempDir::new("parallel");
        let mut handles = Vec::new();
        for index in 0..16 {
            let path = dir.join(format!("case-{index}.txt"));
            let expected = format!("output {index}\n");
            handles.push(std::thread::spawn(move || {
                let report = Golden::new(&path)
                    .mode(Mode::Accept)
                    .assert_text(&expected)
                    .expect("golden test setup");
                assert_eq!(report.status, Status::Created);
                assert_eq!(
                    fs::read_to_string(&path).expect("golden test setup"),
                    expected
                );
            }));
        }
        for handle in handles {
            handle.join().expect("golden test setup");
        }
        // No temp files left behind.
        let leftovers: Vec<_> = fs::read_dir(&dir.path)
            .expect("golden test setup")
            .map(|entry| entry.expect("golden test setup").file_name())
            .filter(|name| name.to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
    }
}
