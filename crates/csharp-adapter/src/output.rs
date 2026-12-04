//! What `dotnet test --logger "console;verbosity=normal"` prints (see `tests/fixtures/run.txt`),
//! read line by line as it comes:
//!
//! ```text
//! [xUnit.net 00:00:00.11]     Fx.Tests.CalcTests.Add_fails [FAIL]      <- the framework's own lines: skipped
//!   Passed Fx.Tests.CalcTests.Add_works [< 1 ms]
//!   Failed Fx.Tests.CalcTests.Add_fails [4 ms]
//!   Error Message:
//!    Assert.Equal() Failure: Values differ
//!   Stack Trace:
//!      at Fx.Tests.CalcTests.Add_fails() in /p/CalcTests.cs:line 14
//!   Skipped Fx.Tests.CalcTests.Skipped_one [1 ms]
//!
//! Test Run Failed.
//! Total tests: 7
//! ```
//!
//! A test that passed or was skipped is told when its line comes. One that failed is told when its
//! block ends (the next result, or the summary), with the block as its message and the place its
//! stack trace names. The lines the build writes are kept apart: when no test ran, they say why.

use trcode_test_protocol::{Location, Status};

/// The arguments that run the tests: the result of each on a line, with the message of those that
/// failed.
pub(crate) const RUN_ARGS: [&str; 3] = ["test", "--logger", "console;verbosity=normal"];

/// How a test ended, as `dotnet test` wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Outcome {
    /// The name the test is listed with.
    pub id: String,
    pub status: Status,
    pub duration_ms: u64,
    pub message: String,
    pub location: Option<Location>,
}

/// What a run says: a test started and ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    Started { id: String },
    Ended(Outcome),
}

/// A test that failed, while its lines come.
#[derive(Debug)]
struct Block {
    id: String,
    duration_ms: u64,
    text: String,
}

/// The most of a message that is kept.
const MESSAGE: usize = 6_000;

/// The most of what the build wrote that is kept.
const OTHER: usize = 16 * 1024;

#[derive(Debug, Default)]
pub(crate) struct RunParser {
    root: String,
    partial: String,
    block: Option<Block>,
    /// The tests told so far.
    results: usize,
    /// What was written that is not a result: the build, mostly.
    other: String,
}

impl RunParser {
    /// `root` is the whole path of the project's folder, for the places of failures.
    pub(crate) fn new(root: &str) -> Self {
        Self {
            root: root.to_owned(),
            ..Self::default()
        }
    }

    /// More of what dotnet wrote; the steps of the lines that are complete.
    pub(crate) fn feed(&mut self, text: &str) -> Vec<Step> {
        self.partial.push_str(text);
        let mut steps = Vec::new();
        while let Some(end) = self.partial.find('\n') {
            let line: String = self.partial.drain(..=end).collect();
            self.line(line.trim_end_matches(['\n', '\r']), &mut steps);
        }
        steps
    }

    /// The run is over: what is left of the output.
    pub(crate) fn finish(&mut self) -> Vec<Step> {
        let mut steps = Vec::new();
        let rest = std::mem::take(&mut self.partial);
        if !rest.is_empty() {
            self.line(rest.trim_end_matches(['\n', '\r']), &mut steps);
        }
        self.close_block(&mut steps);
        steps
    }

    /// How many tests were told.
    pub(crate) fn results(&self) -> usize {
        self.results
    }

    /// The lines of the build that say what is wrong (`file(1,2): error CS0029: ...`).
    pub(crate) fn build_errors(&self) -> String {
        let mut seen: Vec<&str> = Vec::new();
        for line in self.other.lines().map(str::trim) {
            if line.contains(": error ") && !seen.contains(&line) {
                seen.push(line);
            }
        }
        seen.join("\n")
    }

    /// Everything that was not a result.
    pub(crate) fn other_output(&self) -> &str {
        self.other.trim()
    }

