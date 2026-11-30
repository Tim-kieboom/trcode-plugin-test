//! Reads what `go test -json` prints while it runs (on its standard output), one JSON object
//! for each line, and says how each test ended, as it comes:
//!
//! ```text
//! {"Action":"run","Package":"fx","Test":"TestAdd"}
//! {"Action":"output","Package":"fx","Test":"TestAdd","Output":"=== RUN   TestAdd\n"}
//! {"Action":"pass","Package":"fx","Test":"TestAdd","Elapsed":0}
//! {"Action":"fail","Package":"fx","Elapsed":0.003}
//! ```
//!
//! The format is documented (`go doc test2json`). A test with `/` in its name is a subtest: it
//! does not get a row of its own, what it wrote is part of the message of the test it is in. A
//! line that is not an event is what `go` itself printed (when it did not get as far as running
//! tests) and is kept as the end of the output, to say what went wrong. A package that did not
//! build says so with `FailedBuild`, and what the compiler wrote is its output.

use std::collections::HashMap;

use serde::Deserialize;
use trcode_test_protocol::Status;

/// The most characters of what one failed test wrote that are kept.
const MOST_MESSAGE: usize = 4_000;

/// The most characters kept of what did not build or was not an event.
const MOST_ERROR: usize = 6_000;

/// One line of the output.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Event {
    action: String,
    #[serde(default)]
    package: String,
    #[serde(default)]
    test: String,
    #[serde(default)]
    output: String,
    #[serde(default)]
    elapsed: f64,
    #[serde(default)]
    failed_build: String,
    /// The package a `build-output` event is about, as the build names it (a test binary is
    /// `example.com/fx [example.com/fx.test]`).
    #[serde(default)]
    import_path: String,
}

/// How one test ended.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Outcome {
    pub package: String,
    pub name: String,
    pub status: Status,
    pub duration_ms: u64,
    /// What a failed test wrote (and what its subtests did).
    pub message: String,
}

/// What reading the output gives.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Step {
    Started { package: String, name: String },
    Ended(Outcome),
}

#[derive(Debug, Default)]
pub(crate) struct RunParser {
    /// The start of a line whose end has not come yet.
    line: String,
    /// What the tests that have not ended wrote, by package and the name of the test they are
    /// in (a subtest is in the one it belongs to).
    written: HashMap<(String, String), String>,
    /// What each package wrote that is not of a test (a package that does not build wrote what
    /// the compiler said).
    package_output: HashMap<String, String>,
    /// What was printed that is no event.
    other: String,
    /// The packages that did not build.
    not_built: Vec<String>,
}

impl RunParser {
    /// Reads the next piece of the output; what happened in it.
    pub(crate) fn feed(&mut self, piece: &str) -> Vec<Step> {
        self.line.push_str(piece);
        let mut steps = Vec::new();
        while let Some(end) = self.line.find('\n') {
            let line: String = self.line.drain(..=end).collect();
            self.read(line.trim_end(), &mut steps);
        }
        steps
    }

    /// The end of the output: what was left unfinished.
    pub(crate) fn finish(&mut self) -> Vec<Step> {
        let mut steps = Vec::new();
        let rest = std::mem::take(&mut self.line);
        self.read(rest.trim_end(), &mut steps);
        steps
    }

    /// What the packages that did not build wrote, for the user; empty when all built.
    pub(crate) fn build_errors(&self) -> String {
        let mut text = String::new();
        for package in &self.not_built {
            if let Some(written) = self.package_output.get(package) {
                text.push_str(written);
            }
        }
        text.trim().to_owned()
    }

    /// What was printed that is not an event, which says why `go` did not get to the tests.
    pub(crate) fn other_output(&self) -> &str {
        self.other.trim()
    }

    /// How many packages did not build.
    pub(crate) fn packages_not_built(&self) -> usize {
        self.not_built.len()
    }

    fn read(&mut self, line: &str, steps: &mut Vec<Step>) {
        if line.is_empty() {
            return;
        }
        let Ok(event) = serde_json::from_str::<Event>(line) else {
            keep_end(&mut self.other, line, MOST_ERROR);
            return;
        };
        let top = event.test.split('/').next().unwrap_or_default().to_owned();
        match event.action.as_str() {
            "run" if !event.test.is_empty() && top == event.test => {
                steps.push(Step::Started {
                    package: event.package,
                    name: event.test,
                });
            }
            // What the compiler said about a package that does not build.
            "build-output" => {
                let kept = self.package_output.entry(event.import_path).or_default();
                if kept.len() < MOST_ERROR {
                    kept.push_str(&event.output);
                }
            }
            "output" if event.test.is_empty() => {
                let kept = self.package_output.entry(event.package).or_default();
                if kept.len() < MOST_ERROR {
                    kept.push_str(&event.output);
                }
            }
            "output" => {
                let kept = self.written.entry((event.package, top)).or_default();
                if kept.len() < MOST_MESSAGE {
                    kept.push_str(&event.output);
                }
            }
            "fail" if event.test.is_empty() => {
                // Older versions of go say it in the output only.
                let said = self
                    .package_output
                    .get(&event.package)
                    .is_some_and(|written| {
                        written.contains("[build failed]") || written.contains("[setup failed]")
                    });
                let built = event.failed_build.is_empty();
                if !built || said {
                    // What the compiler wrote is under the name the build gave the package.
                    let key = match built {
                        true => event.package,
                        false => event.failed_build,
                    };
                    if !self.not_built.contains(&key) {
                        self.not_built.push(key);
                    }
                }
            }
            "pass" | "skip" if event.test.is_empty() => {}
            action @ ("pass" | "fail" | "skip") if top == event.test => {
                let written = self
                    .written
                    .remove(&(event.package.clone(), top))
                    .unwrap_or_default();
                let status = match action {
                    "pass" => Status::Passed,
                    "fail" => Status::Failed,
                    _ => Status::Skipped,
                };
                let message = match status {
                    Status::Failed => message_of(&written),
                    _ => String::new(),
                };
                steps.push(Step::Ended(Outcome {
                    package: event.package,
                    name: event.test,
                    status,
                    duration_ms: (event.elapsed * 1000.0).round().max(0.0) as u64,
                    message,
                }));
            }
            _ => {}
        }
    }
}

/// What a failed test wrote, without the lines `go test -v` adds to every test (`=== RUN`,
/// `--- PASS` of a subtest...), which say nothing about why it failed.
fn message_of(written: &str) -> String {
    let lines: Vec<&str> = written
        .lines()
        .filter(|line| {
            let line = line.trim_start();
            !(line.starts_with("=== ")
                || line.starts_with("--- PASS")
                || line.starts_with("--- SKIP")
                || line == "PASS"
                || line == "FAIL")
        })
        .collect();
    lines.join("\n").trim().to_owned()
}

/// Adds `text` and keeps the last `most` characters.
fn keep_end(kept: &mut String, text: &str, most: usize) {
    kept.push_str(text);
    if !text.ends_with('\n') {
        kept.push('\n');
    }
    let extra = kept.chars().count().saturating_sub(most);
    if extra > 0 {
        let at = kept
            .char_indices()
            .nth(extra)
            .map_or(kept.len(), |(at, _)| at);
        kept.drain(..at);
    }
}

/// The first `most` characters of `text`, and a note when it was longer.
pub(crate) fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        None => text.to_owned(),
        Some((at, _)) => format!("{}...", &text[..at]),
    }
}
