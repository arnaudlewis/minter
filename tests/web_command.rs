mod common;

use std::fs;

use minter::core::web::state::{Action, ActionResult, UiState};
use serde_json::json;
use tempfile::TempDir;

fn project(tag: &str) -> TempDir {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("specs")).unwrap();
    fs::create_dir(root.join("tests")).unwrap();
    fs::write(root.join("minter.config.json"), "{}").unwrap();
    fs::write(
        root.join("specs/auth.spec"),
        common::valid_spec("auth", "1.0.0", None),
    )
    .unwrap();
    fs::write(root.join("tests/auth.rs"), tag).unwrap();
    dir
}

// @minter:integration web-command/qualified-tag-coverage
#[test]
fn qualified_custom_tag_covers_only_its_spec() {
    let dir = project("// @minter:smoke auth/do-thing");
    let other = dir.path().join("specs/billing.spec");
    fs::write(&other, common::valid_spec("billing", "1.0.0", None)).unwrap();

    let state = UiState::load(dir.path());
    let data = json!(state);
    assert_eq!(data["coverage_covered"], 1);
    assert_eq!(data["coverage_total"], 2);
    assert_eq!(
        data["specs"][0]["behaviors"][0]["test_types"],
        json!(["smoke"])
    );
    assert_eq!(data["specs"][1]["behaviors"][0]["covered"], false);
    assert!(matches!(
        state.run_action(Action::Coverage, None),
        ActionResult::Coverage {
            covered: 1,
            total: 2,
            ..
        }
    ));
    assert!(matches!(
        state.run_action(Action::Coverage, Some(&other)),
        ActionResult::Coverage {
            covered: 0,
            total: 1,
            ..
        }
    ));
}

// @minter:integration web-command/invalid-tag-coverage
#[test]
fn invalid_qualification_never_grants_coverage() {
    let dir = project("// @minter:unit billing/do-thing");
    let other = common::valid_spec("billing", "1.0.0", None).replace("do-thing", "pay");
    fs::write(dir.path().join("specs/billing.spec"), other).unwrap();

    let state = UiState::load(dir.path());
    let data = json!(state);
    assert_eq!(data["invalid_tags"][0]["line"], 1);
    assert_eq!(data["specs"][0]["behaviors"][0]["covered"], false);
    assert!(matches!(
        state.run_action(Action::Coverage, None),
        ActionResult::Coverage {
            covered: 0,
            total: 2,
            ..
        }
    ));
}

// @minter:integration web-command/spec-card-checks-nfr-references
#[test]
fn missing_constraint_and_dependency_remain_visible_on_refresh() {
    let dir = project("// @minter:unit auth/do-thing");
    let spec = common::valid_spec("auth", "1.0.0", Some(("users", "1.0.0"))).replace(
        "behavior do-thing",
        "nfr\n  performance#missing-limit\n\nbehavior do-thing",
    );
    fs::write(dir.path().join("specs/auth.spec"), spec).unwrap();
    fs::write(dir.path().join("specs/performance.nfr"), common::VALID_NFR).unwrap();

    let mut state = UiState::load(dir.path());
    let check_card = |state: &UiState| {
        let card = &json!(state)["specs"][0];
        assert!(card["dep_errors"].to_string().contains("users"));
        assert!(
            card["validation_status"]["Invalid"]
                .to_string()
                .contains("missing-limit")
        );
    };
    check_card(&state);
    state.refresh();
    state.validate_all();
    check_card(&state);
    assert!(matches!(state.run_action(Action::Validate, None),
        ActionResult::Validate { has_errors: true, output } if output.contains("missing-limit")));
}

// @minter:integration web-command/lock-regeneration-validates-project
#[test]
fn regeneration_matches_cli_and_preserves_lock_on_failure() {
    let dir = project("// @minter:smoke auth/do-thing");
    let root = dir.path();
    common::minter()
        .current_dir(root)
        .arg("lock")
        .assert()
        .success();
    let path = root.join("minter.lock");
    let expected = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    let state = UiState::load(root);
    assert!(matches!(
        state.run_action(Action::Lock, None),
        ActionResult::Lock { success: true, .. }
    ));
    assert_eq!(fs::read(&path).unwrap(), expected);

    fs::write(root.join("tests/auth.rs"), "// @minter:unit auth/missing").unwrap();
    assert!(matches!(state.run_action(Action::Lock, None),
        ActionResult::Lock { success: false, message } if message.contains("missing")));
    assert_eq!(fs::read(&path).unwrap(), expected);
}

