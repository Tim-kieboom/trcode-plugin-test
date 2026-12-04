//! What `pytest -v` prints, read line by line as it comes (see `tests/fixtures/run.txt`):
//!
//! ```text
//! tests/test_a.py::test_add PASSED                                         [ 10%]
//! tests/test_a.py::test_two FAILED                                         [ 20%]
//! tests/test_a.py::test_three SKIPPED (not now)                            [ 30%]
//! ==================================== ERRORS ====================================
//! ______________________ ERROR collecting tests/test_bad.py ______________________
//! ...
//! _____________________ ERROR at setup of test_four ______________________________
//! =================================== FAILURES ===================================
//! ________________________________ test_two ________________________________
//! tests/test_a.py:10: in test_two
//!     assert add(1, 2) == 4
//! E   assert 3 == 4
//! =========================== short test summary info ============================
//! ```
//!
//! The line of a test that passed or was skipped tells how it ended, and is told at once. A test
//! that failed has its message further down: it is told when the block of its message ends, which
//! is the block that is its turn (the blocks come in the order the tests failed). Telling each one
//! as its block ends, and not all of them when the run is over, keeps the work of a run with many
//! failures in the messages that carry the output, which the editor pays for by their size.

use trcode_test_protocol::{Location, Status};

/// The arguments that make pytest run the tests: a line for each, the short form of a traceback,
/// no cache folder in the project, no colors, and the files that cannot be imported do not stop
/// the others.
pub(crate) const RUN_ARGS: [&str; 7] = [
    "-m",
    "pytest",
    "-v",
    "--tb=short",
    "-p",
    "no:cacheprovider",
    "--color=no",
];

/// More arguments of a run, after `RUN_ARGS`.
pub(crate) const RUN_MORE: [&str; 1] = ["--continue-on-collection-errors"];

/// How a test ended, as pytest wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Outcome {
    /// The node id.
    pub id: String,
    pub status: Status,
    pub message: String,
    pub location: Option<Location>,
}

/// What a run says: a test started and ended (a failure is told when its message is there).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    Started { id: String },
    Ended(Outcome),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    /// The lines of the tests, which is where the results are.
    Results,
    Failures,
    Errors,
    /// What is of no use here: the summary at the end, warnings.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A test that failed in its body.
    Failure,
    /// A fixture of a test that broke, before or after it.
    TestError,
    /// A file that could not be imported.
    Collection,
}

/// What pytest wrote under a heading of the `FAILURES` or `ERRORS` section.
#[derive(Debug)]
struct Block {
    kind: Kind,
    text: String,
}

/// A test that ended badly, until the run is over and its message is there.
#[derive(Debug)]
struct Bad {
    id: String,
    /// Pytest said `ERROR` (a fixture broke) and not `FAILED`.
    error: bool,
}

#[derive(Debug, Default)]
pub(crate) struct RunParser {
    partial: String,
    section: Option<Section>,
    block: Option<Block>,
    /// The tests that ended badly and wait for their block, in the order of their lines.
    bad: Vec<Bad>,
    collection_errors: Vec<String>,
    /// The tests told so far.
    results: usize,
    /// What was written before the first section, for a run that does not get to run.
    other: String,
}

impl RunParser {
    /// More of what pytest wrote; the steps of the lines that are complete.
    pub(crate) fn feed(&mut self, text: &str) -> Vec<Step> {
        self.partial.push_str(text);
        let mut steps = Vec::new();
        while let Some(end) = self.partial.find('\n') {
            let line: String = self.partial.drain(..=end).collect();
            self.line(line.trim_end_matches(['\n', '\r']), &mut steps);
        }
        steps
    }

