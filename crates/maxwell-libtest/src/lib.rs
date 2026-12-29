//! Helpers for speaking to test binaries built with the built-in libtest
//! harness.
//!
//! Maxwell's native harness has its own JSON protocol, but a workspace also
//! contains ordinary Rust tests. This crate isolates the small amount of
//! legacy listing and execution parsing needed to run those too.

use maxwell_core::TestInfo;

/// Parse the terse output of libtest's `--list --format terse`.
///
/// Each test appears as `fully::qualified::name: test`. Other lines (for
/// example benchmark entries or empty lines) are ignored.
pub fn parse_terse_listing(stdout: &str) -> Vec<TestInfo> {
    let mut tests = Vec::new();
    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((name, kind)) = line.rsplit_once(':') else {
            continue;
        };
        if kind.trim() != "test" {
            continue;
        }
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let (module, short_name) = match name.rsplit_once("::") {
            Some((module, short)) if !module.is_empty() && !short.is_empty() => (module, short),
            _ => ("", name),
        };
        tests.push(TestInfo::new(name, short_name, module));
    }
    tests
}

/// Arguments that run exactly one legacy libtest test and keep its output on
/// the pipes so the runner can capture it.
pub fn run_arguments(name: &str, include_ignored: bool) -> Vec<String> {
    let mut args = vec![
        "--exact".to_string(),
        name.to_string(),
        "--nocapture".to_string(),
    ];
    if include_ignored {
        args.push("--include-ignored".to_string());
    }
    args
}

/// Build a failure message from a legacy test process's captured output.
pub fn failure_message(exit_code: Option<i32>, stdout: &str, stderr: &str) -> String {
    let mut message = String::new();
    append_output(&mut message, stdout);
    append_output(&mut message, stderr);
    if message.is_empty() {
        match exit_code {
            Some(code) => format!("test failed with exit status {code}"),
            None => "test process terminated by signal".to_string(),
        }
    } else {
        message
    }
}

fn append_output(message: &mut String, text: &str) {
    let text = text.trim_matches(['\r', '\n']);
    if text.is_empty() {
        return;
    }
    if !message.is_empty() {
        message.push('\n');
    }
    message.push_str(text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_terse_listing_and_extracts_modules() {
        let stdout = "\
tests::plain: test
crate::nested::deep::case: test
benchmark_like: benchmark
not a test line

top_level: test
";
        let tests = parse_terse_listing(stdout);
        assert_eq!(tests.len(), 3);
        assert_eq!(tests[0].id, "tests::plain");
        assert_eq!(tests[0].name, "plain");
        assert_eq!(tests[0].module, "tests");
        assert_eq!(tests[1].id, "crate::nested::deep::case");
        assert_eq!(tests[1].name, "case");
        assert_eq!(tests[1].module, "crate::nested::deep");
        assert_eq!(tests[2].id, "top_level");
        assert_eq!(tests[2].name, "top_level");
        assert_eq!(tests[2].module, "");
    }

    #[test]
    fn run_arguments_are_exact_and_include_ignored_only_when_asked() {
        assert_eq!(
            run_arguments("tests::case", false),
            vec!["--exact", "tests::case", "--nocapture"]
        );
        assert_eq!(
            run_arguments("tests::case", true),
            vec!["--exact", "tests::case", "--nocapture", "--include-ignored"]
        );
    }

    #[test]
    fn failure_message_combines_streams_and_falls_back_to_exit_status() {
        assert_eq!(
            failure_message(Some(101), "first\n", "\nsecond\n"),
            "first\nsecond"
        );
        assert_eq!(
            failure_message(Some(101), "", ""),
            "test failed with exit status 101"
        );
        assert_eq!(
            failure_message(None, "", ""),
            "test process terminated by signal"
        );
    }
}