// @minter:integration web-command/lock-drift-checks-mappings
#[test]
fn unchanged_hashes_do_not_hide_lock_drift() {
    let dir = project(
        "// @minter:unit auth/do-thing\n// @minter:benchmark #performance#api-response-time",
    );
    let root = dir.path();
    fs::write(root.join("specs/performance.nfr"), common::VALID_NFR).unwrap();
    common::minter()
        .current_dir(root)
        .arg("lock")
        .assert()
        .success();
    let path = root.join("minter.lock");
    let original: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();

    let mut state = UiState::load(root);
    assert_eq!(json!(state)["integrity"]["lock_status"], "Aligned");
    let mut missing_cover = original.clone();
    missing_cover["specs"]["specs/auth.spec"]["test_files"]["tests/auth.rs"]["covers"] = json!([]);
    let mut missing_benchmark = original.clone();
    missing_benchmark["benchmark_files"] = json!({});
    let mut unsupported = original.clone();
    unsupported["version"] = json!(999);

    for changed in [missing_cover, missing_benchmark, unsupported] {
        fs::write(&path, changed.to_string()).unwrap();
        state.refresh();
        let data = json!(state);
        assert_eq!(data["integrity"]["lock_status"], "Drifted", "{changed}");
        if changed["version"] == original["version"] {
            assert_eq!(data["integrity"]["tests"], "Drifted");
            assert_eq!(data["drift"]["modified_tests"], json!(["tests/auth.rs"]));
        }
    }

    fs::write(&path, original.to_string()).unwrap();
    state.refresh();
    assert_eq!(json!(state)["integrity"]["lock_status"], "Aligned");
    fs::remove_file(root.join("tests/auth.rs")).unwrap();
    state.refresh();
    assert_eq!(
        json!(state)["drift"]["missing_tests"],
        json!(["tests/auth.rs"])
    );
}

// @minter:integration web-command/nfr-card-checks-constraint-names
#[test]
fn duplicate_constraint_is_visible_on_the_nfr_card() {
    let dir = project("// @minter:unit auth/do-thing");
    let nfr = common::VALID_NFR;
    let constraint = &nfr[nfr.find("constraint api-response-time").unwrap()..];
    fs::write(
        dir.path().join("specs/performance.nfr"),
        format!("{nfr}\n{constraint}"),
    )
    .unwrap();
    let state = UiState::load(dir.path());
    assert!(matches!(state.run_action(Action::DeepValidate, None),
        ActionResult::DeepValidate { has_errors: true, output } if output.contains("Duplicate constraint name")));
    let data = json!(state);
    assert!(
        data["nfrs"][0]["validation_status"]["Invalid"]
            .to_string()
            .contains("Duplicate constraint name 'api-response-time'")
    );
}

// @minter:integration web-command/spec-card-shows-dep-errors
#[test]
fn mismatched_name_cannot_hide_errors_on_another_card() {
    let dir = project("// @minter:unit auth/do-thing");
    let specs = dir.path().join("specs");
    fs::copy(specs.join("auth.spec"), specs.join("a.spec")).unwrap();
    let auth = specs.join("auth.spec");
    fs::write(
        &auth,
        common::valid_spec("auth", "1.0.0", Some(("users", "1.0.0"))),
    )
    .unwrap();
    let state = UiState::load(dir.path());
    assert!(
        matches!(state.run_action(Action::DeepValidate, Some(&auth)),
        ActionResult::DeepValidate { has_errors: true, output } if output.contains("users"))
    );
}

// @minter:integration web-command/spec-card-shows-dep-errors
#[test]
fn mismatched_name_leaves_dependency_unresolved() {
    let dir = project("// @minter:unit auth/do-thing");
    let specs = dir.path().join("specs");
    fs::write(
        specs.join("auth.spec"),
        common::valid_spec("auth", "1.0.0", Some(("users", "1.0.0"))),
    )
    .unwrap();
    fs::write(
        specs.join("renamed.spec"),
        common::valid_spec("users", "1.0.0", None),
    )
    .unwrap();
    let state = UiState::load(dir.path());
    assert!(
        json!(state)["specs"][1]["validation_status"]["Invalid"]
            .to_string()
            .contains("spec renamed")
    );
    assert!(
        json!(state)["specs"][0]["dep_errors"]
            .to_string()
            .contains("users")
    );
    assert!(matches!(state.run_action(Action::DeepValidate, None),
        ActionResult::DeepValidate { has_errors: true, output } if output.contains("users")));
}
