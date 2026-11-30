//! Where the code of a test is: the line its failure names when it failed, otherwise the line
//! of its `func`, found with `grep` (go does not say where a test is).
//!
//! A failure written by `t.Errorf` starts with the file and line: `    fx_test.go:14: got 3`,
//! the file as seen from the folder of the package. A panic ends in a trace whose lines are
//! `\t/home/me/fx/fx_test.go:23 +0x1d`, with whole paths. Only a path inside the project is a
//! place the editor can open.

use trcode_test_protocol::Location;

use crate::list::Package;

/// The place the failure in `message` names, when it is in the project. `package` is where the
/// test is, which tells the folder the files are named from.
pub(crate) fn failure_location(message: &str, package: &Package) -> Option<Location> {
    let mut trace = None;
    for line in message.lines() {
        let Some(token) = line.split_whitespace().next() else {
            continue;
        };
        let Some((path, rest)) = token.split_once(".go:") else {
            continue;
        };
        let (number, closed) = match rest.strip_suffix(':') {
            Some(number) => (number, true),
            None => (rest, false),
        };
        // `fx_test.go:14:5:` has a column too.
        let mut parts = number.split(':');
        let (Some(line_number), column) = (parts.next(), parts.next()) else {
            continue;
        };
        let (Ok(line_number), column) = (line_number.parse::<u32>(), column.unwrap_or("0")) else {
            continue;
        };
        let file = format!("{path}.go");
        let Some(place) = in_project(&file, package) else {
            continue;
        };
        let location = Location {
            path: place,
            line: line_number,
            column: column.parse().unwrap_or(0),
        };
        match closed {
            // What the test said itself: the best place.
            true => return Some(location),
            false => {
                trace.get_or_insert(location);
            }
        }
    }
    trace
}

/// `file` as the editor wants it (from the root of the project with `/`), or `None` when it is
/// not inside the project.
fn in_project(file: &str, package: &Package) -> Option<String> {
    let file = file.replace('\\', "/");
    let module = package.module_dir.replace('\\', "/");
    let absolute = file.starts_with('/') || file.as_bytes().get(1) == Some(&b':');
    let path = if absolute {
        let rest = file.strip_prefix(module.trim_end_matches('/'))?;
        rest.strip_prefix('/')?.to_owned()
    } else {
        let dir = package.dir.as_deref()?;
        let file = file.strip_prefix("./").unwrap_or(&file);
        match dir {
            "" => file.to_owned(),
            dir => format!("{dir}/{file}"),
        }
    };
    let leaves = path.split('/').any(|part| part == "..");
    (!path.is_empty() && !leaves).then_some(path)
}

/// Reads what `grep -rnF` printed for `func Name(` and keeps the line that suits the test best:
/// the file in the folder of its package.
#[derive(Debug)]
pub(crate) struct Locator {
    /// The folder of the package from the root of the project; `None` when it is not known.
    dir: Option<String>,
    /// The start of a line whose end has not come yet.
    line: String,
    best: Option<(bool, Location)>,
}

impl Locator {
    pub(crate) fn new(package: Option<&Package>) -> Self {
        Self {
            dir: package.and_then(|package| package.dir.clone()),
            line: String::new(),
            best: None,
        }
    }

    pub(crate) fn feed(&mut self, piece: &str) {
        self.line.push_str(piece);
        while let Some(end) = self.line.find('\n') {
            let line: String = self.line.drain(..=end).collect();
            self.read(line.trim_end());
        }
    }

    /// The best place found, once the search has ended.
    pub(crate) fn finish(mut self) -> Option<Location> {
        let rest = std::mem::take(&mut self.line);
        self.read(rest.trim_end());
        self.best.map(|(_, location)| location)
    }

    /// `./inner/x_test.go:12:func TestAdd(t *testing.T) {`
    fn read(&mut self, line: &str) {
        let mut parts = line.splitn(3, ':');
        let (Some(path), Some(number)) = (parts.next(), parts.next()) else {
            return;
        };
        let Ok(line_number) = number.parse::<u32>() else {
            return;
        };
        let path = path.replace('\\', "/");
        let path = path.strip_prefix("./").unwrap_or(&path).to_owned();
        // `grep` looked in every file: only the test files of Go have tests.
        if !path.ends_with("_test.go") || path.split('/').any(|part| part == "..") {
            return;
        }
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        let in_package = self.dir.as_deref() == Some(folder);
        let better = match &self.best {
            None => true,
            Some((was, _)) => in_package && !was,
        };
        if better {
            self.best = Some((
                in_package,
                Location {
                    path,
                    line: line_number,
                    column: 0,
                },
            ));
        }
    }
}
