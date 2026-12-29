//! `cargo maxwell`: the command-line front end for Maxwell's runner.

use maxwell_core::Status;
use maxwell_runner::{
    CargoInvocation, RunOptions, RunOutcome, TestFilter, TestResultEntry, default_workers,
    discover_suites, run_suites,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::IsTerminal;
use std::time::Duration;

const HELP: &str = "\
cargo maxwell: discover and run Maxwell tests

USAGE:
    cargo maxwell [run] [OPTIONS] [FILTER ...]
    cargo maxwell list [OPTIONS] [FILTER ...]

COMMANDS:
    run     Build and run tests (default)
    list    List fully qualified test names without running them

OPTIONS:
    -p, --package <PACKAGE>    Pass a package selection through to Cargo
    -E <FILTER>                Add a substring filter (repeatable)
    --exact                    Match filters against whole ids or names
    --test-threads <N>         Number of concurrent test workers
    --timeout <SECONDS>        Per-test timeout, with fractional seconds allowed
    --fail-fast                Stop starting new tests after the first failure
    --no-capture               Stream test stdout/stderr live while still capturing it
    --ignored                  Run only ignored tests
    --include-ignored          Run ignored tests as well as normal tests
    --accept                   Set MAXWELL_GOLDEN_ACCEPT=1 for test processes
    --seed <N>                 Set MAXWELL_SEED for test processes
    --retries <N>              Retry failed tests up to N extra times and mark passes as flaky
    --group-limit <N>          Maximum concurrent tests in one named group (default 1)
    --compact                  Hide successful test lines
    --hide-successes           Alias for --compact
    --json                     Emit structured JSON
    -h, --help                 Show this help
    -V, --version              Show the version
";

fn main() {
    let code = match real_main() {
        Ok(code) => code,
        Err(message) => {
            eprintln!("maxwell: {message}");
            1
        }
    };
    std::process::exit(code);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Run,
    List,
}

#[derive(Clone, Debug)]
struct Cli {
    command: Command,
    packages: Vec<String>,
    filters: Vec<String>,
    exact: bool,
    test_threads: Option<usize>,
    timeout: Option<Duration>,
    fail_fast: bool,
    no_capture: bool,
    ignored: bool,
    include_ignored: bool,
    accept: bool,
    seed: Option<u64>,
    compact: bool,
    json: bool,
    retries: u32,
    group_limit: Option<usize>,
}

impl Cli {
    fn new(command: Command) -> Self {
        Self {
            command,
            packages: Vec::new(),
            filters: Vec::new(),
            exact: false,
            test_threads: None,
            timeout: None,
            fail_fast: false,
            no_capture: false,
            ignored: false,
            include_ignored: false,
            accept: false,
            seed: None,
            compact: false,
            json: false,
            retries: 0,
            group_limit: None,
        }
    }

    fn filter(&self) -> TestFilter {
        TestFilter {
            patterns: self.filters.clone(),
            exact: self.exact,
            ignored: self.ignored,
            include_ignored: self.include_ignored,
        }
    }
}

enum ParsedArgs {
    Help,
    Version,
    Cli(Cli),
}

fn parse_args<I>(args: I) -> Result<ParsedArgs, String>
where
    I: IntoIterator<Item = String>,
{
    let mut args: Vec<String> = args.into_iter().collect();
    if args.first().map(String::as_str) == Some("maxwell") {
        args.remove(0);
    }
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return Ok(ParsedArgs::Help);
    }
    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        return Ok(ParsedArgs::Version);
    }

    let mut command = Command::Run;
    if let Some(first) = args.first().map(String::as_str) {
        match first {
            "run" => {
                args.remove(0);
            }
            "list" => {
                command = Command::List;
                args.remove(0);
            }
            _ => {}
        }
    }

    let mut cli = Cli::new(command);
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].clone();
        index += 1;
        if arg == "--" {
            cli.filters.extend(args[index..].iter().cloned());
            break;
        }
        match arg.as_str() {
            "--exact" => cli.exact = true,
            "--fail-fast" => cli.fail_fast = true,
            "--no-capture" | "--nocapture" => cli.no_capture = true,
            "--ignored" => cli.ignored = true,
            "--include-ignored" => cli.include_ignored = true,
            "--accept" => cli.accept = true,
            "--compact" | "--hide-successes" => cli.compact = true,
            "--json" => cli.json = true,
            "-p" | "--package" => {
                let value = next_value(&args, &mut index, &arg)?;
                cli.packages.push(value);
            }
            "-E" => {
                let value = next_value(&args, &mut index, &arg)?;
                cli.filters.push(value);
            }
            "--test-threads" => {
                let value = next_value(&args, &mut index, &arg)?;
                cli.test_threads = Some(parse_positive_usize(&value, "--test-threads")?);
            }
            "--timeout" => {
                let value = next_value(&args, &mut index, &arg)?;
                cli.timeout = Some(parse_timeout(&value)?);
            }
            "--seed" => {
                let value = next_value(&args, &mut index, &arg)?;
                cli.seed = Some(parse_u64(&value, "--seed")?);
            }
            "--retries" => {
                let value = next_value(&args, &mut index, &arg)?;
                cli.retries = parse_u32(&value, "--retries")?;
            }
            "--group-limit" => {
                let value = next_value(&args, &mut index, &arg)?;
                cli.group_limit = Some(parse_positive_usize(&value, "--group-limit")?);
            }
            _ => {
                if let Some(value) = arg.strip_prefix("--package=") {
                    cli.packages.push(value.to_string());
                } else if let Some(value) = arg.strip_prefix("--test-threads=") {
                    cli.test_threads = Some(parse_positive_usize(value, "--test-threads")?);
                } else if let Some(value) = arg.strip_prefix("--timeout=") {
                    cli.timeout = Some(parse_timeout(value)?);
                } else if let Some(value) = arg.strip_prefix("--seed=") {
                    cli.seed = Some(parse_u64(value, "--seed")?);
                } else if let Some(value) = arg.strip_prefix("--retries=") {
                    cli.retries = parse_u32(value, "--retries")?;
                } else if let Some(value) = arg.strip_prefix("--group-limit=") {
                    cli.group_limit = Some(parse_positive_usize(value, "--group-limit")?);
                } else if let Some(value) = arg.strip_prefix("-E") {
                    if value.is_empty() {
                        return Err("option `-E` requires a value".to_string());
                    }
                    cli.filters.push(value.to_string());
                } else if !arg.starts_with("--") && arg.starts_with("-p") && arg.len() > 2 {
                    cli.packages.push(arg[2..].to_string());
                } else if arg.starts_with('-') {
                    return Err(format!("unknown option `{arg}`"));
                } else {
                    cli.filters.push(arg);
                }
            }
        }
    }
    Ok(ParsedArgs::Cli(cli))
}

