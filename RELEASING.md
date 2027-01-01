# Releasing formatparse

A version tag starts the release workflow for crates.io, PyPI and GitHub.

## Current version

The canonical version is **`0.9.0`** in the workspace [`Cargo.toml`](Cargo.toml). Member crates use `version.workspace = true`. PyPI metadata uses `dynamic = ["version"]`, so Maturin reads the workspace version when building wheels and the sdist.

Before tagging, confirm:

- `[workspace.package] version` and the `formatparse-core` dependency version in the root [`Cargo.toml`](Cargo.toml) are both **`0.9.0`**.
- [`CHANGELOG.md`](CHANGELOG.md) lists the changes for 0.9.0 under `## [0.9.0]`.
- CI on `main` is green.

If the workspace version is **already** `X.Y.Z` on `main` (for example after a merge that bumped it), you do **not** need `release.sh` to edit `Cargo.toml` again. Push the tag only (see [Tag without a version bump](#tag-without-a-version-bump) below).

## Quick release

Use the release script (from repo root, on `main`, clean working tree):

```bash
./scripts/release.sh X.Y.Z
```

Example for a patch after 0.8.0:

```bash
./scripts/release.sh 0.8.1
```

This will:

1. Update the workspace version and the `formatparse-core` dependency in `Cargo.toml`, then refresh `Cargo.lock`.
2. Commit the change.
3. Create and push a git tag `vX.Y.Z`.
4. Push `main` to `origin`.

The [Release (crates.io, PyPI and GitHub)](.github/workflows/publish.yml) workflow runs on tag push and will:

- Verify that the tag matches `v` followed by the workspace version in `Cargo.toml` before publishing to any registry.
- Run security checks, then publish **`formatparse-core`** and **`formatparse-pyo3`** to [crates.io](https://crates.io/) using the repository secret **`CARGO_REGISTRY_TOKEN`** (crates.io API token with `publish-new` / `publish-update` scopes). `formatparse-core` is published first so the path dependency in `formatparse-pyo3` resolves on the registry.
- Build one `cp311-abi3` wheel for each Linux x86-64 (manylinux2014), Windows x86-64, and Windows ARM64 target. Each wheel supports standard CPython **3.11 through 3.14** on that target.
- Build an sdist, then publish to PyPI using the `PYPI_API_TOKEN` repository secret.
- After PyPI succeeds, publish a [GitHub Release](https://github.com/eddiethedean/formatparse/releases) for the existing tag using the built-in `GITHUB_TOKEN`. Tags such as `v1.0.0-rc1` produce prereleases.

If a draft exists for that tag, the workflow publishes it with its saved title,
notes and assets. For a new release, it uses the matching `## [X.Y.Z]` section
from the tagged `CHANGELOG.md`. GitHub generates the notes if the file or
section is missing or the section is empty.

To publish macOS wheels for a version, manually run **Release (crates.io, PyPI and GitHub)**
from that version's tag with **Build and publish macOS wheels** enabled.
The run adds one universal2 wheel for Apple Silicon and Intel Macs and skips files already published.
Source installs use the interpreter-specific ABI, including on PyPy.

If the publish workflow needs a fix after a release tag already exists, run **Release
(crates.io, PyPI and GitHub)** from `main` and set **Existing release tag to build from this
workflow revision** to that tag. The workflow builds the tagged sources using the
workflow on `main`. Every publish job requires a tag matching the workspace
version. A manual run from a branch must supply an existing release tag.
Reruns leave published GitHub Releases unchanged.

To run the macOS test matrix, manually run **CI** with **Run the macOS test matrix**
enabled.

**Wheel metadata:** `[tool.maturin] compatibility = "linux"` in `pyproject.toml` sets the manylinux / auditwheel policy for **Linux** wheels built during publish. It does not restrict wheels for other platforms or local `maturin develop`.

Publish workflows install **`maturin>=1.13.3,<2.0`** (see `pyproject.toml` `[build-system].requires`). Do not set `[tool.maturin] python-source` to the repo root for this layout: `maturin sdist` then expects a Python tree named `_formatparse` at the workspace root, which this PyO3-only crate never ships in git.

## Tag without a version bump

Use this when `Cargo.toml` already has `[workspace.package] version = "X.Y.Z"` and you only need to publish:

```bash
git tag -a vX.Y.Z -m "Release X.Y.Z"
git push origin vX.Y.Z
```

The publish workflow runs on the tag push.

## Manual release

1. **Bump `[workspace.package] version` in the root `Cargo.toml`** and the matching **`[workspace.dependencies] formatparse-core` version** (required for `cargo publish` of `formatparse-pyo3`).
2. **Refresh `Cargo.lock`** with `cargo metadata --format-version 1 > /dev/null` and update `CHANGELOG.md` and `RELEASING.md` for the new version.
3. **Commit:** `git add Cargo.toml Cargo.lock CHANGELOG.md RELEASING.md && git commit -m "Bump version to X.Y.Z"`
4. **Tag and push:**
   ```bash
   git tag -a vX.Y.Z -m "Release X.Y.Z"
   git push origin main
   git push origin vX.Y.Z
   ```
5. Check the release workflow in Actions and verify the published GitHub Release for `vX.Y.Z`.

## Version numbering

Before 1.0, Cargo treats a change from 0.8.x to 0.9.x as incompatible. Version 0.9.0
keeps Rust consumers that require `formatparse-core = "0.8"` on the 0.8.x line
because the [public regex return types changed](formatparse-core/README.md#upgrading-from-08).

From 1.0 onward, follow the [Semantic Versioning](https://semver.org/) rules below.

- **MAJOR** — incompatible API changes
- **MINOR** — backwards-compatible functionality
- **PATCH** — backwards-compatible bug fixes

## Troubleshooting

- **Version already exists on PyPI or crates.io:** bump the workspace version and re-tag (never reuse a published version).
- **crates.io publish fails on `formatparse-pyo3`:** ensure `formatparse-core` for that version published successfully first; confirm `CARGO_REGISTRY_TOKEN` has the required scopes and the crate names are not owned by another account.
- **Workflow fails:** inspect the Actions tab; common issues are missing Python on a new runner image or transient PyPI/network errors.
- **Tag already exists locally:** `git tag -d vX.Y.Z` then recreate, or choose a new patch version.
- **Tag already on remote:** coordinate with maintainers before force-deleting remote tags.
