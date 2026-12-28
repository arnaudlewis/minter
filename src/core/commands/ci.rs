use std::collections::{BTreeMap, BTreeSet};

use super::lock::inspect_project;
use crate::core::lock_types::LockFile;

/// Run the ci command. Returns exit code.
pub fn run_ci(config: &crate::core::config::ProjectConfig) -> i32 {
    let cwd = match std::env::current_dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: cannot determine working directory: {}", e);
            return 1;
        }
    };

    // Load lock file
    let lock_path = cwd.join("minter.lock");
    if !lock_path.exists() {
        eprintln!("error: minter.lock not found — run `minter lock` to generate it");
        return 1;
    }

    let lock_content = match std::fs::read_to_string(&lock_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: cannot read minter.lock: {}", e);
            return 1;
        }
    };

    let lock: LockFile = match serde_json::from_str(&lock_content) {
        Ok(l) => l,
        Err(_) => {
            eprintln!("error: minter.lock is invalid or corrupted");
            return 1;
        }
    };

    let mut project = match inspect_project(&cwd, config) {
        Ok(project) => project,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    let current = &project.lock;
    let mut test_errors = project.test_errors;
    if lock.version != current.version {
        project
            .spec_errors
            .push(format!("unsupported minter.lock version {}", lock.version));
    }

    compare_files(&lock.specs, &current.specs, &mut project.spec_errors, |s| {
        &s.hash
    });
    compare_files(&lock.nfrs, &current.nfrs, &mut project.nfr_errors, |n| {
        &n.hash
    });
    compare_files(
        &lock.benchmark_files,
        &current.benchmark_files,
        &mut test_errors,
        |b| &b.hash,
    );
    for (path, expected) in &lock.specs {
        if !current.specs.contains_key(path) {
            for test in expected.test_files.keys() {
                test_errors.push(format!(
                    "{test} missing from disk or no longer mapped to {path}"
                ));
            }
        }
    }
    for (path, actual) in &current.specs {
        let Some(expected) = lock.specs.get(path) else {
            for test in actual.test_files.keys() {
                test_errors.push(format!("{test} not in lock for {path}"));
            }
            continue;
        };
        if actual.behaviors != expected.behaviors || actual.nfrs != expected.nfrs {
            project
                .spec_errors
                .push(format!("{path} behavior or NFR mapping mismatch"));
        }
        let mut deps = actual.dependencies.clone();
        let mut locked_deps = expected.dependencies.clone();
        deps.sort();
        locked_deps.sort();
        if deps != locked_deps {
            project
                .dependency_errors
                .push(format!("{path} dependency mismatch"));
        }
        compare_files(
            &expected.test_files,
            &actual.test_files,
            &mut test_errors,
            |t| &t.hash,
        );
        for (test, mapping) in &actual.test_files {
            if let Some(locked) = expected.test_files.get(test)
                && locked.covers != mapping.covers
            {
                test_errors.push(format!("{test} behavior mapping mismatch for {path}"));
            }
        }
    }

    let mut test_files: BTreeSet<_> = current.benchmark_files.keys().collect();
    let mut edges = 0;
    let mut total = 0;
    let mut uncovered = Vec::new();
    for (path, spec) in &current.specs {
        edges += spec.dependencies.len();
        test_files.extend(spec.test_files.keys());
        let covered: BTreeSet<_> = spec.test_files.values().flat_map(|t| &t.covers).collect();
        total += spec.behaviors.len();
        for behavior in &spec.behaviors {
            if !covered.contains(behavior) {
                uncovered.push(format!("{}/{behavior} uncovered", project.spec_names[path]));
            }
        }
    }

    let covered = total - uncovered.len();
    let pct = (100 * covered).checked_div(total).unwrap_or(100);
    let mut spec_stats = format!("{} specs", current.specs.len());
    let nfr_stats = format!("{} nfrs", current.nfrs.len());
    if !current.nfrs.is_empty() {
        spec_stats.push_str(&format!(", {nfr_stats}"));
    }
    let checks = [
        ("spec integrity", project.spec_errors, spec_stats),
        ("nfr integrity", project.nfr_errors, nfr_stats),
        (
            "dependency structure",
            project.dependency_errors,
            format!("{edges} edges"),
        ),
        (
            "test integrity",
            test_errors,
            format!("{} test files", test_files.len()),
        ),
        (
            "coverage",
            uncovered,
            format!("{covered}/{total} behaviors, {pct}%"),
        ),
        (
            "orphan",
            project.tag_errors.iter().map(ToString::to_string).collect(),
            "0 orphaned tags".to_string(),
        ),
    ];
    let mut exit = 0;
    for (name, errors, stats) in checks {
        if errors.is_empty() {
            println!("  pass {name} ({stats})");
        } else {
            println!("  FAIL {name}");
            for error in errors {
                eprintln!("{name}: {error}");
            }
            exit = 1;
        }
    }
    exit
}

fn compare_files<T>(
    locked: &BTreeMap<String, T>,
    current: &BTreeMap<String, T>,
    errors: &mut Vec<String>,
    hash: impl Fn(&T) -> &str,
) {
    for (path, expected) in locked {
        match current.get(path) {
            None => errors.push(format!("{path} missing from disk or no longer mapped")),
            Some(actual) if hash(actual) != hash(expected) => {
                errors.push(format!("{path} hash mismatch"));
            }
            Some(_) => {}
        }
    }
    for path in current.keys() {
        if !locked.contains_key(path) {
            errors.push(format!("{path} not in lock"));
        }
    }
}