fn next_value(args: &[String], index: &mut usize, option: &str) -> Result<String, String> {
    if *index >= args.len() {
        return Err(format!("option `{option}` requires a value"));
    }
    let value = args[*index].clone();
    *index += 1;
    Ok(value)
}

fn parse_positive_usize(value: &str, option: &str) -> Result<usize, String> {
    let parsed: usize = value
        .parse()
        .map_err(|_| format!("invalid value `{value}` for `{option}`"))?;
    if parsed == 0 {
        return Err(format!("`{option}` must be at least 1"));
    }
    Ok(parsed)
}

fn parse_timeout(value: &str) -> Result<Duration, String> {
    let seconds: f64 = value
        .parse()
        .map_err(|_| format!("invalid value `{value}` for `--timeout`"))?;
    if !seconds.is_finite() || seconds < 0.0 {
        return Err(format!("invalid value `{value}` for `--timeout`"));
    }
    Ok(Duration::from_secs_f64(seconds))
}

fn parse_u64(value: &str, option: &str) -> Result<u64, String> {
    value
        .parse()
        .map_err(|_| format!("invalid value `{value}` for `{option}`"))
}

fn parse_u32(value: &str, option: &str) -> Result<u32, String> {
    value
        .parse()
        .map_err(|_| format!("invalid value `{value}` for `{option}`"))
}

