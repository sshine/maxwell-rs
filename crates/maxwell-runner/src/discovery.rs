//! Cargo artifact discovery and per-binary test listing.

use crate::RunnerError;
use maxwell_core::{ListResponse, PROTOCOL_VERSION, TestInfo};
use serde::Deserialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A test binary discovered from Cargo's compiler-artifact messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestBinary {
    pub package: Option<String>,
    pub target: String,
    pub executable: PathBuf,
    pub kind: Vec<String>,
    /// Directory containing the owning package's Cargo.toml. Test processes
    /// run here, like they do under `cargo test`, so relative paths in tests
    /// (golden files in particular) resolve against the package being tested.
    pub manifest_dir: Option<PathBuf>,
}

impl TestBinary {
    pub fn label(&self) -> String {
        match &self.package {
            Some(package) if !package.is_empty() => format!("{package}::{}", self.target),
            _ => self.target.clone(),
        }
    }
}

/// One test binary and the tests it advertised.
#[derive(Clone, Debug)]
pub struct TestSuite {
    pub binary: TestBinary,
    pub native: bool,
    pub tests: Vec<TestInfo>,
}

/// How to invoke Cargo to discover test binaries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CargoInvocation {
    pub program: String,
    pub args: Vec<String>,
}

impl CargoInvocation {
    pub fn default_test() -> Self {
        Self {
            program: "cargo".to_string(),
            args: vec![
                "test".to_string(),
                "--no-run".to_string(),
                "--message-format=json".to_string(),
            ],
        }
    }

    pub fn new(
        program: impl Into<String>,
        args: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
        }
    }

    pub fn command_line(&self) -> String {
        let mut parts = vec![self.program.clone()];
        parts.extend(self.args.iter().cloned());
        parts.join(" ")
    }
}

impl Default for CargoInvocation {
    fn default() -> Self {
        Self::default_test()
    }
}