    /// The run is over: what is left of the output. A test that ended badly and never got its
    /// block (pytest was cut off) is told with no message, the first few of them: telling them
    /// all would be the work of the last message alone.
    pub(crate) fn finish(&mut self) -> Vec<Step> {
        let mut steps = Vec::new();
        let rest = std::mem::take(&mut self.partial);
        if !rest.is_empty() {
            self.line(rest.trim_end_matches(['\n', '\r']), &mut steps);
        }
        self.close_block(&mut steps);
        for bad in std::mem::take(&mut self.bad).into_iter().take(MAX_LATE) {
            self.tell_bad(bad.id, String::new(), &mut steps);
        }
        steps
    }

    /// How many tests were told, once the run is over.
    pub(crate) fn results(&self) -> usize {
        self.results
    }

    /// What pytest said of the files it could not import, for the user.
    pub(crate) fn collection_errors(&self) -> String {
        self.collection_errors.join("\n\n")
    }

    /// What pytest wrote outside the results and the sections, such as why it did not start.
    pub(crate) fn other_output(&self) -> &str {
        self.other.trim()
    }

    fn line(&mut self, line: &str, steps: &mut Vec<Step>) {
        if let Some(name) = section_heading(line) {
            self.close_block(steps);
            self.section = Some(match name {
                name if name.contains("test session starts") => Section::Results,
                "FAILURES" => Section::Failures,
                "ERRORS" => Section::Errors,
                _ => Section::Other,
            });
            return;
        }
        match self.section {
            Some(Section::Failures | Section::Errors) => self.in_section(line, steps),
            Some(Section::Results) => self.result(line, steps),
            Some(Section::Other) => {}
            // Before the session started: usually nothing; what is said there is why nothing ran.
            None => {
                self.other.push_str(line);
                self.other.push('\n');
            }
        }
    }

    /// A line of the `FAILURES` or `ERRORS` section: a heading starts a block, the rest is in it.
    fn in_section(&mut self, line: &str, steps: &mut Vec<Step>) {
        if let Some(kind) = block_heading(line) {
            self.close_block(steps);
            self.block = Some(Block {
                kind,
                text: String::new(),
            });
        } else if let Some(block) = &mut self.block {
            block.text.push_str(line);
            block.text.push('\n');
        }
    }

    /// A block ended: its message goes to the test that is its turn, which is told now.
    fn close_block(&mut self, steps: &mut Vec<Step>) {
        let Some(block) = self.block.take() else {
            return;
        };
        let text = cut(block.text.trim_end(), MESSAGE);
        let error = match block.kind {
            Kind::Failure => false,
            Kind::TestError => true,
            Kind::Collection => {
                self.collection_errors.push(text);
                return;
            }
        };
        // The first test of the same kind that waits (the blocks come in the order of the tests).
        if let Some(at) = self.bad.iter().position(|bad| bad.error == error) {
            let bad = self.bad.remove(at);
            self.tell_bad(bad.id, text, steps);
        }
    }

    /// A test that failed, told with its message and the place the message names.
    fn tell_bad(&mut self, id: String, message: String, steps: &mut Vec<Step>) {
        let location = location_in(&message);
        self.results += 1;
        steps.push(Step::Started { id: id.clone() });
        steps.push(Step::Ended(Outcome {
            id,
            status: Status::Failed,
            message,
            location,
        }));
    }

    /// A line of the results: `id STATUS [ pct]`. A test that passed or was skipped is told at
    /// once; one that did not is kept until its message comes.
    fn result(&mut self, line: &str, steps: &mut Vec<Step>) {
        let Some((id, word, rest)) = result_line(line) else {
            return;
        };
        let (status, bad) = match word {
            "PASSED" | "XPASS" => (Status::Passed, None),
            "SKIPPED" | "XFAIL" => (Status::Skipped, None),
            "FAILED" => (Status::Failed, Some(false)),
            _ => (Status::Failed, Some(true)),
        };
        if let Some(error) = bad {
            // A fixture that breaks after the test passed gives a second line for the same
            // test: the later one is the one that is told.
            self.bad.retain(|earlier| earlier.id != id);
            self.bad.push(Bad {
                id: id.to_owned(),
                error,
            });
            return;
        }
        self.results += 1;
        let message = skip_reason(rest);
        steps.push(Step::Started { id: id.to_owned() });
        steps.push(Step::Ended(Outcome {
            id: id.to_owned(),
            status,
            message,
            location: None,
        }));
    }
}