fn real_main() -> Result<i32, String> {
    match parse_args(std::env::args().skip(1))? {
        ParsedArgs::Help => {
            print!("{HELP}");
            Ok(0)
        }
        ParsedArgs::Version => {
            println!("cargo-maxwell {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        ParsedArgs::Cli(cli) => match cli.command {
            Command::Run => execute_run(&cli),
            Command::List => execute_list(&cli),
        },
    }
}

fn cargo_invocation(cli: &Cli) -> CargoInvocation {
    let mut invocation = CargoInvocation::default_test();
    for package in &cli.packages {
        invocation.args.push("-p".to_string());
        invocation.args.push(package.clone());
    }
    invocation
}

fn execute_run(cli: &Cli) -> Result<i32, String> {
    let suites = discover_suites(&cargo_invocation(cli)).map_err(|error| error.to_string())?;
    let options = RunOptions {
        workers: cli.test_threads.unwrap_or_else(default_workers),
        timeout: cli.timeout,
        fail_fast: cli.fail_fast,
        no_capture: cli.no_capture,
        filter: cli.filter(),
        accept: cli.accept,
        seed: cli.seed,
        retries: cli.retries,
        group_limit: cli.group_limit.unwrap_or(1),
    };
    let outcome = run_suites(&suites, &options);
    if cli.json {
        print_run_json(&outcome);
    } else {
        render_report(&outcome, &options, cli.compact);
    }
    Ok(if outcome.success() { 0 } else { 1 })
}

fn execute_list(cli: &Cli) -> Result<i32, String> {
    let suites = discover_suites(&cargo_invocation(cli)).map_err(|error| error.to_string())?;
    let filter = cli.filter();
    let mut entries = Vec::new();
    for suite in &suites {
        for info in &suite.tests {
            if filter.includes(info) {
                entries.push((suite, info));
            }
        }
    }
    if cli.json {
        let tests: Vec<Value> = entries
            .iter()
            .map(|(suite, info)| {
                json!({
                    "binary": suite.binary.label(),
                    "package": &suite.binary.package,
                    "target": &suite.binary.target,
                    "native": suite.native,
                    "id": &info.id,
                    "name": &info.name,
                    "module": &info.module,
                    "file": &info.file,
                    "line": info.line,
                    "kind": &info.kind,
                    "tags": &info.tags,
                    "ignored": info.ignored,
                    "ignore_reason": &info.ignore_reason,
                    "group": &info.group,
                })
            })
            .collect();
        print_json(&json!({ "tests": tests }))?;
    } else if entries.is_empty() {
        eprintln!("maxwell: no tests found");
    } else {
        for (suite, info) in entries {
            println!("{}::{}", suite.binary.label(), info.id);
        }
    }
    Ok(0)
}

fn print_json(value: &Value) -> Result<(), String> {
    match serde_json::to_string_pretty(value) {
        Ok(text) => {
            println!("{text}");
            Ok(())
        }
        Err(error) => Err(format!("could not encode JSON output: {error}")),
    }
}

fn print_run_json(outcome: &RunOutcome) {
    let tests: Vec<Value> = outcome
        .results
        .iter()
        .map(|entry| {
            json!({
                "binary": entry.test.binary.label(),
                "package": &entry.test.binary.package,
                "target": &entry.test.binary.target,
                "executable": entry.test.binary.executable.display().to_string(),
                "native": entry.test.native,
                "id": &entry.test.info.id,
                "name": &entry.test.info.name,
                "module": &entry.test.info.module,
                "file": &entry.test.info.file,
                "line": entry.test.info.line,
                "kind": &entry.test.info.kind,
                "tags": &entry.test.info.tags,
                "group": &entry.test.info.group,
                "status": entry.status,
                "message": &entry.message,
                "stdout": &entry.stdout,
                "stderr": &entry.stderr,
                "duration_ms": entry.duration_ms,
                "attempts": entry.attempts,
                "flaky": entry.flaky,
            })
        })
        .collect();
    let value = json!({
        "success": outcome.success(),
        "summary": {
            "passed": outcome.passed(),
            "failed": outcome.failed(),
            "skipped": outcome.skipped(),
            "flaky": outcome.flaky(),
            "cancelled": outcome.cancelled,
            "total": outcome.total(),
            "duration_ms": outcome.duration_ms,
        },
        "tests": tests,
    });
    match serde_json::to_string_pretty(&value) {
        Ok(text) => println!("{text}"),
        Err(error) => eprintln!("maxwell: could not encode JSON output: {error}"),
    }
}

struct Palette {
    enabled: bool,
}

impl Palette {
    fn detect() -> Self {
        Self {
            enabled: std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none(),
        }
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.enabled {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    fn bold(&self, text: &str) -> String {
        self.paint("1", text)
    }

    fn dim(&self, text: &str) -> String {
        self.paint("2", text)
    }

    fn red(&self, text: &str) -> String {
        self.paint("31", text)
    }

    fn green(&self, text: &str) -> String {
        self.paint("32", text)
    }

    fn yellow(&self, text: &str) -> String {
        self.paint("33", text)
    }
}

const REPORT_WIDTH: usize = 80;

struct TestLine {
    prefix: String,
    prefix_width: usize,
    timing: Option<String>,
}

fn render_report(outcome: &RunOutcome, options: &RunOptions, compact: bool) {
    let palette = Palette::detect();
    if outcome.results.is_empty() {
        println!("no tests to run");
        return;
    }

    let mut groups: BTreeMap<(String, String), Vec<&TestResultEntry>> = BTreeMap::new();
    for entry in &outcome.results {
        groups
            .entry((entry.test.binary.label(), entry.test.info.module.clone()))
            .or_default()
            .push(entry);
    }
    for tests in groups.values_mut() {
        tests.sort_by(|left, right| {
            left.test
                .info
                .name
                .cmp(&right.test.info.name)
                .then_with(|| left.test.info.id.cmp(&right.test.info.id))
        });
    }

    let mut rendered: Vec<(String, String, Vec<TestLine>)> = Vec::new();
    for ((binary, module), tests) in &groups {
        let all_successful = tests
            .iter()
            .all(|entry| matches!(entry.status, Status::Passed | Status::Skipped));
        if compact && all_successful {
            continue;
        }
        let lines = tests
            .iter()
            .filter(|entry| !(compact && matches!(entry.status, Status::Passed | Status::Skipped)))
            .map(|entry| prepare_test_line(entry, &palette))
            .collect();
        rendered.push((binary.clone(), module.clone(), lines));
    }

    let column = alignment_column(
        rendered.iter().flat_map(|(_, _, lines)| lines.iter()),
        REPORT_WIDTH,
    );
    let mut current_binary: Option<&str> = None;
    for (binary, module, lines) in &rendered {
        if current_binary != Some(binary.as_str()) {
            if current_binary.is_some() {
                println!();
            }
            println!("{}", palette.bold(binary));
            current_binary = Some(binary.as_str());
        }
        let module_label = if module.is_empty() {
            "(root)"
        } else {
            module.as_str()
        };
        println!("  {}", palette.dim(module_label));
        for line in lines {
            println!("{}", render_test_line(line, column, REPORT_WIDTH));
        }
    }

    println!();
    let verdict = if outcome.success() {
        palette.green("ok")
    } else {
        palette.red("FAILED")
    };
    let mut counts = format!(
        "{} passed, {} failed, {} skipped",
        outcome.passed(),
        outcome.failed(),
        outcome.skipped()
    );
    if outcome.flaky() > 0 {
        counts.push_str(&format!(", {} flaky", outcome.flaky()));
    }
    if outcome.cancelled > 0 {
        counts.push_str(&format!(", {} cancelled", outcome.cancelled));
    }
    let total_duration_us = if outcome.duration_us > 0 {
        outcome.duration_us
    } else {
        outcome.duration_ms.saturating_mul(1000)
    };
    counts.push_str(&format!(
        " ({} total, {})",
        outcome.total(),
        format_duration_us(total_duration_us)
    ));
    println!("{}: {} - {}", palette.bold("Summary"), verdict, counts);

    let failures: Vec<&TestResultEntry> = outcome
        .results
        .iter()
        .filter(|entry| {
            matches!(
                entry.status,
                Status::Failed | Status::TimedOut | Status::Aborted
            )
        })
        .collect();
    if !failures.is_empty() {
        println!();
        println!("{}", palette.bold("Failures:"));
        for entry in failures {
            render_failure(entry, options, &palette);
        }
    }
}

fn prepare_test_line(entry: &TestResultEntry, palette: &Palette) -> TestLine {
    let name = if entry.test.info.name.is_empty() {
        &entry.test.info.id
    } else {
        &entry.test.info.name
    };
    let (prefix, timing) = match entry.status {
        Status::Passed => {
            let mut prefix = format!("    {} {}", palette.green("✓"), name);
            if entry.flaky {
                prefix.push_str(&format!(" (flaky, {} attempts)", entry.attempts));
            }
            (prefix, Some(entry_duration_us(entry)))
        }
        Status::Failed => (
            format!("    {} {}", palette.red("✗"), name),
            Some(entry_duration_us(entry)),
        ),
        Status::TimedOut => (
            format!("    {} {} [timed out]", palette.red("✗"), name),
            Some(entry_duration_us(entry)),
        ),
        Status::Aborted => (
            format!("    {} {} [aborted]", palette.red("✗"), name),
            Some(entry_duration_us(entry)),
        ),
        Status::Skipped => {
            if entry.message.is_empty() {
                (
                    format!("    {} {} (skipped)", palette.yellow("-"), name),
                    None,
                )
            } else {
                (
                    format!(
                        "    {} {} (skipped: {})",
                        palette.yellow("-"),
                        name,
                        entry.message
                    ),
                    None,
                )
            }
        }
    };
    let prefix_width = visible_width(&prefix);
    TestLine {
        prefix,
        prefix_width,
        timing: timing.map(format_duration_us),
    }
}

fn entry_duration_us(entry: &TestResultEntry) -> u64 {
    if entry.duration_us == 0 && entry.duration_ms > 0 {
        entry.duration_ms.saturating_mul(1000)
    } else {
        entry.duration_us
    }
}

fn alignment_column<'a>(
    lines: impl IntoIterator<Item = &'a TestLine>,
    max_width: usize,
) -> Option<usize> {
    let mut max_prefix = 0usize;
    let mut max_timing = 0usize;
    let mut any_fitting = false;
    for line in lines {
        let Some(timing) = &line.timing else {
            continue;
        };
        let timing_width = visible_width(timing);
        if line.prefix_width + 1 + timing_width <= max_width {
            max_prefix = max_prefix.max(line.prefix_width);
            max_timing = max_timing.max(timing_width);
            any_fitting = true;
        }
    }
    any_fitting.then(|| (max_prefix + 1).min(max_width.saturating_sub(max_timing)))
}

fn render_test_line(line: &TestLine, column: Option<usize>, max_width: usize) -> String {
    let Some(timing) = &line.timing else {
        return line.prefix.clone();
    };
    let timing_width = visible_width(timing);
    let fits = line.prefix_width + 1 + timing_width <= max_width;
    let spaces = match column {
        Some(column) if fits && line.prefix_width < column => column - line.prefix_width,
        _ => 1,
    };
    format!("{}{}{}", line.prefix, " ".repeat(spaces), timing)
}

fn visible_width(text: &str) -> usize {
    let mut width = 0usize;
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
        } else {
            width += 1;
        }
    }
    width
}

