use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
mod macos;

use crate::cli::display::{self, CYAN, GREEN, RED, RESET, YELLOW};
use crate::core::discover;
use crate::core::graph::{self, CachedEntry, GraphCache, NfrCachedEntry};
use crate::core::io;
use crate::core::parser;
use crate::core::parser::nfr as nfr_parser;
use crate::core::validation::nfr_semantic;
use crate::core::validation::semantic;
use crate::model::Spec;

const DEBOUNCE: Duration = Duration::from_millis(300);
const TICK: Duration = Duration::from_millis(60);

fn is_input(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("spec" | "nfr")
    )
}

#[cfg(not(target_os = "macos"))]
fn subscribe(
    dir: &Path,
) -> notify::Result<(
    notify::RecommendedWatcher,
    std::sync::mpsc::Receiver<PathBuf>,
)> {
    use notify::Watcher;

    let (tx, rx) = std::sync::mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        match result {
            // Reading a spec during validation must not schedule another validation.
            Ok(event) if !event.kind.is_access() => {
                for path in event.paths.into_iter().filter(|p| is_input(p)) {
                    let _ = tx.send(path);
                }
            }
            Ok(_) => {}
            Err(e) => eprintln!("watch error: {e}"),
        }
    })?;
    watcher.watch(dir, notify::RecursiveMode::Recursive)?;
    Ok((watcher, rx))
}

fn file_ext_display(path: &Path) -> &str {
    path.extension().and_then(|e| e.to_str()).unwrap_or("spec")
}

/// Run watch mode on a file or directory. Returns exit code.
pub fn run_watch(path: &Path) -> i32 {
    if !path.exists() {
        eprintln!("error: {} does not exist", path.display());
        return 1;
    }

    // Check read permissions
    if path.is_dir() {
        if fs::read_dir(path).is_err() {
            eprintln!("error: permission denied: {}", path.display());
            return 1;
        }
    } else if path.is_file() && fs::metadata(path).is_err() {
        eprintln!("error: permission denied: {}", path.display());
        return 1;
    }

    // A bare filename has an empty parent. Match the absolute paths emitted by notify.
    let absolute = match std::path::absolute(path) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: cannot resolve {}: {e}", path.display());
            return 1;
        }
    };
    let (dir, single_file) = if absolute.is_file() {
        (
            absolute.parent().unwrap_or(Path::new(".")),
            Some(absolute.as_path()),
        )
    } else {
        (absolute.as_path(), None)
    };

    #[cfg(target_os = "macos")]
    let mut snapshot = macos::Snapshot::scan(dir);
    #[cfg(not(target_os = "macos"))]
    let (_watcher, rx) = match subscribe(dir) {
        Ok(watch) => watch,
        Err(e) => {
            eprintln!("error: cannot watch {}: {e}", path.display());
            return 1;
        }
    };

    let mut cache = initial_validate(dir);

    // Check for empty directory (no spec or nfr files found)
    if cache.specs.is_empty() && cache.nfrs.is_empty() {
        eprintln!("error: no spec files found in {}", path.display());
        return 1;
    }

    let graph_path = graph::graph_json_path_cwd();
    if let Err(e) = cache.save(&graph_path) {
        eprintln!("warning: failed to save initial graph: {}", e);
    }

    let running = Arc::new(AtomicBool::new(true));
    let r = running.clone();
    if let Err(e) = ctrlc::set_handler(move || r.store(false, Ordering::SeqCst)) {
        eprintln!("error: failed to set SIGINT handler: {e}");
        return 1;
    }

    println!("{}watching {}{}", CYAN, path.display(), RESET);
    let _ = std::io::stdout().flush();

    let mut pending = HashMap::new();
    while running.load(Ordering::SeqCst) {
        std::thread::sleep(TICK);
        #[cfg(target_os = "macos")]
        let changes = snapshot.changes(dir);
        #[cfg(not(target_os = "macos"))]
        let changes = rx.try_iter();

        for changed in changes {
            if single_file
                .is_none_or(|file| changed == file || is_dependent_of(&changed, file, &cache))
            {
                pending.insert(changed, Instant::now());
            }
        }
        let mut ready = Vec::new();
        pending.retain(|path, last_save| {
            if last_save.elapsed() < DEBOUNCE {
                return true;
            }
            ready.push(path.clone());
            false
        });
        if !ready.is_empty() {
            handle_watch_events(&ready, dir, &mut cache);
            if let Err(e) = cache.save(&graph_path) {
                eprintln!("warning: failed to save graph: {e}");
            }
        }
    }

    if let Err(e) = cache.save(&graph_path) {
        eprintln!("warning: failed to save graph on shutdown: {}", e);
    }

    0
}

