//! Reads what the two commands that find the tests print.
//!
//! `go list -f ...` prints a line for each package: its import path, its folder, and the
//! folder and path of its module, separated by tabs (a package outside a module has the
//! first two only). `go test -list ^Test` prints the names of the tests of each package, and
//! after them a line that says how the package went: `ok  \tpath\t0.004s`, `?   \tpath\t[no test
//! files]` or `FAIL\tpath [build failed]`.

use trcode_test_protocol::Table;

/// A package of the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Package {
    pub import_path: String,
    /// Its folder from the root of its module with `/` between the parts (empty for the root
    /// itself); `None` when it is not in the module's folder, so no path can be told.
    pub dir: Option<String>,
    /// The folder of the module, as `go` writes it.
    pub module_dir: String,
    /// What the packages of the module are named after: the group of a test is its import path
    /// without it.
    pub module_path: String,
}

impl Package {
    /// What the tests of the package are grouped by: the import path under the module's path.
    pub(crate) fn group(&self) -> String {
        if self.module_path.is_empty() {
            return self.import_path.clone();
        }
        match self.import_path.strip_prefix(&self.module_path) {
            // The package at the root of the module is named after the module.
            Some("") => self
                .module_path
                .rsplit('/')
                .next()
                .unwrap_or(&self.module_path)
                .to_owned(),
            Some(rest) if rest.starts_with('/') => rest.trim_start_matches('/').to_owned(),
            _ => self.import_path.clone(),
        }
    }
}

/// The arguments of `go list`, which tells where each package is.
pub(crate) const LIST_PACKAGES: [&str; 4] = [
    "list",
    "-f",
    "{{.ImportPath}}{{\"\\t\"}}{{.Dir}}{{\"\\t\"}}{{with .Module}}{{.Dir}}{{\"\\t\"}}{{.Path}}{{end}}",
    "./...",
];

/// The arguments of `go test`, which lists the tests (not the benchmarks, the examples or the
/// fuzz targets) of every package.
pub(crate) const LIST_TESTS: [&str; 4] = ["test", "-list", "^Test", "./..."];

/// Reads the lines of `go list`, as they come.
#[derive(Debug, Default)]
pub(crate) struct PackageScanner {
    line: String,
    packages: Vec<Package>,
}

impl PackageScanner {
    pub(crate) fn feed(&mut self, piece: &str) {
        self.line.push_str(piece);
        while let Some(end) = self.line.find('\n') {
            let line: String = self.line.drain(..=end).collect();
            self.read(line.trim_end());
        }
    }

    /// The packages found, once the command has ended.
    pub(crate) fn finish(mut self) -> Vec<Package> {
        let rest = std::mem::take(&mut self.line);
        self.read(rest.trim_end());
        self.packages
    }

    fn read(&mut self, line: &str) {
        let mut parts = line.split('\t');
        let (Some(import_path), Some(dir)) = (parts.next(), parts.next()) else {
            return;
        };
        if import_path.is_empty() {
            return;
        }
        let module_dir = parts.next().unwrap_or_default();
        let module_path = parts.next().unwrap_or_default();
        self.packages.push(Package {
            import_path: import_path.to_owned(),
            dir: relative(dir, module_dir),
            module_dir: module_dir.to_owned(),
            module_path: module_path.to_owned(),
        });
    }
}

/// `dir` from `root`, with `/` between the parts; `None` when `dir` is not under it.
fn relative(dir: &str, root: &str) -> Option<String> {
    if root.is_empty() {
        return None;
    }
    let dir = dir.replace('\\', "/");
    let root = root.replace('\\', "/");
    let rest = dir.strip_prefix(root.trim_end_matches('/'))?;
    match rest {
        "" => Some(String::new()),
        rest if rest.starts_with('/') => Some(rest.trim_start_matches('/').to_owned()),
        _ => None,
    }
}

/// Reads what `go test -list` prints, as it comes, into a table of the tests. The table is made
/// while the output is read, a piece at a time: a plugin has a small budget for the message
/// that says the command ended, and a project may have thousands of tests, but each piece of
/// output has a budget that grows with it.
#[derive(Debug)]
pub(crate) struct TestScanner {
    /// Where the packages are, which tells the group of the tests of each.
    packages: Vec<Package>,
    line: String,
    /// The names printed since the last line that says how a package went, one on each line.
    names: String,
    tests: Table,
}

impl TestScanner {
    pub(crate) fn new(packages: Vec<Package>) -> Self {
        Self {
            packages,
            line: String::new(),
            names: String::new(),
            tests: Table::default(),
        }
    }

    pub(crate) fn feed(&mut self, piece: &str) {
        self.line.push_str(piece);
        while let Some(end) = self.line.find('\n') {
            let line: String = self.line.drain(..=end).collect();
            self.read(line.trim_end());
        }
    }

    /// The tests found, and the packages they are in, once the command has ended.
    pub(crate) fn finish(mut self) -> (Table, Vec<Package>) {
        let rest = std::mem::take(&mut self.line);
        self.read(rest.trim_end());
        (self.tests, self.packages)
    }

    fn read(&mut self, line: &str) {
        let Some((status, rest)) = line.split_once('\t') else {
            if line.starts_with("Test") && !line.contains(char::is_whitespace) {
                self.names.push_str(line);
                self.names.push('\n');
            }
            return;
        };
        // The line that ends a package: the names before it are its.
        let package = rest.split(['\t', ' ']).next().unwrap_or_default();
        let names = std::mem::take(&mut self.names);
        if status.trim() != "ok" || package.is_empty() {
            return;
        }
        let group = self
            .packages
            .iter()
            .find(|candidate| candidate.import_path == package)
            .map_or_else(|| package.to_owned(), Package::group);
        let mut id = String::new();
        for name in names.lines() {
            id.clear();
            id.push_str(package);
            id.push(' ');
            id.push_str(name);
            self.tests.push_parts(&id, name, &group);
        }
    }
}
