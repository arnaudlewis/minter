# Lock and CI

How `minter.lock` works, what `minter ci` checks, and how to wire it into your CI pipeline.

---

## minter.lock

`minter.lock` is an integrity snapshot of your spec project. Generate it with:

```bash
minter lock
```

### What it captures

- SHA-256 hash of every `.spec` file
- SHA-256 hash of every `.nfr` file
- SHA-256 hash of every test file containing `@minter` tags
- Behavior-to-test mapping (which tests cover which behaviors)
- Benchmark file hashes (for NFR constraint coverage)

### When to regenerate

Regenerate after modifying any `.spec`, `.nfr`, or tagged test file, after adding or removing spec or test files, and before committing. The dashboard header shows lock drift with a Regenerate button and a tooltip listing the drifted files.

The CLI and dashboard validate specs, dependency versions, NFRs, references and tags before writing a temporary file and renaming it to `minter.lock`. If validation fails, both preserve the previous lock. Fix the reported problem before retrying.

A lock can record a project with no tests. CI still requires a test tag for every behavior. A tag links a test to a behavior. Run the test suite separately to verify that the tests pass.

### Upgrading from 2.2.0

In 2.2.0, `lock`, `ci` and the dashboard could accept a dependency by its declared name even when `validate --deep` could not find the file. Minter now requires the filename and declaration to agree. For example, `depends on user-auth >= 1.0.0` requires `user-auth.spec` to declare `spec user-auth`.

Run `minter validate specs/` before updating the lock. Rename a mismatched file to match its declaration. If you keep the filename, update the declaration, dependent specs and qualified test tags instead. Review the changes, run `minter lock` and verify the result with `minter ci`.

Both commands reject files over 10 MiB (10,485,760 bytes) in the test directories before reading their contents. Move large fixtures outside those directories. A failed check leaves the previous lock intact.

### Commit the lock file

Commit `minter.lock` alongside your specs. This lets CI verify integrity against the exact state you committed.

Do **not** commit `.minter/` (the graph cache directory). Add it to `.gitignore`.

---

## minter ci

`minter ci` runs six checks against the lock file. All six must pass for exit 0.

```bash
minter ci
```

### The six checks

| # | Check | What it verifies |
|---|-------|------------------|
| 1 | Spec integrity | Specs and NFR references are valid. Spec hashes and behavior lists match the lock |
| 2 | NFR integrity | NFRs are valid and their hashes match the lock |
| 3 | Dependency structure | Dependencies satisfy their version requirements and match the locked edges |
| 4 | Test integrity | Test and benchmark hashes and behavior mappings match the lock |
| 5 | Coverage | Every behavior has a tag that resolves to its own spec |
| 6 | Orphan detection | Each tag resolves unambiguously to a behavior or benchmark constraint |

If two specs declare the same behavior, qualify the tag with the spec name. For example, `@minter:e2e guide-command/guide-unknown-topic` covers only that spec. Custom types such as `@minter:smoke` follow the same rules as `unit` and `e2e`. A file containing both a behavior tag and a benchmark tag appears in both sections of the lock.

### What each failure means

| Failure | Cause |
|---------|-------|
| Spec/NFR integrity | A spec, NFR or reference is invalid or differs from the lock |
| Dependency structure | Missing or incompatible dependency version |
| Test integrity | A file or its association with a behavior or benchmark changed |
| Coverage | Behaviors without `@minter`-tagged tests |
| Orphan detection | A tag is invalid, ambiguous or references a missing target |

| Exit code | Meaning |
|-----------|---------|
| `0` | All six checks pass |
| `1` | One or more checks failed |

---

## GitHub Actions

```yaml
name: Spec Integrity

on:
  push:
    branches: [main]
  pull_request:

jobs:
  minter:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - name: Install minter
        run: |
          curl -L https://github.com/arnaudlewis/minter/releases/latest/download/minter-x86_64-unknown-linux-gnu.tar.gz \
            | tar -xz -C /usr/local/bin

      - name: Verify integrity
        run: minter ci
```

The workflow verifies that the committed `minter.lock` matches the current state of specs, NFR files, and tagged tests. If any file drifted — spec modified, test added, behavior renamed — CI fails.

---

## Typical pre-commit flow

```bash
# After editing specs or tests:
minter lock    # regenerate
minter ci      # verify — should exit 0
git add minter.lock
git commit
```

If `minter ci` fails, check the reported files and references. Review changes to specs and test mappings before approving a new lock.

---

## Lock and the dashboard

The dashboard header shows lock status at a glance:

- **Aligned** means the lock matches the current files and mappings.
- **Drifted** indicates a difference or validation error. Hover over the status to see affected files.
- **Regenerate** runs the same checks as `minter lock` before updating the snapshot.

---

See also:
- [coverage.md](coverage.md) — `@minter` tag format and the coverage check
- [configuration.md](configuration.md) — configuring specs and test directories
- [cli-reference.md](cli-reference.md#lock) — `minter lock` and `minter ci` flags
