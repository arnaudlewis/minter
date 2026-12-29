use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::path::Path;

use super::coverage::{
    TagError, ValidTag, build_behavior_index, build_nfr_index, scan_tagged_files, validate_tags,
};
use super::validate_core::{validate_nfr, validate_spec_file};
use crate::core::config::ProjectConfig;
use crate::core::graph::cache::content_hash;
use crate::core::lock_types::{LockBenchmarkFile, LockFile, LockNfr, LockSpec, LockTestFile};
use crate::core::{discover, io};
use crate::model::{NfrSpec, Spec};

pub fn run_lock(config: &ProjectConfig) -> i32 {
    let result = std::env::current_dir()
        .map_err(|e| format!("cannot determine working directory: {e}"))
        .and_then(|cwd| write_lock(&cwd, config));
    match result {
        Ok(()) => {
            println!("lock: minter.lock written");
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

pub(crate) fn write_lock(cwd: &Path, config: &ProjectConfig) -> Result<(), String> {
    let project = inspect_project(cwd, config)?;
    let mut errors = project.spec_errors;
    errors.extend(project.nfr_errors);
    errors.extend(project.dependency_errors);
    errors.extend(project.test_errors);
    errors.extend(project.tag_errors.iter().map(ToString::to_string));
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }

    let json = serde_json::to_vec_pretty(&project.lock)
        .map_err(|e| format!("failed to serialize lock file: {e}"))?;
    let tmp = cwd.join(format!("minter.lock.{}.tmp", std::process::id()));
    let mut file = std::fs::File::create_new(&tmp)
        .map_err(|e| format!("failed to create temporary lock file: {e}"))?;
    let written = file.write_all(&json);
    drop(file);
    written
        .and_then(|_| std::fs::rename(&tmp, cwd.join("minter.lock")))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("failed to write lock file: {e}")
        })
}

/// Keep validation failures by check so CI can report all of them in one pass.
/// Only write_lock may persist the snapshot, after checking every group.
pub(crate) struct ProjectSnapshot {
    pub lock: LockFile,
    pub spec_names: BTreeMap<String, String>,
    pub spec_errors: Vec<String>,
    pub nfr_errors: Vec<String>,
    pub dependency_errors: Vec<String>,
    pub test_errors: Vec<String>,
    pub tag_errors: Vec<TagError>,
    pub valid_tags: Vec<ValidTag>,
    pub test_count: usize,
}

pub(crate) fn inspect_project(
    cwd: &Path,
    config: &ProjectConfig,
) -> Result<ProjectSnapshot, String> {
    let files = discover::discover_spec_files(&config.specs)?;
    let mut project = ProjectSnapshot {
        lock: LockFile {
            version: 1,
            specs: BTreeMap::new(),
            nfrs: BTreeMap::new(),
            benchmark_files: BTreeMap::new(),
        },
        spec_names: BTreeMap::new(),
        spec_errors: vec![],
        nfr_errors: vec![],
        dependency_errors: vec![],
        test_errors: vec![],
        tag_errors: vec![],
        valid_tags: vec![],
        test_count: 0,
    };
    if files.is_empty() {
        project
            .spec_errors
            .push(format!("no spec files found in {}", config.specs.display()));
    }

    let mut nfrs = HashMap::new();
    for path in discover::discover_nfr_files(&config.specs) {
        let rel = io::make_relative(&path, cwd);
        let source = match io::read_file_safe(&path) {
            Ok(source) => source,
            Err(e) => {
                project.nfr_errors.push(format!("cannot read {rel}: {e}"));
                continue;
            }
        };
        let result = validate_nfr(&source);
        project
            .nfr_errors
            .extend(result.parse_errors.iter().map(|e| format!("{rel}: {e}")));
        project
            .nfr_errors
            .extend(result.semantic_errors.iter().map(|e| format!("{rel}: {e}")));
        if let Some(nfr) = result.nfr {
            let category = nfr.category.clone();
            if nfrs.insert(category.clone(), nfr).is_some() {
                project
                    .nfr_errors
                    .push(format!("{rel}: duplicate NFR category '{category}'"));
            }
        }
        project.lock.nfrs.insert(
            rel,
            LockNfr {
                hash: content_hash(&source),
            },
        );
    }

    let siblings: HashMap<_, _> = files
        .iter()
        .filter_map(|path| Some((path.file_stem()?.to_str()?.to_owned(), path.clone())))
        .collect();
    let mut specs = Vec::new();
    let mut paths = HashMap::new();
    for path in files {
        let rel = io::make_relative(&path, cwd);
        let source = match io::read_file_safe(&path) {
            Ok(source) => source,
            Err(e) => {
                project.spec_errors.push(format!("cannot read {rel}: {e}"));
                continue;
            }
        };
        let result = validate_spec_file(&source, &path, Some(&siblings), Some(&nfrs));
        project
            .spec_errors
            .extend(result.parse_errors.iter().map(|e| format!("{rel}: {e}")));
        project
            .spec_errors
            .extend(result.semantic_errors.iter().map(|e| format!("{rel}: {e}")));
        project
            .spec_errors
            .extend(result.crossref_errors.iter().map(|e| format!("{rel}: {e}")));
        project
            .dependency_errors
            .extend(result.dep_errors.iter().map(|e| format!("{rel}: {e}")));
        let Some(spec) = result.spec else { continue };
        paths
            .entry(spec.name.clone())
            .and_modify(|p| *p = None)
            .or_insert(Some(rel.clone()));
        let dependencies = spec
            .dep_names()
            .iter()
            .filter_map(|name| siblings.get(name).map(|p| io::make_relative(p, cwd)))
            .collect();
        project.spec_names.insert(rel.clone(), spec.name.clone());
        project.lock.specs.insert(
            rel,
            LockSpec {
                behaviors: spec.behaviors.iter().map(|b| b.name.clone()).collect(),
                dependencies,
                hash: content_hash(&source),
                nfrs: nfr_references(&spec),
                test_files: BTreeMap::new(),
            },
        );
        specs.push((spec.name.clone(), spec));
    }

    project.map_tests(cwd, config, &specs, &paths, &nfrs);
    Ok(project)
}