    fn line(&mut self, line: &str, steps: &mut Vec<Step>) {
        // The framework writes the failures again as it goes, for the console of whoever runs it.
        if line.starts_with("[xUnit.net")
            || line.starts_with("[NUnit")
            || line.starts_with("[MSTest")
        {
            return;
        }
        if let Some((word, id, duration_ms)) = result_line(line) {
            self.close_block(steps);
            match word {
                "Failed" => {
                    self.block = Some(Block {
                        id: id.to_owned(),
                        duration_ms,
                        text: String::new(),
                    });
                }
                _ => {
                    let status = match word {
                        "Passed" => Status::Passed,
                        _ => Status::Skipped,
                    };
                    self.results += 1;
                    steps.push(Step::Started { id: id.to_owned() });
                    steps.push(Step::Ended(Outcome {
                        id: id.to_owned(),
                        status,
                        duration_ms,
                        message: String::new(),
                        location: None,
                    }));
                }
            }
            return;
        }
        if let Some(block) = &mut self.block {
            // The summary at the end of the run is not part of the last failure.
            if line.starts_with("Test Run ") || line.starts_with("Total tests:") {
                self.close_block(steps);
                return;
            }
            block.text.push_str(line);
            block.text.push('\n');
            return;
        }
        if self.other.len() < OTHER {
            self.other.push_str(line);
            self.other.push('\n');
        }
    }

    /// A test that failed has all its lines: it is told.
    fn close_block(&mut self, steps: &mut Vec<Step>) {
        let Some(block) = self.block.take() else {
            return;
        };
        let text = block.text.trim_end();
        let location = crate::locate::failure_location(text, &self.root);
        self.results += 1;
        steps.push(Step::Started {
            id: block.id.clone(),
        });
        steps.push(Step::Ended(Outcome {
            id: block.id,
            status: Status::Failed,
            duration_ms: block.duration_ms,
            message: cut(&without_label(text), MESSAGE),
            location,
        }));
    }
}

/// The message of a failure, without the heading `Error Message:` that every one of them has.
fn without_label(text: &str) -> String {
    let text = text.trim_start();
    text.strip_prefix("Error Message:")
        .unwrap_or(text)
        .trim_start_matches('\n')
        .to_owned()
}

/// The word, the name of the test and how long it took, of a line such as
/// `  Failed Fx.Tests.CalcTests.Add_fails [4 ms]`.
pub(crate) fn result_line(line: &str) -> Option<(&'static str, &str, u64)> {
    for word in ["Passed", "Failed", "Skipped"] {
        let Some(rest) = line
            .strip_prefix("  ")
            .and_then(|rest| rest.strip_prefix(word))
        else {
            continue;
        };
        let Some(rest) = rest.strip_prefix(' ') else {
            continue;
        };
        // The duration is the last `[...]`: a theory's arguments may have brackets of their own.
        let (name, duration) = match rest.rfind(" [") {
            Some(at) if rest.ends_with(']') => {
                (&rest[..at], duration_ms(&rest[at + 2..rest.len() - 1]))
            }
            _ => (rest, 0),
        };
        let name = name.trim();
        return (!name.is_empty()).then_some((word, name, duration));
    }
    None
}

/// `4 ms`, `< 1 ms`, `1.5 s`, `2 m` in milliseconds.
fn duration_ms(text: &str) -> u64 {
    // "< 1 ms" is too short to tell.
    if text.starts_with('<') {
        return 0;
    }
    let text = text.trim();
    let Some((number, unit)) = text.split_once(' ') else {
        return 0;
    };
    let Ok(number) = number.replace(',', ".").parse::<f64>() else {
        return 0;
    };
    let factor = match unit.trim() {
        "ms" => 1.0,
        "s" => 1_000.0,
        "m" | "min" => 60_000.0,
        "h" => 3_600_000.0,
        _ => return 0,
    };
    (number * factor) as u64
}

/// The first `most` characters of `text`, with a note when it was cut.
pub(crate) fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        None => text.to_owned(),
        Some((at, _)) => format!("{}\n[cut]", &text[..at]),
    }
}
