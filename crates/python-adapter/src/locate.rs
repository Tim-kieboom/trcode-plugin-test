//! Where the code of a test is, found with `grep` (pytest does not say where a test is): the
//! `def` of its function in the file its node id names. A test that failed is told with the line
//! of its traceback instead (see `output.rs`).

use trcode_test_protocol::Location;

/// The function a node id leads to: the last name, without the parameters (`test_a[1-2]` is run
/// by the function `test_a`).
pub(crate) fn function_of(id: &str) -> Option<&str> {
    let (_, names) = id.split_once("::")?;
    // The parameters come last and may have `::` in them: they are cut off first.
    let without_parameters = names.split('[').next()?;
    let name = without_parameters.rsplit("::").next()?;
    (!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')).then_some(name)
}

/// The file a node id is in.
pub(crate) fn file_of(id: &str) -> Option<&str> {
    id.split_once("::").map(|(file, _)| file)
}

/// Reads what `grep -rnF` printed for `def name(` and keeps the first line in the file of the
/// test.
#[derive(Debug)]
pub(crate) struct Locator {
    file: String,
    partial: String,
    found: Option<Location>,
}

impl Locator {
    pub(crate) fn new(file: &str) -> Self {
        Self {
            file: file.replace('\\', "/"),
            partial: String::new(),
            found: None,
        }
    }

    pub(crate) fn feed(&mut self, text: &str) {
        self.partial.push_str(text);
        while let Some(end) = self.partial.find('\n') {
            let line: String = self.partial.drain(..=end).collect();
            self.line(line.trim_end_matches(['\n', '\r']));
        }
    }

    pub(crate) fn finish(mut self) -> Option<Location> {
        let rest = std::mem::take(&mut self.partial);
        self.line(rest.trim_end_matches(['\n', '\r']));
        self.found
    }

    /// `./tests/test_a.py:7:def test_one():`
    fn line(&mut self, line: &str) {
        if self.found.is_some() {
            return;
        }
        let Some((path, rest)) = line.split_once(':') else {
            return;
        };
        let Some((number, text)) = rest.split_once(':') else {
            return;
        };
        let path = path.strip_prefix("./").unwrap_or(path).replace('\\', "/");
        let Ok(line_number) = number.parse::<u32>() else {
            return;
        };
        if path == self.file {
            // The column of the name, as the editor counts (from 1).
            let column = text.find("def ").map_or(0, |at| at as u32 + 5);
            self.found = Some(Location {
                path,
                line: line_number,
                column,
            });
        }
    }
}
