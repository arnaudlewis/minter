#[allow(dead_code)]
mod common;

use std::fs;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::{spec_with_deps_and_behaviors, spec_with_n_behaviors};

// @minter:benchmark #performance#watch-revalidation-latency

struct Watch(Child);

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn main() {
    // Five chains of four specs give three dependency edges per chain.
    let dir = tempfile::tempdir().unwrap();
    for i in 0..20 {
        let name = format!("node-{i}");
        let content = if i % 4 == 3 {
            spec_with_n_behaviors(&name, 1)
        } else {
            spec_with_deps_and_behaviors(&name, &[&format!("node-{}", i + 1)], 1)
        };
        fs::write(dir.path().join(format!("{name}.spec")), content).unwrap();
    }

    let mut watch = Watch(
        Command::new(assert_cmd::cargo::cargo_bin!("minter"))
            .current_dir(dir.path())
            .arg("watch")
            .arg(dir.path())
            .env("NO_COLOR", "1")
            .stdout(Stdio::piped())
            .spawn()
            .expect("start minter watch"),
    );
    let stdout = watch.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let wait_for = |expected: &str| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .unwrap_or_else(|| panic!("timed out waiting for {expected}"));
            let line = rx
                .recv_timeout(remaining)
                .unwrap_or_else(|e| panic!("waiting for {expected}: {e}"));
            if line.contains(expected) {
                break;
            }
        }
    };
    wait_for("watching ");

    let path = dir.path().join("node-0.spec");
    let source = fs::read_to_string(&path).unwrap();
    let mut durations = Vec::new();
    for i in 1..=20 {
        let version = format!("v1.0.{i}");
        let content = source.replacen("v1.0.0", &version, 1);
        let expected = format!("✓ node-0 {version} (1 behavior)");
        let start = Instant::now();
        fs::write(&path, content).unwrap();
        wait_for(&expected);
        durations.push(start.elapsed());
    }

    durations.sort();
    let p95 = durations[(durations.len() * 95).div_ceil(100) - 1];
    println!("watch-revalidation-latency: p95 = {p95:?} (threshold 500ms), all = {durations:?}");
    assert!(p95 < Duration::from_millis(500), "watch p95 was {p95:?}");
}
