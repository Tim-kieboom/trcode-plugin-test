use trcode_test_protocol::Location;

use crate::list::Package;
use crate::locate::{Locator, failure_location};

fn package(dir: Option<&str>) -> Package {
    Package {
        import_path: "example.com/fx/x".into(),
        dir: dir.map(str::to_owned),
        module_dir: "/work/fx".into(),
        module_path: "example.com/fx".into(),
    }
}

fn place(path: &str, line: u32, column: u32) -> Location {
    Location {
        path: path.into(),
        line,
        column,
    }
}

#[test]
fn the_line_a_test_wrote_is_a_file_of_the_folder_of_its_package() {
    let message = "    fx_test.go:12: got 2, want 3\n--- FAIL: TestFails (0.00s)";

    assert_eq!(
        failure_location(message, &package(Some(""))),
        Some(place("fx_test.go", 12, 0))
    );
    assert_eq!(
        failure_location(message, &package(Some("inner/deep"))),
        Some(place("inner/deep/fx_test.go", 12, 0))
    );
}

#[test]
fn a_column_is_read_when_there_is_one() {
    let message = "    a_test.go:7:3: oops";

    assert_eq!(
        failure_location(message, &package(Some(""))),
        Some(place("a_test.go", 7, 3))
    );
}

#[test]
fn a_panic_names_the_place_in_the_project_in_its_trace() {
    let message = "panic: boom\n\ngoroutine 12 [running]:\n\
        testing.tRunner.func1.2({0x1, 0x2})\n\
        \t/usr/local/go/src/testing/testing.go:1974 +0x232\n\
        example.com/fx.TestPanics(0x1?)\n\
        \t/work/fx/fx_test.go:30 +0x1d\n";

    assert_eq!(
        failure_location(message, &package(Some(""))),
        Some(place("fx_test.go", 30, 0))
    );
}

#[test]
fn what_the_test_said_is_better_than_the_trace() {
    let message = "\t/work/fx/other_test.go:99 +0x1d\n    fx_test.go:12: said it";

    assert_eq!(
        failure_location(message, &package(Some(""))),
        Some(place("fx_test.go", 12, 0))
    );
}

#[test]
fn a_file_outside_the_project_is_no_place() {
    let message = "\t/usr/local/go/src/testing/testing.go:1974 +0x232\n    ../elsewhere.go:3: x";

    assert_eq!(failure_location(message, &package(Some(""))), None);
}

#[test]
fn a_package_that_is_not_in_the_module_cannot_tell_where_a_relative_file_is() {
    assert_eq!(failure_location("    a_test.go:7: x", &package(None)), None);
}

#[test]
fn a_message_with_no_file_has_no_place() {
    assert_eq!(failure_location("it failed", &package(Some(""))), None);
}

fn found(locator: &mut Locator, text: &str) -> Option<Location> {
    locator.feed(text);
    None
}

#[test]
fn the_file_in_the_folder_of_the_package_is_the_best_match() {
    let mut locator = Locator::new(Some(&package(Some("inner"))));

    found(
        &mut locator,
        "./fx_test.go:15:func TestAdd(t *testing.T) {\n",
    );
    found(
        &mut locator,
        "./inner/inner_test.go:6:func TestAdd(t *testing.T) {\n",
    );
    found(
        &mut locator,
        "./other/o_test.go:2:func TestAdd(t *testing.T) {\n",
    );

    assert_eq!(locator.finish(), Some(place("inner/inner_test.go", 6, 0)));
}

#[test]
fn the_first_match_is_kept_when_none_is_in_the_folder() {
    let mut locator = Locator::new(Some(&package(Some("inner"))));

    found(&mut locator, "./a/a_test.go:3:func TestX(t *testing.T) {\n");
    found(&mut locator, "./b/b_test.go:9:func TestX(t *testing.T) {\n");

    assert_eq!(locator.finish(), Some(place("a/a_test.go", 3, 0)));
}

#[test]
fn a_match_in_a_file_that_is_not_a_test_file_is_not_the_test() {
    let mut locator = Locator::new(None);

    found(
        &mut locator,
        "./README.md:3:func TestX( is how a test starts\n",
    );
    found(&mut locator, "./x.go:9:func TestX(t *testing.T) {\n");

    assert_eq!(locator.finish(), None);
}

#[test]
fn nothing_found_is_no_place() {
    let locator = Locator::new(None);

    assert_eq!(locator.finish(), None);
}

#[test]
fn a_line_with_no_number_is_not_a_match() {
    let mut locator = Locator::new(None);

    found(&mut locator, "Binary file x matches\n");

    assert_eq!(locator.finish(), None);
}