fn render_failure(entry: &TestResultEntry, options: &RunOptions, palette: &Palette) {
    println!();
    println!(
        "{} {} :: {}",
        palette.red("FAIL"),
        entry.test.binary.label(),
        entry.test.info.id
    );
    let message = entry.message.trim_end();
    if !message.is_empty() {
        println!("  message:");
        print_block(message, "    ");
    }
    let stdout = entry.stdout.trim_end();
    let stderr = entry.stderr.trim_end();
    let combined = combine_streams(stdout, stderr);
    let covered_by_message = !message.is_empty() && combined == message;
    if !stdout.is_empty() && !covered_by_message {
        println!("  stdout:");
        print_block(stdout, "    ");
    }
    let stderr_is_message = !message.is_empty() && stderr == message;
    if !stderr.is_empty() && !covered_by_message && !stderr_is_message {
        println!("  stderr:");
        print_block(stderr, "    ");
    }
    if message.is_empty() && stdout.is_empty() && stderr.is_empty() {
        println!("  (no captured output)");
    }
    println!("  repro: {}", palette.dim(&repro_command(entry, options)));
}

fn combine_streams(stdout: &str, stderr: &str) -> String {
    match (stdout.is_empty(), stderr.is_empty()) {
        (true, _) => stderr.to_string(),
        (_, true) => stdout.to_string(),
        (false, false) => format!("{stdout}\n{stderr}"),
    }
}

