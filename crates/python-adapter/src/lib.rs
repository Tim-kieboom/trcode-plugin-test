//! The Python language adapter of the test pane. It lists the tests of a project with
//! `pytest --collect-only -q`, runs them with `pytest -v` and tells the pane how each ended, as
//! the lines of the run come, so the pane shows progress while a run goes on.
//!
//! A test is known by its pytest node id (`tests/test_a.py::TestX::test_y[1-2]`), which pytest
//! prints for it and takes back to run only it. The output of `pytest -v` is text meant for
//! people, but it has kept its shape for years: a line for each test as it ends, then the
//! messages of the tests that did not pass, all together after the last test. A test that
//! passed is told when its line comes; one that failed is told when the block with its message
//! ends, since that is when the message is there.
//!
//! The logic is in [`PythonAdapter`], which answers messages with messages and knows nothing of
//! WebAssembly; the last line makes it the module.

pub use adapter::PythonAdapter;

mod adapter;
mod list;
mod locate;
mod output;
#[cfg(test)]
mod tests;

trcode_plugin_api::export_plugin!(PythonAdapter);