/// Check if a changed path is a dependent of the single watched file.
fn is_dependent_of(changed: &Path, watched: &Path, cache: &GraphCache) -> bool {
    let watched_name = watched.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let changed_name = changed.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if watched_name.is_empty() || changed_name.is_empty() {
        return false;
    }
    if let Some(entry) = cache.specs.get(changed_name) {
        return entry.dependencies.contains(&watched_name.to_string());
    }
    false
}

fn handle_watch_events(spec_events: &[PathBuf], dir: &Path, cache: &mut GraphCache) {
    let (changed, deleted, new) = classify_events(spec_events, cache);
    handle_deletions(&deleted, cache);
    handle_new_files(&new, dir, cache);
    handle_changes(&changed, dir, cache);
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
}

fn classify_events(
    spec_events: &[PathBuf],
    cache: &GraphCache,
) -> (
    HashMap<String, std::path::PathBuf>,
    HashMap<String, String>,
    HashMap<String, std::path::PathBuf>,
) {
    let mut changed_files: HashMap<String, std::path::PathBuf> = HashMap::new();
    let mut deleted_files: HashMap<String, String> = HashMap::new();
    let mut new_files: HashMap<String, std::path::PathBuf> = HashMap::new();

    for path in spec_events {
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if name.is_empty() {
            continue;
        }

        let exists = match path.try_exists() {
            Ok(exists) => exists,
            Err(e) => {
                eprintln!("watch error: {}: {e}", path.display());
                continue;
            }
        };
        if !exists {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("spec")
                .to_string();
            deleted_files.insert(name, ext);
        } else if cache.specs.contains_key(&name) {
            changed_files.insert(name, path.clone());
        } else {
            new_files.insert(name, path.clone());
        }
    }

    (changed_files, deleted_files, new_files)
}

fn handle_deletions(deleted: &HashMap<String, String>, cache: &mut GraphCache) {
    for (name, ext) in deleted {
        println!("{}deleted: {}.{}{}", RED, name, ext, RESET);
        let _ = std::io::stdout().flush();
        cache.specs.remove(name);

        let dependents: Vec<String> = cache
            .specs
            .iter()
            .filter(|(_, entry)| entry.dependencies.contains(name))
            .map(|(n, _)| n.clone())
            .collect();

        for dep_name in &dependents {
            eprintln!(
                "broken dependency: {} depends on missing spec {}",
                dep_name, name
            );
            let _ = std::io::stderr().flush();
        }
    }
}

fn handle_new_files(new: &HashMap<String, std::path::PathBuf>, dir: &Path, cache: &mut GraphCache) {
    for (name, path) in new {
        let ext = file_ext_display(path);
        println!("{}detected new file: {}.{}{}", CYAN, name, ext, RESET);
        let _ = std::io::stdout().flush();
        validate_and_cache_spec(path, name, dir, cache, false);
    }
}

fn handle_changes(
    changed: &HashMap<String, std::path::PathBuf>,
    dir: &Path,
    cache: &mut GraphCache,
) {
    for (name, path) in changed {
        let ext = file_ext_display(path);
        println!("{}changed: {}.{}{}", YELLOW, name, ext, RESET);
        let _ = std::io::stdout().flush();
        validate_and_cache_spec(path, name, dir, cache, false);

        let dependents: Vec<(String, String)> = cache
            .specs
            .iter()
            .filter(|(n, entry)| *n != name && entry.dependencies.contains(name))
            .map(|(n, entry)| (n.clone(), entry.path.clone()))
            .collect();

        for (dep_name, dep_path_str) in &dependents {
            let dep_path = if !dep_path_str.is_empty() {
                std::path::PathBuf::from(dep_path_str)
            } else {
                dir.join(format!("{}.spec", dep_name))
            };
            if dep_path.exists() {
                validate_and_cache_spec(&dep_path, dep_name, dir, cache, false);
            }
        }
    }
}

/// Perform initial validation of all specs in the directory (recursively) and build graph.
fn initial_validate(dir: &Path) -> GraphCache {
    let mut cache = GraphCache::load(&graph::graph_json_path_cwd()).unwrap_or_default();

    let all_files = match discover::discover_all_files(dir) {
        Ok(files) => files,
        Err(e) => {
            eprintln!("error: {}", e);
            return cache;
        }
    };

    for path in &all_files {
        if let Some(name) = path.file_stem().and_then(|s| s.to_str()) {
            validate_and_cache_spec(path, name, dir, &mut cache, true);
        }
    }

    cache
}