fn print_block(text: &str, prefix: &str) {
    for line in text.lines() {
        println!("{prefix}{line}");
    }
}

fn repro_command(entry: &TestResultEntry, options: &RunOptions) -> String {
    let mut parts = Vec::new();
    if let Some(seed) = options.seed {
        parts.push(format!("MAXWELL_SEED={seed}"));
    }
    if options.accept {
        parts.push("MAXWELL_GOLDEN_ACCEPT=1".to_string());
    }
    parts.push(shell_quote(&entry.test.binary.executable.to_string_lossy()));
    if entry.test.native {
        parts.push("--maxwell-run".to_string());
        parts.push(shell_quote(&entry.test.info.id));
        parts.push("--report".to_string());
        let report_path = std::env::temp_dir().join("maxwell-report.json");
        parts.push(shell_quote(&report_path.to_string_lossy()));
    } else {
        parts.push("--exact".to_string());
        parts.push(shell_quote(&entry.test.info.id));
        parts.push("--nocapture".to_string());
        if entry.test.info.ignored {
            parts.push("--include-ignored".to_string());
        }
    }
    parts.join(" ")
}

fn shell_quote(text: &str) -> String {
    let safe = !text.is_empty()
        && text
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_./:@%+=,".contains(character));
    if safe {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

fn format_duration_us(duration_us: u64) -> String {
    if duration_us >= 1_000_000 {
        format!("{:.2}s", duration_us as f64 / 1_000_000.0)
    } else if duration_us >= 1_000 {
        format!("{}ms", duration_us / 1_000)
    } else if duration_us > 0 {
        format!("{duration_us}µs")
    } else {
        "0ms".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_cargo_subcommand_argument_and_defaults_to_run() {
        let parsed = parse_args(["maxwell".to_string(), "some_filter".to_string()])
            .expect("arguments should parse");
        match parsed {
            ParsedArgs::Cli(cli) => {
                assert_eq!(cli.command, Command::Run);
                assert_eq!(cli.filters, vec!["some_filter"]);
            }
            _ => panic!("expected CLI arguments"),
        }
    }

    #[test]
    fn parses_list_aliases_and_flags() {
        let parsed = parse_args(
            [
                "list",
                "-p",
                "demo",
                "--test-threads=2",
                "--timeout",
                "0.5",
                "--hide-successes",
                "--exact",
                "alpha",
            ]
            .map(String::from),
        )
        .expect("arguments should parse");
        match parsed {
            ParsedArgs::Cli(cli) => {
                assert_eq!(cli.command, Command::List);
                assert_eq!(cli.packages, vec!["demo"]);
                assert_eq!(cli.test_threads, Some(2));
                assert_eq!(cli.timeout, Some(Duration::from_millis(500)));
                assert!(cli.compact);
                assert!(cli.exact);
                assert_eq!(cli.filters, vec!["alpha"]);
            }
            _ => panic!("expected CLI arguments"),
        }
    }

    fn entry(name: &str, status: Status, duration_us: u64, message: &str) -> TestResultEntry {
        let binary = maxwell_runner::TestBinary {
            package: Some("demo".to_string()),
            target: "fixture".to_string(),
            executable: std::path::PathBuf::from("/tmp/fixture"),
            kind: vec!["test".to_string()],
            manifest_dir: None,
        };
        TestResultEntry {
            test: maxwell_runner::TestCase {
                binary,
                native: true,
                info: maxwell_core::TestInfo::new(format!("m::{name}"), name, "m"),
            },
            status,
            message: message.to_string(),
            stdout: String::new(),
            stderr: String::new(),
            duration_ms: duration_us / 1000,
            duration_us,
            attempts: 1,
            flaky: false,
        }
    }

    #[test]
    fn formats_sub_millisecond_durations_in_microseconds() {
        assert_eq!(format_duration_us(0), "0ms");
        assert_eq!(format_duration_us(1), "1µs");
        assert_eq!(format_duration_us(999), "999µs");
        assert_eq!(format_duration_us(1_000), "1ms");
        assert_eq!(format_duration_us(2_500), "2ms");
        assert_eq!(format_duration_us(1_250_000), "1.25s");
    }

    #[test]
    fn aligns_timings_within_eighty_columns_and_leaves_overflow_unaligned() {
        let palette = Palette { enabled: false };
        let long_name =
            "an_extremely_long_test_name_that_would_push_the_timing_past_eighty_columns";
        let entries = vec![
            entry("a", Status::Passed, 2_500, ""),
            entry("bb", Status::Passed, 350, ""),
            entry(
                "skipped_with_a_much_longer_name_than_the_timed_tests",
                Status::Skipped,
                0,
                "pending",
            ),
            entry(long_name, Status::Passed, 1_000, ""),
        ];
        let lines: Vec<TestLine> = entries
            .iter()
            .map(|entry| prepare_test_line(entry, &palette))
            .collect();
        let column = alignment_column(lines.iter(), REPORT_WIDTH);
        let rendered: Vec<String> = lines
            .iter()
            .map(|line| render_test_line(line, column, REPORT_WIDTH))
            .collect();

        assert_eq!(rendered[0], "    ✓ a  2ms");
        assert_eq!(rendered[1], "    ✓ bb 350µs");
        assert_eq!(
            rendered[2],
            "    - skipped_with_a_much_longer_name_than_the_timed_tests (skipped: pending)"
        );
        assert_eq!(rendered[3], format!("    ✓ {long_name} 1ms"));
        for line in &rendered[..3] {
            assert!(visible_width(line) <= REPORT_WIDTH, "{line}");
        }
    }
}
