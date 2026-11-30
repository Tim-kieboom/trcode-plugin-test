use super::fixture;
use crate::list::{PackageScanner, TestScanner};

fn packages(text: &str) -> Vec<crate::list::Package> {
    let mut scanner = PackageScanner::default();
    scanner.feed(text);
    scanner.finish()
}

/// The tests `go test -list` printed, as `package name` and the group of each, for the packages
/// of the fixture project.
fn tests(text: &str) -> Vec<(String, String)> {
    let mut scanner = TestScanner::new(packages(&fixture("go_list.txt")));
    scanner.feed(text);
    let (table, _) = scanner.finish();
    table
        .items(0, table.len())
        .into_iter()
        .map(|test| (test.id, test.group))
        .collect()
}

#[test]
fn go_list_gives_each_package_its_folder_under_the_module() {
    let found = packages(&fixture("go_list.txt"));

    let paths: Vec<_> = found.iter().map(|p| p.import_path.as_str()).collect();
    assert_eq!(paths, ["example.com/fx", "example.com/fx/inner"]);
    assert_eq!(found[0].dir.as_deref(), Some(""));
    assert_eq!(found[1].dir.as_deref(), Some("inner"));
    assert_eq!(found[1].module_dir, "/work/fx");
    assert_eq!(found[1].module_path, "example.com/fx");
}

#[test]
fn the_group_of_a_package_is_its_path_under_the_module() {
    let found = packages(&fixture("go_list.txt"));

    // The package at the root is named after the module.
    assert_eq!(found[0].group(), "fx");
    assert_eq!(found[1].group(), "inner");
}

#[test]
fn a_package_outside_a_module_has_no_folder_to_tell_paths_from() {
    let found = packages("example.com/loose\t/src/loose\n");

    assert_eq!(found[0].dir, None);
    assert_eq!(found[0].group(), "example.com/loose");
}

#[test]
fn a_line_that_is_not_a_package_is_left_alone() {
    assert!(packages("go: downloading something\n\n").is_empty());
}

#[test]
fn the_tests_are_those_before_the_line_that_says_how_the_package_went() {
    let found = tests(&fixture("test_list.txt"));

    let expected: Vec<(String, String)> = [
        ("example.com/fx TestAdd", "fx"),
        ("example.com/fx TestFails", "fx"),
        ("example.com/fx TestSkipped", "fx"),
        ("example.com/fx TestSub", "fx"),
        ("example.com/fx TestPanics", "fx"),
        ("example.com/fx/inner TestAdd", "inner"),
    ]
    .iter()
    .map(|(id, group)| ((*id).to_owned(), (*group).to_owned()))
    .collect();
    assert_eq!(found, expected);
}

#[test]
fn a_package_that_does_not_build_has_no_tests_and_the_others_are_still_listed() {
    let found = tests(&fixture("test_list_build_failed.txt"));

    let ids: Vec<_> = found.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, ["example.com/fx/inner TestAdd"]);
}

#[test]
fn a_package_without_test_files_has_no_tests() {
    assert!(tests("?   \texample.com/fx/empty\t[no test files]\n").is_empty());
}

#[test]
fn a_package_that_go_list_did_not_name_is_grouped_by_its_path() {
    let found = tests("TestOne\nok  \texample.com/other\t0.1s\n");

    assert_eq!(
        found,
        [(
            "example.com/other TestOne".to_owned(),
            "example.com/other".to_owned()
        )]
    );
}

#[test]
fn the_text_can_come_in_any_pieces() {
    let text = fixture("test_list.txt");
    let mut scanner = TestScanner::new(packages(&fixture("go_list.txt")));

    for piece in text.chars().collect::<Vec<_>>().chunks(3) {
        scanner.feed(&piece.iter().collect::<String>());
    }

    let (table, _) = scanner.finish();
    assert_eq!(table.len(), tests(&text).len());
}

#[test]
fn a_last_line_without_its_end_is_read() {
    let found = tests("TestOne\nok  \texample.com/fx\t0.1s");

    assert_eq!(found[0].0, "example.com/fx TestOne");
}
