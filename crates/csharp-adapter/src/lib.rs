//! The C# language adapter of the test pane. It lists the tests of a project with
//! `dotnet test --list-tests`, runs them with `dotnet test` (the console logger at `normal`) and
//! tells the pane how each ended.
//!
//! A test is known by the name `dotnet test` lists it with (`Ns.Class.Method`, and for a theory
//! the arguments of the row: `Ns.Class.Method(a: 1, b: 2)`), which is also the name the run
//! writes. The text of the console logger is meant for people, but it has kept its shape: a
//! line for each test (`  Passed Name [4 ms]`), and for a test that failed its message and its
//! stack trace under it. It is written in a batch when the run is over, so the pane sees the tests
//! end then; each is told as its lines come.
//!
//! The logic is in [`CSharpAdapter`], which answers messages with messages and knows nothing of
//! WebAssembly; the last line makes it the module.

pub use adapter::CSharpAdapter;

mod adapter;
mod list;
mod locate;
mod output;
#[cfg(test)]
mod tests;

trcode_plugin_api::export_plugin!(CSharpAdapter);
