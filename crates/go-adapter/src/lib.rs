//! The Go language adapter of the test pane. It finds the packages of a project with
//! `go list`, lists their tests with `go test -list`, runs them with `go test -json` and tells
//! the pane how each ended, as the events come, so the pane shows progress while a run goes on.
//!
//! The output of `go test -json` is documented (`go doc test2json`), so [`output`] reads a
//! stable format, unlike the adapter for Rust, which reads what nextest prints. A test is
//! known by its package's import path, a space and its name (neither has a space). Only the
//! tests of a package are listed: `go test -list` does not know subtests, which are made while
//! a test runs; a subtest's output is part of the test it is in. Benchmarks, examples and fuzz
//! targets are not tests here.
//!
//! The logic is in [`GoAdapter`], which answers messages with messages and knows nothing of
//! WebAssembly; the last line makes it the module.

pub use adapter::GoAdapter;

mod adapter;
mod list;
mod locate;
mod output;
#[cfg(test)]
mod tests;

trcode_plugin_api::export_plugin!(GoAdapter);