/// The most of a message that is kept.
const MESSAGE: usize = 6_000;

/// The most tests that are told with no message when the run is over (see `finish`).
const MAX_LATE: usize = 25;

/// The name in a line of `=` such as `==== FAILURES ====`.
fn section_heading(line: &str) -> Option<&str> {
    let inner = line
        .strip_prefix("==")?
        .trim_start_matches('=')
        .trim_end_matches('=');
    line.ends_with("==").then_some(inner.trim())
}

/// What a line of `_` with a name in the middle is the heading of: `___ test_a ___` (a test that
/// failed), `___ ERROR at setup of test_a ___` (a fixture) or `___ ERROR collecting x.py ___`.
fn block_heading(line: &str) -> Option<Kind> {
    if !(line.starts_with("__") && line.ends_with("__")) {
        return None;
    }
    let name = line.trim_matches('_').trim();
    if name.is_empty() {
        return None;
    }
    Some(if name.starts_with("ERROR collecting ") {
        Kind::Collection
    } else if name.starts_with("ERROR at ") {
        Kind::TestError
    } else {
        Kind::Failure
    })
}

/// The node id, the word and what follows it in a line such as
/// `tests/test_a.py::test_one[1-2] PASSED   [ 10%]`.
fn result_line(line: &str) -> Option<(&str, &str, &str)> {
    const WORDS: [&str; 6] = ["PASSED", "FAILED", "SKIPPED", "ERROR", "XFAIL", "XPASS"];
    if !line.contains("::") {
        return None;
    }
    for word in WORDS {
        let marker = format!(" {word}");
        let mut from = 0;
        while let Some(at) = line[from..].find(&marker) {
            let start = from + at;
            let after = &line[start + marker.len()..];
            // The word ends there, and the id before it has the shape of one.
            if after.is_empty() || after.starts_with([' ', '\t']) {
                let id = &line[..start];
                if super::list::node(id).is_some() {
                    return Some((id, word, after.trim()));
                }
            }
            from = start + 1;
        }
    }
    None
}

/// The reason of a skipped test: what is in parentheses before the percentage.
fn skip_reason(rest: &str) -> String {
    let rest = rest.trim();
    let Some(open) = rest.strip_prefix('(') else {
        return String::new();
    };
    let close = open.rfind(')').unwrap_or(open.len());
    open[..close].to_owned()
}

/// The place in the project that a message names: the last frame of the traceback that is a file
/// of the project (`tests/test_a.py:10: in test_two`, with a path from the root; a file of the
/// libraries has a whole path).
fn location_in(message: &str) -> Option<Location> {
    let mut found = None;
    for line in message.lines() {
        let Some((file, rest)) = line.split_once(':') else {
            continue;
        };
        let Some((number, tail)) = rest.split_once(':') else {
            continue;
        };
        let Ok(line_number) = number.parse::<u32>() else {
            continue;
        };
        let file = file.replace('\\', "/");
        let absolute = file.starts_with('/') || file.as_bytes().get(1) == Some(&b':');
        let outside = file.split('/').any(|part| part == "..");
        if file.is_empty()
            || file.contains(' ')
            || absolute
            || outside
            || !(tail.starts_with(" in ") || tail.starts_with(' ') || tail.is_empty())
        {
            continue;
        }
        found = Some(Location {
            path: file,
            line: line_number,
            column: 0,
        });
    }
    found
}

/// The first `most` characters of `text`, with a note when it was cut.
pub(crate) fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        None => text.to_owned(),
        Some((at, _)) => format!("{}\n[cut]", &text[..at]),
    }
}

#[cfg(test)]
pub(crate) fn location_in_for_tests(message: &str) -> Option<Location> {
    location_in(message)
}
