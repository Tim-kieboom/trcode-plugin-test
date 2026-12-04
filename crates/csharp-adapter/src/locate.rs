//! Where the code of a test is: the line its failure names when it failed (the stack trace has
//! whole paths, so the root of the project is needed), otherwise the line of its method, found
//! with `grep` (dotnet does not say where a test is).

use trcode_test_protocol::Location;

/// What the filter of `dotnet test` takes of a test: its name without the arguments of its row, when
/// that is made of what a name can be (`Ns.Class.Method`, `Outer+Inner`).
pub(crate) fn filterable(id: &str) -> Option<&str> {
    let name = crate::list::method_name(id);
    let valid = !name.is_empty()
        && name.contains('.')
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '+'));
    valid.then_some(name)
}

/// The method of a test, by itself.
pub(crate) fn method_of(id: &str) -> Option<&str> {
    let name = filterable(id)?;
    name.rsplit('.').next().filter(|method| !method.is_empty())
}

/// The first frame of a stack trace that is a file of the project: `at A.B() in /p/X.cs:line 14`.
/// `root` is the whole path of the project's folder.
pub(crate) fn failure_location(trace: &str, root: &str) -> Option<Location> {
    let root = root.trim_end_matches(['/', '\\']).replace('\\', "/");
    for line in trace.lines() {
        let Some((_, place)) = line.rsplit_once(" in ") else {
            continue;
        };
        let Some((file, number)) = place.rsplit_once(":line ") else {
            continue;
        };
        let Ok(line_number) = number.trim().parse::<u32>() else {
            continue;
        };
        let file = file.trim().replace('\\', "/");
        let Some(rest) = file
            .strip_prefix(&root)
            .and_then(|rest| rest.strip_prefix('/'))
        else {
            continue;
        };
        if rest.is_empty() || rest.split('/').any(|part| part == "..") {
            continue;
        }
        return Some(Location {
            path: rest.to_owned(),
            line: line_number,
            column: 0,
        });
    }
    None
}

/// Reads what `grep -rnF` printed for `name(` and keeps the line that is the declaration of the
/// method (not a call: that ends in `;`), in a file of C#.
#[derive(Debug, Default)]
pub(crate) struct Locator {
    name: String,
    partial: String,
    found: Option<Location>,
}

impl Locator {
    pub(crate) fn new(method: &str) -> Self {
        Self {
            name: method.to_owned(),
            ..Self::default()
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

    /// `./Tests/CalcTests.cs:12:    public void Add_works()`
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
        if !path.ends_with(".cs") {
            return;
        }
        let Ok(line_number) = number.parse::<u32>() else {
            return;
        };
        let call = format!(" {}(", self.name);
        let trimmed = text.trim_end();
        // A declaration has the name after a space (a type before it) and is not a statement.
        if !text.contains(&call) || trimmed.ends_with(';') {
            return;
        }
        let column = text.find(&call).map_or(0, |at| at as u32 + 2);
        self.found = Some(Location {
            path,
            line: line_number,
            column,
        });
    }
}