#[derive(Debug, Deserialize)]
struct CargoMessage {
    reason: Option<String>,
    package_id: Option<String>,
    manifest_path: Option<PathBuf>,
    target: Option<ArtifactTarget>,
    profile: Option<ArtifactProfile>,
    executable: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ArtifactTarget {
    #[serde(default)]
    name: String,
    #[serde(default)]
    kind: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ArtifactProfile {
    #[serde(default)]
    test: bool,
}

/// Discover test executables by running the configured Cargo command and
/// reading its JSON messages.
///
/// The command runs in the caller's current directory, so invoking the
/// runner from a workspace member keeps Cargo's normal member-directory
/// behavior.
pub fn discover_binaries(cargo: &CargoInvocation) -> Result<Vec<TestBinary>, RunnerError> {
    let output = Command::new(&cargo.program)
        .args(&cargo.args)
        .output()
        .map_err(|error| RunnerError::io(format!("running `{}`", cargo.command_line()), error))?;
    if !output.status.success() {
        return Err(RunnerError::CommandFailed {
            command: cargo.command_line(),
            status: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut binaries = parse_cargo_messages(&stdout);
    binaries.sort_by(|left, right| {
        left.label()
            .cmp(&right.label())
            .then_with(|| left.executable.cmp(&right.executable))
    });
    let mut seen = HashSet::new();
    binaries.retain(|binary| seen.insert(binary.executable.clone()));
    Ok(binaries)
}

fn parse_cargo_messages(stdout: &str) -> Vec<TestBinary> {
    let mut binaries = Vec::new();
    for line in stdout.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_str::<CargoMessage>(line) else {
            continue;
        };
        if message.reason.as_deref() != Some("compiler-artifact") {
            continue;
        }
        let Some(profile) = message.profile else {
            continue;
        };
        if !profile.test {
            continue;
        }
        let Some(executable) = message.executable else {
            continue;
        };
        if executable.is_empty() {
            continue;
        }
        let Some(target) = message.target else {
            continue;
        };
        let package = message
            .package_id
            .as_deref()
            .and_then(package_name_from_id)
            .or_else(|| package_name_from_manifest(message.manifest_path.as_deref()));
        binaries.push(TestBinary {
            package,
            target: target.name,
            executable: PathBuf::from(executable),
            kind: target.kind,
            manifest_dir: message
                .manifest_path
                .and_then(|path| path.parent().map(Path::to_path_buf)),
        });
    }
    binaries
}

fn package_name_from_id(package_id: &str) -> Option<String> {
    if let Some((_, fragment)) = package_id.rsplit_once('#') {
        let fragment = fragment.trim();
        if fragment.is_empty() {
            return None;
        }
        if let Some((name, _version)) = fragment.split_once('@') {
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
        if !looks_like_version(fragment) {
            return Some(fragment.to_string());
        }
        return None;
    }
    let mut parts = package_id.split_whitespace();
    let name = parts.next()?;
    if parts.next().is_some() {
        Some(name.to_string())
    } else {
        None
    }
}

fn looks_like_version(text: &str) -> bool {
    text.chars()
        .next()
        .is_some_and(|character| character.is_ascii_digit())
        && text.contains('.')
}

fn package_name_from_manifest(manifest_path: Option<&Path>) -> Option<String> {
    let parent = manifest_path?.parent()?;
    let name = parent.file_name()?.to_string_lossy().into_owned();
    if name.is_empty() { None } else { Some(name) }
}

/// Discover every test suite in the workspace, listing each binary's tests.
pub fn discover_suites(cargo: &CargoInvocation) -> Result<Vec<TestSuite>, RunnerError> {
    let binaries = discover_binaries(cargo)?;
    let mut suites = Vec::with_capacity(binaries.len());
    for binary in binaries {
        suites.push(list_suite(&binary)?);
    }
    Ok(suites)
}

/// List the tests in one binary.
///
/// Native Maxwell binaries answer `--maxwell-list` with a JSON
/// [`ListResponse`]. Anything else, including binaries that reject the flag,
/// falls back to libtest's terse `--list --format terse`.
pub fn list_suite(binary: &TestBinary) -> Result<TestSuite, RunnerError> {
    let native_output = run_listing(binary, &["--maxwell-list"])?;
    if native_output.status.success() {
        if let Ok(response) = serde_json::from_slice::<ListResponse>(&native_output.stdout) {
            if response.protocol == PROTOCOL_VERSION {
                let mut tests = response.tests;
                sort_tests(&mut tests);
                return Ok(TestSuite {
                    binary: binary.clone(),
                    native: true,
                    tests,
                });
            }
        }
    }

    let legacy_output = run_listing(binary, &["--list", "--format", "terse"])?;
    if !legacy_output.status.success() {
        return Err(RunnerError::CommandFailed {
            command: format!("{} --list --format terse", binary.executable.display()),
            status: legacy_output.status.code(),
            stderr: String::from_utf8_lossy(&legacy_output.stderr).into_owned(),
        });
    }
    let stdout = String::from_utf8_lossy(&legacy_output.stdout);
    let mut tests = maxwell_libtest::parse_terse_listing(&stdout);
    sort_tests(&mut tests);
    Ok(TestSuite {
        binary: binary.clone(),
        native: false,
        tests,
    })
}

/// Configure a test-binary process with the working directory and manifest
/// environment that `cargo test` would provide for its owning package.
pub(crate) fn configure_package_command(command: &mut Command, binary: &TestBinary) {
    if let Some(dir) = &binary.manifest_dir {
        command.current_dir(dir);
        command.env("CARGO_MANIFEST_DIR", dir);
    }
}

fn run_listing(binary: &TestBinary, args: &[&str]) -> Result<Output, RunnerError> {
    let mut command = Command::new(&binary.executable);
    command.args(args);
    configure_package_command(&mut command, binary);
    command.output().map_err(|error| {
        RunnerError::io(
            format!("listing tests with `{}`", binary.executable.display()),
            error,
        )
    })
}

fn sort_tests(tests: &mut [TestInfo]) {
    tests.sort_by(|left, right| {
        left.id
            .cmp(&right.id)
            .then_with(|| left.name.cmp(&right.name))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_test_profile_artifacts_with_executables() {
        let messages = r#"
{"reason":"compiler-artifact","package_id":"path+file:///work/maxwell#maxwell@0.1.0","manifest_path":"/work/maxwell/Cargo.toml","target":{"name":"native","kind":["test"]},"profile":{"test":true},"executable":"/work/target/debug/deps/native-abc"}
{"reason":"compiler-artifact","package_id":"path+file:///work/maxwell#maxwell@0.1.0","target":{"name":"maxwell","kind":["lib"]},"profile":{"test":false},"executable":"/work/target/debug/libmaxwell.rlib"}
{"reason":"build-finished","success":true}
not json
{"reason":"compiler-artifact","package_id":"path+file:///work/maxwell#maxwell@0.1.0","target":{"name":"unit","kind":["lib"]},"profile":{"test":true}}
"#;
        let binaries = parse_cargo_messages(messages);
        assert_eq!(binaries.len(), 1);
        assert_eq!(binaries[0].package.as_deref(), Some("maxwell"));
        assert_eq!(binaries[0].target, "native");
        assert_eq!(binaries[0].label(), "maxwell::native");
        assert_eq!(
            binaries[0].executable,
            PathBuf::from("/work/target/debug/deps/native-abc")
        );
    }

    #[test]
    fn package_names_fall_back_to_manifest_directory() {
        let messages = r#"{"reason":"compiler-artifact","package_id":"path+file:///work/demo#0.1.0","manifest_path":"/work/demo/Cargo.toml","target":{"name":"it","kind":["test"]},"profile":{"test":true},"executable":"/tmp/it"}"#;
        let binaries = parse_cargo_messages(messages);
        assert_eq!(binaries.len(), 1);
        assert_eq!(binaries[0].package.as_deref(), Some("demo"));
    }

    #[test]
    fn package_ids_support_legacy_format() {
        assert_eq!(
            package_name_from_id("demo 0.1.0 (path+file:///work/demo)").as_deref(),
            Some("demo")
        );
        assert_eq!(
            package_name_from_id("path+file:///work/demo#demo@0.1.0").as_deref(),
            Some("demo")
        );
        assert_eq!(package_name_from_id("demo"), None);
    }
}
