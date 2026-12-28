mod common;

use std::fs;

use common::{minter, read_graph_json, temp_dir_with_specs, valid_spec};

// ═══════════════════════════════════════════════════════════════
// dependency-resolution.spec: incremental validation behaviors
// ═══════════════════════════════════════════════════════════════

// @minter:e2e cache-integrates-new-files
#[test]
fn integrate_new_spec_file() {
    let (dir, dir_path) = temp_dir_with_specs(&[("a", &valid_spec("a", "1.0.0", None))]);

    // First run — build initial graph
    minter()
        .current_dir(dir.path())
        .arg("validate")
        .arg("--deep")
        .arg(&dir_path)
        .assert()
        .success();

    let graph1 = read_graph_json(dir.path());
    assert!(
        graph1["specs"]["d"].is_null(),
        "d should not be in initial graph"
    );

    // Add d.spec and update a to depend on it
    fs::write(dir.path().join("d.spec"), valid_spec("d", "1.0.0", None)).unwrap();
    fs::write(
        dir.path().join("a.spec"),
        valid_spec("a", "1.0.0", Some(("d", "1.0.0"))),
    )
    .unwrap();

    // Second run
    minter()
        .current_dir(dir.path())
        .arg("validate")
        .arg("--deep")
        .arg(&dir_path)
        .assert()
        .success();

    let graph2 = read_graph_json(dir.path());
    assert!(
        graph2["specs"]["d"].is_object(),
        "d should be added to graph after creation"
    );
}

// @minter:e2e dependency-resolution/cache-revalidates-modified-and-dependents
#[test]
fn deep_cache_rechecks_dependents_after_single_file_validation() {
    let (_dir, root) = temp_dir_with_specs(&[
        ("a", &valid_spec("a", "1.0.0", Some(("b", "2.0.0")))),
        ("b", &valid_spec("b", "2.0.0", None)),
    ]);
    minter()
        .current_dir(&root)
        .args(["validate", "."])
        .assert()
        .success();
    fs::write(root.join("b.spec"), valid_spec("b", "1.0.0", None)).unwrap();
    minter()
        .current_dir(&root)
        .args(["validate", "--deep", "./b.spec"])
        .assert()
        .success();
    for _ in 0..2 {
        minter()
            .current_dir(&root)
            .args(["validate", "."])
            .assert()
            .code(1)
            .stderr(predicates::str::contains("requires >= 2.0.0"));
    }
}

// @minter:e2e dependency-resolution/cache-revalidates-modified-and-dependents
#[test]
fn deep_cache_rechecks_restored_spec_after_dependency_downgrade() {
    let source = valid_spec("a", "1.0.0", Some(("b", "2.0.0")));
    let (_dir, root) = common::temp_dir_with_nested_specs(&[
        ("nested/a", &source),
        ("b", &valid_spec("b", "2.0.0", None)),
    ]);
    let validate = || minter().current_dir(&root).args(["validate", "."]).assert();
    validate().success();

    let path = root.join("nested/a.spec");
    fs::write(&path, "spec").unwrap();
    fs::write(root.join("b.spec"), valid_spec("b", "1.0.0", None)).unwrap();
    validate()
        .code(1)
        .stderr(predicates::str::contains("a.spec"));

    fs::write(path, source).unwrap();
    validate()
        .code(1)
        .stderr(predicates::str::contains("requires >= 2.0.0"));
}