fn nfr_references(spec: &Spec) -> Vec<String> {
    let mut refs = BTreeSet::new();
    for r in &spec.nfr_refs {
        if let Some(anchor) = &r.anchor {
            refs.insert(format!("{}#{anchor}", r.category));
        }
    }
    for r in spec.behaviors.iter().flat_map(|b| &b.nfr_refs) {
        refs.insert(format!("{}#{}", r.category, r.anchor));
    }
    refs.into_iter().collect()
}

impl ProjectSnapshot {
    fn map_tests(
        &mut self,
        cwd: &Path,
        config: &ProjectConfig,
        specs: &[(String, Spec)],
        paths: &HashMap<String, Option<String>>,
        nfrs: &HashMap<String, NfrSpec>,
    ) {
        let mut hashes = HashMap::new();
        let tags = scan_tagged_files(
            &config.tests,
            |path, text| {
                hashes.insert(path.to_owned(), content_hash(text));
            },
            |e| self.test_errors.push(e),
        );
        self.test_errors.sort();
        let (valid, errors, _) = validate_tags(
            &tags,
            &build_behavior_index(specs),
            &build_nfr_index(nfrs),
            specs,
        );
        self.test_count = tags
            .iter()
            .filter(|t| !t.tag_type.is_empty() && !t.ids.is_empty())
            .count();
        self.tag_errors = errors;
        for tag in valid {
            let rel = io::make_relative(&tag.file, cwd);
            let hash = &hashes[&tag.file];
            if let Some((name, behavior)) = &tag.behavior_ref {
                let Some(path) = &paths[name] else {
                    self.tag_errors.push(TagError {
                        file: tag.file,
                        line: tag.line,
                        message: format!("ambiguous spec name '{name}'"),
                    });
                    continue;
                };
                let spec = self.lock.specs.get_mut(path).expect("validated spec");
                let test = spec.test_files.entry(rel).or_insert_with(|| LockTestFile {
                    hash: hash.clone(),
                    covers: Vec::new(),
                });
                test.covers.push(behavior.clone());
            } else {
                self.lock
                    .benchmark_files
                    .entry(rel)
                    .or_insert_with(|| LockBenchmarkFile { hash: hash.clone() });
            }
            self.valid_tags.push(tag);
        }
        self.tag_errors
            .sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
        for spec in self.lock.specs.values_mut() {
            for test in spec.test_files.values_mut() {
                test.covers.sort();
                test.covers.dedup();
            }
        }
    }
}
