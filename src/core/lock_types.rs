use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

// Keep fields in alphabetical order to preserve the version 1 JSON layout.
#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub struct LockFile {
    #[serde(default)]
    pub benchmark_files: BTreeMap<String, LockBenchmarkFile>,
    #[serde(default)]
    pub nfrs: BTreeMap<String, LockNfr>,
    pub specs: BTreeMap<String, LockSpec>,
    pub version: u64,
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub struct LockBenchmarkFile {
    pub hash: String,
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub struct LockSpec {
    pub behaviors: Vec<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    pub hash: String,
    #[serde(default)]
    pub nfrs: Vec<String>,
    #[serde(default)]
    pub test_files: BTreeMap<String, LockTestFile>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub struct LockNfr {
    pub hash: String,
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub struct LockTestFile {
    #[serde(default)]
    pub covers: Vec<String>,
    pub hash: String,
}
