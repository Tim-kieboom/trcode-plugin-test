//! What `pytest --collect-only -q` prints: a node id for each test, then (with `-q`) an empty
//! line and a summary, and for a file that cannot be imported an `ERRORS` section.

use trcode_test_protocol::Table;

/// The arguments that make pytest list the tests: no cache folder is written in the project, and
/// no colors are in the text.
pub(crate) const LIST_ARGS: [&str; 7] = [
    "-m",
    "pytest",
    "--collect-only",
    "-q",
    "-p",
    "no:cacheprovider",
    "--color=no",
];

/// Reads the list as it comes, line by line.
#[derive(Debug, Default)]
pub(crate) struct Collector {
    partial: String,
    tests: Table,
}

impl Collector {
    pub(crate) fn feed(&mut self, text: &str) {
        self.partial.push_str(text);
        while let Some(end) = self.partial.find('\n') {
            let line: String = self.partial.drain(..=end).collect();
            self.line(line.trim_end_matches(['\n', '\r']));
        }
    }

    pub(crate) fn finish(mut self) -> Table {
        let rest = std::mem::take(&mut self.partial);
        self.line(rest.trim_end_matches(['\n', '\r']));
        self.tests
    }

    fn line(&mut self, line: &str) {
        let Some((file, name)) = node(line) else {
            return;
        };
        self.tests.push_parts(line, name, file);
    }
}

/// The file and the name of the test a line of the list says, if it says one. A node id is the
/// file, `::`, and the names that lead to the test (a class, the function, its parameters, which
/// can have spaces in them). Lines that are about something else do not have that shape.
pub(crate) fn node(line: &str) -> Option<(&str, &str)> {
    if line.is_empty()
        || line.starts_with([' ', '\t', '=', '_', '!'])
        || ["ERROR", "FAILED", "WARNING", "INTERNALERROR"]
            .iter()
            .any(|word| line.starts_with(word) && line[word.len()..].starts_with([' ', ':']))
    {
        return None;
    }
    let (file, name) = line.split_once("::")?;
    (!file.is_empty() && !name.is_empty() && !file.starts_with('-')).then_some((file, name))
}