/// Validate a single spec or nfr file and update the cache.
fn validate_and_cache_spec(
    path: &Path,
    name: &str,
    dir: &Path,
    cache: &mut GraphCache,
    initial: bool,
) {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");

    let source = match io::read_file_safe(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error reading {}: {}", path.display(), e);
            return;
        }
    };

    let hash = graph::content_hash(&source);

    if ext == "nfr" {
        if !cache.is_nfr_changed(name, &hash) {
            return;
        }
        if let Some((nfr, _valid)) = validate_nfr(path, &source) {
            cache.upsert_nfr(
                name.to_string(),
                NfrCachedEntry {
                    content_hash: hash,
                    version: nfr.version.clone(),
                    constraint_count: nfr.constraints.len(),
                },
            );
        }
        return;
    }

    // Older caches could mark a mismatched declaration as valid.
    if !initial && !cache.is_changed(name, &hash) {
        return;
    }

    let entry = match parse_and_validate(path, &source, dir) {
        Some((spec, valid)) => {
            let new_behaviors = graph::compute_behaviors(&spec);
            let old_baseline = cache.resolve_baseline(name);
            let old_baseline_version = cache.resolve_baseline_version(name);
            CachedEntry {
                content_hash: hash,
                version: spec.version.clone(),
                behavior_count: spec.behaviors.len(),
                valid,
                validated_nfrs: None,
                dependencies: spec.dep_names(),
                path: path.display().to_string(),
                nfr_categories: spec.all_nfr_categories(),
                behaviors: new_behaviors,
                baseline: old_baseline,
                baseline_version: old_baseline_version,
            }
        }
        None => CachedEntry {
            content_hash: hash,
            version: String::new(),
            behavior_count: 0,
            valid: false,
            validated_nfrs: None,
            dependencies: vec![],
            path: path.display().to_string(),
            nfr_categories: vec![],
            behaviors: std::collections::HashMap::new(),
            baseline: cache.specs.get(name).and_then(|e| e.baseline.clone()),
            baseline_version: cache.resolve_baseline_version(name),
        },
    };
    cache.upsert(name.to_string(), entry);
}

/// Parse and validate a .nfr file. Returns (nfr, valid) or None on parse failure.
fn validate_nfr(path: &Path, source: &str) -> Option<(crate::model::NfrSpec, bool)> {
    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let nfr = match nfr_parser::parse_nfr(source) {
        Ok(n) => n,
        Err(errors) => {
            println!("{}\u{2717}{} {}", RED, RESET, name);
            let _ = std::io::stdout().flush();
            for e in &errors {
                eprintln!("{}: {}", path.display(), e);
            }
            return None;
        }
    };

    let valid = nfr_semantic::validate(&nfr).is_ok();
    if valid {
        display::print_nfr_success(&nfr);
    } else {
        display::print_nfr_failure(&nfr);
    }
    Some((nfr, valid))
}

/// Parse and validate a spec file. Returns (spec, valid) or None on parse failure.
fn parse_and_validate(path: &Path, source: &str, dir: &Path) -> Option<(Spec, bool)> {
    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let spec = match parser::parse(source) {
        Ok(s) => s,
        Err(errors) => {
            println!("{}\u{2717}{} {}", RED, RESET, name);
            let _ = std::io::stdout().flush();
            for e in &errors {
                eprintln!("{}: {}", path.display(), e);
            }
            return None;
        }
    };

    let result = semantic::validate_file(&spec, path);
    if let Err(errors) = &result {
        display::print_failure(&spec);
        for error in errors {
            eprintln!("{}: {error}", path.display());
        }
    } else {
        print_success_with_deps(&spec, dir);
    }
    Some((spec, result.is_ok()))
}

/// Print success with colored output and shallow 1-level dep tree (watch-specific).
fn print_success_with_deps(spec: &Spec, dir: &Path) {
    display::print_success(spec);

    if !spec.dependencies.is_empty() {
        let color = display::use_color();
        let siblings = discover::discover_specs(dir, None);
        let mut seen = HashSet::new();
        seen.insert(spec.name.clone());
        for (i, dep) in spec.dependencies.iter().enumerate() {
            let is_last = i == spec.dependencies.len() - 1;
            let connector = display::tree_connector(is_last);
            if let Some(dep_path) = siblings.get(&dep.spec_name) {
                if let Ok(dep_source) = io::read_file_safe(dep_path)
                    && let Ok(dep_spec) = parser::parse(&dep_source)
                {
                    let valid = semantic::validate_file(&dep_spec, dep_path).is_ok();
                    let mark = if color {
                        if valid {
                            format!("{}\u{2713}{}", GREEN, RESET)
                        } else {
                            format!("{}\u{2717}{}", RED, RESET)
                        }
                    } else if valid {
                        "\u{2713}".to_string()
                    } else {
                        "\u{2717}".to_string()
                    };
                    println!(
                        "{}{} {} v{} ({})",
                        connector,
                        mark,
                        dep_spec.name,
                        dep_spec.version,
                        display::behavior_count_label(dep_spec.behaviors.len()),
                    );
                }
            } else if color {
                println!(
                    "{}{}\u{2717}{} {} (unresolved)",
                    connector, RED, RESET, dep.spec_name
                );
            } else {
                println!("{}\u{2717} {} (unresolved)", connector, dep.spec_name);
            }
        }
    }
    let _ = std::io::stdout().flush();
}
