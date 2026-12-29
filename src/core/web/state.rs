use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::core::commands::lock::{ProjectSnapshot, inspect_project, write_lock};
use crate::core::lock_types::LockFile;
use crate::core::{config, deps, discover, io, parser, validation};
use crate::model::{BehaviorCategory, ConstraintBody, NfrSpec, Spec};

// ── Public types ────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum IntegrityStatus {
    Aligned,
    Drifted,
    NoLock,
}

#[derive(Debug, Clone, Serialize)]
pub struct IntegrityInfo {
    pub specs: IntegrityStatus,
    pub nfrs: IntegrityStatus,
    pub tests: IntegrityStatus,
    pub lock_status: IntegrityStatus,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DriftDetails {
    pub modified_specs: Vec<String>,
    pub unlocked_specs: Vec<String>,
    pub modified_nfrs: Vec<String>,
    pub unlocked_nfrs: Vec<String>,
    pub modified_tests: Vec<String>,
    pub missing_tests: Vec<String>,
}

fn changed_paths<T: PartialEq>(
    locked: &BTreeMap<String, T>,
    current: &BTreeMap<String, T>,
) -> BTreeSet<String> {
    locked
        .keys()
        .chain(current.keys())
        .filter(|path| locked.get(*path) != current.get(*path))
        .cloned()
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum ValidationStatus {
    Unknown,
    Valid,
    Invalid(Vec<String>),
}

impl ValidationStatus {
    fn for_spec(spec: &Spec, path: &Path, nfrs: &HashMap<String, NfrSpec>) -> Self {
        let mut errors = Vec::new();
        if let Err(semantic) = validation::semantic::validate_file(spec, path) {
            errors.extend(semantic.into_iter().map(|error| error.to_string()));
        }
        if let Err(references) = validation::cross_validate(spec, nfrs) {
            errors.extend(references.into_iter().map(|error| error.message));
        }
        if errors.is_empty() {
            Self::Valid
        } else {
            Self::Invalid(errors)
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SpecInfo {
    pub name: String,
    pub version: String,
    pub title: String,
    pub description: String,
    pub path: PathBuf,
    pub behavior_count: usize,
    pub behaviors: Vec<BehaviorInfo>,
    pub validation_status: ValidationStatus,
    pub nfr_refs: Vec<String>,
    pub dependencies: Vec<String>,
    pub dep_errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BehaviorInfo {
    pub name: String,
    pub description: String,
    pub covered: bool,
    pub test_types: Vec<String>,
    pub category: String,
    pub nfr_refs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InvalidTagInfo {
    pub file: String,
    pub line: usize,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct NfrInfo {
    pub category: String,
    pub version: String,
    pub title: String,
    pub description: String,
    pub path: PathBuf,
    pub constraint_count: usize,
    pub constraints: Vec<NfrConstraintInfo>,
    pub validation_status: ValidationStatus,
    pub referenced_by: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NfrConstraintInfo {
    pub name: String,
    pub description: String,
    pub constraint_type: String,
    pub threshold: Option<String>,
    pub rule_text: Option<String>,
    pub violation: String,
    pub overridable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Action {
    Validate,
    DeepValidate,
    Coverage,
    Lock,
    Graph,
    Inspect,
    Format,
    Scaffold,
    Guide,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type")]
pub enum ActionResult {
    Validate {
        output: String,
        has_errors: bool,
    },
    DeepValidate {
        output: String,
        has_errors: bool,
    },
    Coverage {
        covered: usize,
        total: usize,
        percent: usize,
        uncovered_behaviors: Vec<String>,
    },
    Lock {
        success: bool,
        message: String,
    },
    Graph {
        output: String,
    },
    Inspect {
        output: String,
        behavior_count: usize,
        categories: Vec<(String, usize)>,
        dependencies: Vec<(String, String)>,
    },
    Format {
        output: String,
    },
    Scaffold {
        output: String,
    },
    Guide {
        topics: Vec<String>,
    },
}

// ── UiState ─────────────────────────────────────────────

#[derive(Serialize)]
pub struct UiState {
    #[serde(skip)]
    working_dir: PathBuf,
    specs: Vec<SpecInfo>,
    nfrs: Vec<NfrInfo>,
    nfr_count: usize,
    test_count: usize,
    coverage_covered: usize,
    coverage_total: usize,
    integrity: IntegrityInfo,
    drift: DriftDetails,
    errors: Vec<String>,
    invalid_tags: Vec<InvalidTagInfo>,
    dep_errors: Vec<String>,
}

impl UiState {
    /// Load UI state from the given working directory.
    pub fn load(working_dir: &Path) -> Self {
        let mut state = UiState {
            working_dir: working_dir.to_path_buf(),
            specs: Vec::new(),
            nfrs: Vec::new(),
            nfr_count: 0,
            test_count: 0,
            coverage_covered: 0,
            coverage_total: 0,
            integrity: IntegrityInfo {
                specs: IntegrityStatus::NoLock,
                nfrs: IntegrityStatus::NoLock,
                tests: IntegrityStatus::NoLock,
                lock_status: IntegrityStatus::NoLock,
            },
            drift: DriftDetails::default(),
            errors: Vec::new(),
            invalid_tags: Vec::new(),
            dep_errors: Vec::new(),
        };

        state.load_from_dir(working_dir);
        state
    }

    fn load_from_dir(&mut self, working_dir: &Path) {
        // Resolve config
        let config = match config::load_config(working_dir) {
            Ok(c) => c,
            Err(e) => {
                self.errors.push(e);
                return;
            }
        };

        let specs_dir = &config.specs;

        // Check if specs directory exists
        if !specs_dir.exists() {
            self.errors.push(format!(
                "specs directory '{}' not found",
                specs_dir.display()
            ));
            return;
        }

        // Discover and parse specs
        let spec_files = match discover::discover_spec_files(specs_dir) {
            Ok(files) => files,
            Err(e) => {
                self.errors.push(e);
                return;
            }
        };

        let mut parsed_specs: Vec<(
            PathBuf,
            String,
            Option<crate::model::Spec>,
            ValidationStatus,
        )> = Vec::new();
        for path in &spec_files {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown")
                .to_string();
            let source = match io::read_file_safe(path) {
                Ok(s) => s,
                Err(e) => {
                    parsed_specs.push((
                        path.clone(),
                        name,
                        None,
                        ValidationStatus::Invalid(vec![e.to_string()]),
                    ));
                    continue;
                }
            };
            match parser::parse(&source) {
                Ok(spec) => {
                    // Resolve references once the project's NFRs are loaded.
                    parsed_specs.push((
                        path.clone(),
                        spec.name.clone(),
                        Some(spec),
                        ValidationStatus::Unknown,
                    ));
                }
                Err(errors) => {
                    parsed_specs.push((
                        path.clone(),
                        name,
                        None,
                        ValidationStatus::Invalid(
                            errors.iter().map(|e| e.message.clone()).collect(),
                        ),
                    ));
                }
            }
        }

        // Discover and parse NFR files
        let nfr_files = discover::discover_nfr_files(specs_dir);
        let mut nfr_specs_map: HashMap<String, NfrSpec> = HashMap::new();
        let mut nfr_infos: Vec<NfrInfo> = Vec::new();
        for nfr_path in &nfr_files {
            match io::read_file_safe(nfr_path) {
                Ok(source) => match parser::parse_nfr(&source) {
                    Ok(nfr) => {
                        let constraints: Vec<NfrConstraintInfo> = nfr
                            .constraints
                            .iter()
                            .map(|c| {
                                let (ct, threshold, rule_text) = match &c.body {
                                    ConstraintBody::Metric {
                                        threshold_operator,
                                        threshold_value,
                                        ..
                                    } => (
                                        "metric".to_string(),
                                        Some(format!("{} {}", threshold_operator, threshold_value)),
                                        None,
                                    ),
                                    ConstraintBody::Rule { rule_text, .. } => {
                                        ("rule".to_string(), None, Some(rule_text.clone()))
                                    }
                                };
                                NfrConstraintInfo {
                                    name: c.name.clone(),
                                    description: c.description.clone(),
                                    constraint_type: ct,
                                    threshold,
                                    rule_text,
                                    violation: c.violation.clone(),
                                    overridable: c.overridable,
                                }
                            })
                            .collect();
                        let info = NfrInfo {
                            category: nfr.category.clone(),
                            version: nfr.version.clone(),
                            title: nfr.title.clone(),
                            description: nfr.description.clone(),
                            path: nfr_path.clone(),
                            constraint_count: constraints.len(),
                            constraints,
                            validation_status: match validation::validate_nfr(&nfr) {
                                Ok(()) => ValidationStatus::Valid,
                                Err(errors) => ValidationStatus::Invalid(
                                    errors.iter().map(|error| error.to_string()).collect(),
                                ),
                            },
                            referenced_by: Vec::new(), // populated after specs are parsed
                        };
                        nfr_specs_map.insert(nfr.category.clone(), nfr);
                        nfr_infos.push(info);
                    }
                    Err(errors) => {
                        let category = nfr_path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("unknown")
                            .to_string();
                        nfr_infos.push(NfrInfo {
                            category,
                            version: String::new(),
                            title: String::new(),
                            description: String::new(),
                            path: nfr_path.clone(),
                            constraint_count: 0,
                            constraints: Vec::new(),
                            validation_status: ValidationStatus::Invalid(
                                errors.iter().map(|e| e.message.clone()).collect(),
                            ),
                            referenced_by: Vec::new(),
                        });
                    }
                },
                Err(e) => {
                    let category = nfr_path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("unknown")
                        .to_string();
                    nfr_infos.push(NfrInfo {
                        category,
                        version: String::new(),
                        title: String::new(),
                        description: String::new(),
                        path: nfr_path.clone(),
                        constraint_count: 0,
                        constraints: Vec::new(),
                        validation_status: ValidationStatus::Invalid(vec![e.to_string()]),
                        referenced_by: Vec::new(),
                    });
                }
            }
        }

        let project = match inspect_project(working_dir, &config) {
            Ok(project) => project,
            Err(error) => {
                self.errors.push(error);
                return;
            }
        };
        self.load_integrity(&project);
        self.errors.extend(project.test_errors);
        self.test_count = project.test_count;
        self.invalid_tags = project
            .tag_errors
            .iter()
            .map(|e| InvalidTagInfo {
                file: e.file.display().to_string(),
                line: e.line,
                message: e.message.clone(),
            })
            .collect();

        let mut behavior_coverage: HashMap<_, BTreeSet<String>> = HashMap::new();
        for tag in project.valid_tags {
            if let Some(target) = tag.behavior_ref {
                behavior_coverage
                    .entry(target)
                    .or_default()
                    .insert(tag.tag_type);
            }
        }

        // Build spec info list
        let mut spec_infos: Vec<SpecInfo> = Vec::new();
        let mut total_behaviors: usize = 0;
        let mut covered_behaviors: usize = 0;

        for (path, name, maybe_spec, status) in &parsed_specs {
            if let Some(spec) = maybe_spec {
                let mut behaviors = Vec::new();
                for b in &spec.behaviors {
                    let test_types = behavior_coverage
                        .get(&(name.clone(), b.name.clone()))
                        .map(|types| types.iter().cloned().collect::<Vec<_>>())
                        .unwrap_or_default();
                    let covered = !test_types.is_empty();
                    let category = match b.category {
                        BehaviorCategory::HappyPath => "happy_path",
                        BehaviorCategory::ErrorCase => "error_case",
                        BehaviorCategory::EdgeCase => "edge_case",
                    }
                    .to_string();
                    let behavior_nfr_refs: Vec<String> = b
                        .nfr_refs
                        .iter()
                        .map(|r| format!("{}#{}", r.category, r.anchor))
                        .collect();
                    behaviors.push(BehaviorInfo {
                        name: b.name.clone(),
                        description: b.description.clone(),
                        covered,
                        test_types,
                        category,
                        nfr_refs: behavior_nfr_refs,
                    });
                    total_behaviors += 1;
                    if covered {
                        covered_behaviors += 1;
                    }
                }

                let nfr_refs: Vec<String> = spec
                    .nfr_refs
                    .iter()
                    .map(|r| match &r.anchor {
                        Some(anchor) => format!("{}#{}", r.category, anchor),
                        None => r.category.clone(),
                    })
                    .collect();
                let dependencies: Vec<String> = spec
                    .dependencies
                    .iter()
                    .map(|d| format!("{} >= {}", d.spec_name, d.version_constraint))
                    .collect();

                spec_infos.push(SpecInfo {
                    name: name.clone(),
                    version: spec.version.clone(),
                    title: spec.title.clone(),
                    description: spec.description.clone(),
                    path: path.clone(),
                    behavior_count: spec.behaviors.len(),
                    behaviors,
                    validation_status: ValidationStatus::for_spec(spec, path, &nfr_specs_map),
                    nfr_refs,
                    dependencies,
                    dep_errors: Vec::new(),
                });
            } else {
                // Spec failed to parse — show it with error status
                spec_infos.push(SpecInfo {
                    name: name.clone(),
                    version: String::new(),
                    title: String::new(),
                    description: String::new(),
                    path: path.clone(),
                    behavior_count: 0,
                    behaviors: Vec::new(),
                    validation_status: status.clone(),
                    nfr_refs: Vec::new(),
                    dependencies: Vec::new(),
                    dep_errors: Vec::new(),
                });
            }
        }

        spec_infos.sort_by(|a, b| a.name.cmp(&b.name));

        self.specs = spec_infos;
        self.coverage_total = total_behaviors;
        self.coverage_covered = covered_behaviors;

        // Populate referenced_by for each NFR from parsed specs
        for nfr_info in &mut nfr_infos {
            let mut referencing_specs: BTreeSet<String> = BTreeSet::new();
            for (_, _, maybe_spec, _) in &parsed_specs {
                if let Some(spec) = maybe_spec {
                    let all_cats = spec.all_nfr_categories();
                    if all_cats.contains(&nfr_info.category) {
                        referencing_specs.insert(spec.name.clone());
                    }
                }
            }
            nfr_info.referenced_by = referencing_specs.into_iter().collect();
        }
        nfr_infos.sort_by(|a, b| a.category.cmp(&b.category));
        self.nfr_count = nfr_infos.iter().map(|n| n.constraint_count).sum();
        self.nfrs = nfr_infos;

        // Check dependency structure
        self.load_dep_errors(&parsed_specs);
    }

    fn load_dep_errors(
        &mut self,
        parsed_specs: &[(
            PathBuf,
            String,
            Option<crate::model::Spec>,
            ValidationStatus,
        )],
    ) {
        let siblings: HashMap<_, _> = parsed_specs
            .iter()
            .filter_map(|(path, _, _, _)| {
                Some((path.file_stem()?.to_str()?.to_owned(), path.clone()))
            })
            .collect();

        // Resolve dependencies for each spec and store errors per-spec
        for (path, _, maybe_spec, _) in parsed_specs {
            if let Some(spec) = maybe_spec {
                if spec.dependencies.is_empty() {
                    continue;
                }
                let mut ctx = deps::ResolutionContext {
                    siblings: siblings.clone(),
                    resolved: HashMap::new(),
                    stack: vec![spec.name.clone()],
                    errors: Vec::new(),
                };
                deps::resolve_and_collect(&spec.dependencies, &mut ctx, 1);
                if !ctx.errors.is_empty() {
                    // Store errors in the corresponding SpecInfo
                    if let Some(spec_info) = self.specs.iter_mut().find(|s| s.path == *path) {
                        spec_info.dep_errors = ctx.errors.clone();
                    }
                    // Also keep in global list for backward compat
                    for err in &ctx.errors {
                        self.dep_errors.push(format!("{}: {}", spec.name, err));
                    }
                }
            }
        }
    }

    fn load_integrity(&mut self, project: &ProjectSnapshot) {
        let Ok(bytes) = std::fs::read(self.working_dir.join("minter.lock")) else {
            return;
        };
        let Ok(locked) = serde_json::from_slice::<LockFile>(&bytes) else {
            return;
        };
        let current = &project.lock;
        let drift = &mut self.drift;

        let mut tests = changed_paths(&locked.benchmark_files, &current.benchmark_files);
        for path in changed_paths(&locked.specs, &current.specs) {
            match (locked.specs.get(&path), current.specs.get(&path)) {
                (Some(before), Some(after)) => {
                    tests.extend(changed_paths(&before.test_files, &after.test_files));
                    let mut expected = before.dependencies.clone();
                    let mut actual = after.dependencies.clone();
                    expected.sort();
                    actual.sort();
                    if before.hash != after.hash
                        || before.behaviors != after.behaviors
                        || before.nfrs != after.nfrs
                        || expected != actual
                    {
                        drift.modified_specs.push(path);
                    }
                }
                (Some(before), None) => {
                    drift.modified_specs.push(path);
                    tests.extend(before.test_files.keys().cloned());
                }
                (None, Some(after)) => {
                    drift.unlocked_specs.push(path);
                    tests.extend(after.test_files.keys().cloned());
                }
                (None, None) => unreachable!(),
            }
        }
        for path in changed_paths(&locked.nfrs, &current.nfrs) {
            if locked.nfrs.contains_key(&path) {
                drift.modified_nfrs.push(path);
            } else {
                drift.unlocked_nfrs.push(path);
            }
        }
        for path in tests {
            if self.working_dir.join(&path).exists() {
                drift.modified_tests.push(path);
            } else {
                drift.missing_tests.push(path);
            }
        }

        let specs = locked.version != current.version
            || !project.spec_errors.is_empty()
            || !project.dependency_errors.is_empty()
            || !drift.modified_specs.is_empty()
            || !drift.unlocked_specs.is_empty();
        let nfrs = !project.nfr_errors.is_empty() || locked.nfrs != current.nfrs;
        let tests = !project.test_errors.is_empty()
            || !project.tag_errors.is_empty()
            || !drift.modified_tests.is_empty()
            || !drift.missing_tests.is_empty();
        let status = |drifted| {
            if drifted {
                IntegrityStatus::Drifted
            } else {
                IntegrityStatus::Aligned
            }
        };
        self.integrity = IntegrityInfo {
            specs: status(specs),
            nfrs: status(nfrs),
            tests: status(tests),
            lock_status: status(specs || nfrs || tests),
        };
    }

    // ── Accessors (test-only) ─────────────────────────────

    #[cfg(test)]
    pub(crate) fn nfr_count(&self) -> usize {
        self.nfr_count
    }

    #[cfg(test)]
    pub(crate) fn nfrs_list(&self) -> &[NfrInfo] {
        &self.nfrs
    }

    // ── Refresh ─────────────────────────────────────────

    pub fn refresh(&mut self) {
        *self = Self::load(&self.working_dir);
    }

    // ── Validation ─────────────────────────────────────

    /// Validate all specs and update their `validation_status`.
    pub fn validate_all(&mut self) {
        self.refresh();
    }

    // ── Actions ─────────────────────────────────────────

    pub fn run_action(&self, action: Action, spec_path: Option<&Path>) -> ActionResult {
        match action {
            Action::Validate => self.action_validate(spec_path, false),
            Action::DeepValidate => self.action_validate(spec_path, true),
            Action::Coverage => self.action_coverage(spec_path),
            Action::Lock => self.action_lock(),
            Action::Graph => self.action_graph(spec_path),
            Action::Inspect => self.action_inspect(spec_path),
            Action::Format => self.action_format(),
            Action::Scaffold => self.action_scaffold(),
            Action::Guide => self.action_guide(),
        }
    }

    fn action_validate(&self, spec_path: Option<&Path>, deep: bool) -> ActionResult {
        let result = |output, has_errors| {
            if deep {
                ActionResult::DeepValidate { output, has_errors }
            } else {
                ActionResult::Validate { output, has_errors }
            }
        };
        let project = Self::load(&self.working_dir);
        let selected = spec_path.map(|path| self.working_dir.join(path));
        let mut output_lines = project.errors;
        let mut has_errors = !output_lines.is_empty();

        for spec in project.specs {
            if selected.as_ref().is_some_and(|path| path != &spec.path) {
                continue;
            }
            let mut errors = match spec.validation_status {
                ValidationStatus::Invalid(messages) => messages,
                _ => Vec::new(),
            };
            if deep {
                errors.extend(spec.dep_errors);
            }
            let name = spec.name;
            if errors.is_empty() {
                let suffix = if deep { " (deep)" } else { "" };
                output_lines.push(format!("{name}: ok{suffix}"));
            } else {
                has_errors = true;
                output_lines.extend(errors.into_iter().map(|error| format!("{name}: {error}")));
            }
        }
        for nfr in project.nfrs {
            if selected.as_ref().is_some_and(|path| path != &nfr.path) {
                continue;
            }
            if let ValidationStatus::Invalid(errors) = nfr.validation_status {
                has_errors = true;
                output_lines.extend(
                    errors
                        .into_iter()
                        .map(|error| format!("{}: {error}", nfr.category)),
                );
            } else {
                output_lines.push(format!("{}: ok", nfr.category));
            }
        }
        if output_lines.is_empty() {
            return result("no matching spec or NFR files found".to_string(), true);
        }
        result(output_lines.join("\n"), has_errors)
    }

    fn action_coverage(&self, spec_path: Option<&Path>) -> ActionResult {
        // Resolve tags project-wide before filtering to a single spec.
        let project = Self::load(&self.working_dir);
        let selected = spec_path.map(|path| self.working_dir.join(path));
        let mut total = 0;
        let mut uncovered_behaviors = Vec::new();
        for spec in project.specs {
            if selected.as_ref().is_some_and(|path| path != &spec.path) {
                continue;
            }
            total += spec.behaviors.len();
            for behavior in spec.behaviors {
                if !behavior.covered {
                    uncovered_behaviors.push(behavior.name);
                }
            }
        }
        let covered = total - uncovered_behaviors.len();
        let percent = if total > 0 {
            (covered as f64 / total as f64 * 100.0) as usize
        } else {
            0
        };

        ActionResult::Coverage {
            covered,
            total,
            percent,
            uncovered_behaviors,
        }
    }

    fn action_lock(&self) -> ActionResult {
        let result = config::load_config(&self.working_dir)
            .and_then(|config| write_lock(&self.working_dir, &config));
        match result {
            Ok(()) => ActionResult::Lock {
                success: true,
                message: "lock file generated successfully".to_string(),
            },
            Err(message) => ActionResult::Lock {
                success: false,
                message,
            },
        }
    }

    fn action_graph(&self, spec_path: Option<&Path>) -> ActionResult {
        let config = match config::load_config(&self.working_dir) {
            Ok(c) => c,
            Err(e) => {
                return ActionResult::Graph { output: e };
            }
        };

        let specs_dir = &config.specs;
        if !specs_dir.exists() {
            return ActionResult::Graph {
                output: "specs directory not found".to_string(),
            };
        }

        let spec_files = if let Some(path) = spec_path {
            vec![path.to_path_buf()]
        } else {
            match discover::discover_spec_files(specs_dir) {
                Ok(files) => files,
                Err(e) => {
                    return ActionResult::Graph { output: e };
                }
            }
        };

        let mut output_lines: Vec<String> = Vec::new();
        let mut specs: Vec<(String, String, Vec<String>)> = Vec::new();

        for path in &spec_files {
            let source = match io::read_file_safe(path) {
                Ok(s) => s,
                Err(_) => continue,
            };
            if let Ok(spec) = parser::parse(&source) {
                let deps = spec.dep_names();
                specs.push((spec.name.clone(), spec.version.clone(), deps));
            }
        }

        for (name, version, deps) in &specs {
            if deps.is_empty() {
                output_lines.push(format!("{} v{}", name, version));
            } else {
                let dep_strs: Vec<String> = deps.iter().map(|d| format!("  -> {}", d)).collect();
                output_lines.push(format!("{} v{}", name, version));
                output_lines.extend(dep_strs);
            }
        }

        ActionResult::Graph {
            output: output_lines.join("\n"),
        }
    }

    fn action_inspect(&self, spec_path: Option<&Path>) -> ActionResult {
        let path = match spec_path {
            Some(p) => p.to_path_buf(),
            None => {
                return ActionResult::Inspect {
                    output: "inspect requires a selected spec".to_string(),
                    behavior_count: 0,
                    categories: Vec::new(),
                    dependencies: Vec::new(),
                };
            }
        };

        let source = match io::read_file_safe(&path) {
            Ok(s) => s,
            Err(e) => {
                return ActionResult::Inspect {
                    output: format!("error reading file: {}", e),
                    behavior_count: 0,
                    categories: Vec::new(),
                    dependencies: Vec::new(),
                };
            }
        };

        let spec = match parser::parse(&source) {
            Ok(s) => s,
            Err(errors) => {
                return ActionResult::Inspect {
                    output: errors
                        .iter()
                        .map(|e| e.to_string())
                        .collect::<Vec<_>>()
                        .join("\n"),
                    behavior_count: 0,
                    categories: Vec::new(),
                    dependencies: Vec::new(),
                };
            }
        };

        let result = crate::core::commands::inspect_core::inspect_spec(&spec);

        let mut output_lines: Vec<String> = Vec::new();
        output_lines.push(format!("{} v{}", result.name, result.version));
        output_lines.push(format!("title: {}", result.title));
        output_lines.push(format!(
            "{} {}",
            result.behavior_count,
            if result.behavior_count == 1 {
                "behavior"
            } else {
                "behaviors"
            }
        ));
        for (cat, n) in &result.categories {
            output_lines.push(format!("  {}: {}", cat, n));
        }
        if !result.dependencies.is_empty() {
            output_lines.push("dependencies:".to_string());
            for (name, ver) in &result.dependencies {
                output_lines.push(format!("  {} >= {}", name, ver));
            }
        }

        ActionResult::Inspect {
            output: output_lines.join("\n"),
            behavior_count: result.behavior_count,
            categories: result.categories,
            dependencies: result.dependencies,
        }
    }

    fn action_format(&self) -> ActionResult {
        let mut output = String::new();
        output.push_str(crate::core::content::fr_grammar());
        output.push_str("\n\n");
        output.push_str(crate::core::content::nfr_grammar());
        ActionResult::Format { output }
    }

    fn action_scaffold(&self) -> ActionResult {
        ActionResult::Scaffold {
            output: crate::core::content::fr_scaffold().to_string(),
        }
    }

    fn action_guide(&self) -> ActionResult {
        ActionResult::Guide {
            topics: crate::model::VALID_GUIDE_TOPICS
                .iter()
                .map(|s| s.to_string())
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    const VALID_SPEC_WITH_NFR: &str = "\
spec test-spec v1.0.0
title \"Test Spec\"

description
  A test spec.

motivation
  Testing.

nfr
  performance

behavior do-thing [happy_path]
  \"Do the thing\"

  given
    The system is ready

  when act

  then emits stdout
    assert output contains \"done\"
";

    const VALID_NFR: &str = "\
nfr performance v1.0.0
title \"Performance Requirements\"

description
  Defines performance constraints.

motivation
  Performance matters.


constraint api-response-time [metric]
  \"API endpoints must respond within acceptable latency bounds\"

  metric \"HTTP response time, p95\"
  threshold < 1s

  verification
    environment staging, production
    benchmark \"100 concurrent requests per endpoint\"
    pass \"p95 < threshold\"

  violation high
  overridable yes
";

    const VALID_NFR_RULE: &str = "\
nfr security v1.0.0
title \"Security Requirements\"

description
  Security constraints.

motivation
  Security matters.


constraint no-sql-injection [rule]
  \"All database queries must use parameterized statements\"

  rule
    All database access must use parameterized queries.

  verification
    static \"SAST scan for string concatenation in SQL\"

  violation critical
  overridable no
";

    fn setup_dir_with_spec_and_nfrs(
        spec_content: &str,
        nfrs: &[(&str, &str)],
    ) -> (TempDir, PathBuf) {
        let dir = TempDir::new().expect("create temp dir");
        let specs_dir = dir.path().join("specs");
        fs::create_dir_all(&specs_dir).unwrap();
        fs::write(specs_dir.join("test-spec.spec"), spec_content).unwrap();
        for (name, content) in nfrs {
            fs::write(specs_dir.join(format!("{}.nfr", name)), content).unwrap();
        }
        let dir_path = dir.path().to_path_buf();
        (dir, dir_path)
    }

    #[test]
    fn nfr_info_populated_for_valid_nfr() {
        let (_dir, path) =
            setup_dir_with_spec_and_nfrs(VALID_SPEC_WITH_NFR, &[("performance", VALID_NFR)]);
        let state = UiState::load(&path);

        let nfrs = state.nfrs_list();
        assert_eq!(nfrs.len(), 1);

        let nfr = &nfrs[0];
        assert_eq!(nfr.category, "performance");
        assert_eq!(nfr.version, "1.0.0");
        assert_eq!(nfr.title, "Performance Requirements");
        assert_eq!(nfr.description, "Defines performance constraints.");
        assert_eq!(nfr.constraint_count, 1);
        assert_eq!(nfr.validation_status, ValidationStatus::Valid);
    }

    #[test]
    fn nfr_constraint_info_metric_fields() {
        let (_dir, path) =
            setup_dir_with_spec_and_nfrs(VALID_SPEC_WITH_NFR, &[("performance", VALID_NFR)]);
        let state = UiState::load(&path);

        let nfr = &state.nfrs_list()[0];
        assert_eq!(nfr.constraints.len(), 1);

        let c = &nfr.constraints[0];
        assert_eq!(c.name, "api-response-time");
        assert_eq!(c.constraint_type, "metric");
        assert_eq!(c.threshold.as_deref(), Some("< 1s"));
        assert!(c.rule_text.is_none());
        assert_eq!(c.violation, "high");
        assert!(c.overridable);
    }

    #[test]
    fn nfr_constraint_info_rule_fields() {
        let (_dir, path) =
            setup_dir_with_spec_and_nfrs(VALID_SPEC_WITH_NFR, &[("security", VALID_NFR_RULE)]);
        let state = UiState::load(&path);

        let nfr = state
            .nfrs_list()
            .iter()
            .find(|n| n.category == "security")
            .expect("security NFR should exist");
        let c = &nfr.constraints[0];
        assert_eq!(c.name, "no-sql-injection");
        assert_eq!(c.constraint_type, "rule");
        assert!(c.threshold.is_none());
        assert_eq!(
            c.rule_text.as_deref(),
            Some("All database access must use parameterized queries.")
        );
        assert_eq!(c.violation, "critical");
        assert!(!c.overridable);
    }

    #[test]
    fn nfr_referenced_by_contains_spec_name() {
        let (_dir, path) =
            setup_dir_with_spec_and_nfrs(VALID_SPEC_WITH_NFR, &[("performance", VALID_NFR)]);
        let state = UiState::load(&path);

        let nfr = &state.nfrs_list()[0];
        assert!(nfr.referenced_by.contains(&"test-spec".to_string()));
    }

    #[test]
    fn nfr_not_referenced_has_empty_referenced_by() {
        let (_dir, path) =
            setup_dir_with_spec_and_nfrs(VALID_SPEC_WITH_NFR, &[("security", VALID_NFR_RULE)]);
        let state = UiState::load(&path);

        let nfr = state
            .nfrs_list()
            .iter()
            .find(|n| n.category == "security")
            .expect("security NFR should exist");
        assert!(nfr.referenced_by.is_empty());
    }

    #[test]
    fn nfr_count_is_sum_of_constraints() {
        let (_dir, path) = setup_dir_with_spec_and_nfrs(
            VALID_SPEC_WITH_NFR,
            &[("performance", VALID_NFR), ("security", VALID_NFR_RULE)],
        );
        let state = UiState::load(&path);

        assert_eq!(state.nfr_count(), 2);
    }

    #[test]
    fn nfr_parse_failure_produces_invalid_status() {
        let dir = TempDir::new().expect("create temp dir");
        let specs_dir = dir.path().join("specs");
        fs::create_dir_all(&specs_dir).unwrap();
        fs::write(specs_dir.join("test-spec.spec"), VALID_SPEC_WITH_NFR).unwrap();
        fs::write(specs_dir.join("performance.nfr"), "this is not valid nfr").unwrap();

        let state = UiState::load(dir.path());
        let nfrs = state.nfrs_list();
        assert_eq!(nfrs.len(), 1);
        assert!(matches!(
            nfrs[0].validation_status,
            ValidationStatus::Invalid(_)
        ));
        assert_eq!(nfrs[0].constraint_count, 0);
        assert!(nfrs[0].constraints.is_empty());
    }

    #[test]
    fn nfrs_sorted_by_category() {
        let (_dir, path) = setup_dir_with_spec_and_nfrs(
            VALID_SPEC_WITH_NFR,
            &[("security", VALID_NFR_RULE), ("performance", VALID_NFR)],
        );
        let state = UiState::load(&path);
        let nfrs = state.nfrs_list();
        assert_eq!(nfrs.len(), 2);
        assert_eq!(nfrs[0].category, "performance");
        assert_eq!(nfrs[1].category, "security");
    }

    #[test]
    fn nfrs_cleared_on_refresh() {
        let (_dir, path) =
            setup_dir_with_spec_and_nfrs(VALID_SPEC_WITH_NFR, &[("performance", VALID_NFR)]);
        let mut state = UiState::load(&path);
        assert!(!state.nfrs_list().is_empty());
        // After refresh, should reload (not be empty since files still exist)
        state.refresh();
        assert!(!state.nfrs_list().is_empty());
    }
}
