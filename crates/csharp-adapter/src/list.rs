//! What `dotnet test --list-tests` prints, after the build:
//!
//! ```text
//! Test run for /p/bin/Debug/net8.0/Fx.Tests.dll (.NETCoreApp,Version=v8.0)
//! VSTest version 17.11.2 (x64)
//!
//! The following Tests are available:
//!     Fx.Tests.CalcTests.Add_works
//!     Fx.Tests.CalcTests.Add_theory(a: 1, b: 1, want: 2)
//!     Fx.Tests.Inner+Deeper.Nested_works
//! ```

use trcode_test_protocol::Table;

/// The arguments that list the tests.
pub(crate) const LIST_ARGS: [&str; 2] = ["test", "--list-tests"];

const MARKER: &str = "The following Tests are available:";

/// Reads the list as it comes, line by line.
#[derive(Debug, Default)]
pub(crate) struct Collector {
    partial: String,
    in_list: bool,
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
        if line.trim() == MARKER {
            self.in_list = true;
            return;
        }
        // The tests are indented; whatever is not ends the list (the next project has its own).
        let Some(name) = line.strip_prefix("    ").filter(|_| self.in_list) else {
            self.in_list = false;
            return;
        };
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let (group, short) = split(name);
        self.tests.push_parts(name, short, group);
    }
}

/// The class and the rest of the name of a test: `Fx.Tests.CalcTests` and
/// `Add_theory(a: 1, b: 1, want: 2)`. The arguments of a theory are not looked into (they may have
/// dots in them).
pub(crate) fn split(name: &str) -> (&str, &str) {
    let base_end = name.find('(').unwrap_or(name.len());
    match name[..base_end].rfind('.') {
        Some(dot) => (&name[..dot], &name[dot + 1..]),
        None => ("", name),
    }
}

/// The name of a test without the arguments of its row: the name the filter of `dotnet test` knows.
pub(crate) fn method_name(id: &str) -> &str {
    &id[..id.find('(').unwrap_or(id.len())]
}
