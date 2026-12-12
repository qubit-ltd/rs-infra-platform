// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Stable source snapshots with recursive Cargo path dependencies and file
//! manifests.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::VecDeque;
use std::fs;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use cap_fs_ext::DirExt;
use cap_std::fs::Dir;
use sha2::Digest;
use sha2::Sha256;

use crate::run_store::read_nofollow;
use crate::run_store::secure_dir;

mod snapshot_entry;
mod snapshot_state;

pub(crate) use self::snapshot_entry::SnapshotEntry;
pub(crate) use self::snapshot_state::Snapshot;

const SNAPSHOT_MARKER: &str = ".rs-infra-platform-snapshot";

/// Finds the project and recursively referenced local Cargo workspace roots.
///
/// # Parameters
///
/// * `project` is the Cargo project whose local workspace roots are discovered.
///
/// # Returns
///
/// The non-nested canonical roots that must be captured together.
///
/// # Errors
///
/// Returns an error if a manifest or dependency path cannot be read, parsed, or
/// resolved.
fn discover_roots(project: &Path) -> Result<Vec<PathBuf>> {
    ensure!(project.join("Cargo.toml").is_file(), "source project has no Cargo.toml");
    let mut visited = BTreeSet::new();
    let mut queue = vec![project.to_owned()];
    // Cargo workspace inheritance may refer to dependencies declared in an
    // ancestor manifest.
    for parent in project.ancestors().skip(1) {
        let manifest = parent.join("Cargo.toml");
        if manifest.is_file() {
            let value: toml::Value = toml::from_str(&fs::read_to_string(&manifest)?)?;
            if value.get("workspace").is_some() {
                queue.push(parent.to_owned());
                break;
            }
        }
    }
    while let Some(root) = queue.pop() {
        let root = root.canonicalize().context("resolve Cargo path dependency")?;
        if !visited.insert(root.clone()) {
            continue;
        }
        let path = root.join("Cargo.toml");
        let value: toml::Value = toml::from_str(
            &fs::read_to_string(&path).with_context(|| format!("read dependency manifest {}", path.display()))?,
        )?;
        collect_dependency_paths(&value, &root, &mut queue)?;
        if let Some(workspace) = value.get("workspace") {
            for path in workspace
                .get("default-members")
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(toml::Value::as_str)
            {
                validate_dependency_path(path)?;
            }
            let excluded: Vec<_> = workspace
                .get("exclude")
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(toml::Value::as_str)
                .map(glob::Pattern::new)
                .collect::<std::result::Result<_, _>>()?;
            for member in workspace
                .get("members")
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(toml::Value::as_str)
            {
                validate_dependency_path(member)?;
                let pattern = root.join(member);
                for member in glob::glob(pattern.to_str().context("workspace member glob is not UTF8")?)? {
                    let member = member?;
                    let relative = member.strip_prefix(&root)?;
                    if excluded.iter().any(|pattern| pattern.matches_path(relative)) {
                        continue;
                    }
                    ensure!(
                        member.join("Cargo.toml").is_file(),
                        "workspace member has no Cargo.toml: {}",
                        member.display()
                    );
                    queue.push(member);
                }
            }
        }
        if let Some(workspace) = value
            .get("package")
            .and_then(|value| value.get("workspace"))
            .and_then(toml::Value::as_str)
        {
            validate_dependency_path(workspace)?;
            queue.push(root.join(workspace));
        }
    }
    // A workspace root already contains its member crates; avoid copying nested
    // trees twice.
    let all: Vec<_> = visited.into_iter().collect();
    Ok(all
        .iter()
        .filter(|root| !all.iter().any(|other| other != *root && root.starts_with(other)))
        .cloned()
        .collect())
}

/// Appends local path dependencies found recursively in a parsed manifest
/// value.
///
/// # Parameters
///
/// * `value` is the parsed manifest subtree to inspect.
/// * `root` is the directory against which relative dependency paths are
///   resolved.
/// * `output` receives each discovered dependency path for later traversal.
///
/// # Errors
///
/// Returns an error when a discovered dependency path is absolute or
/// host-incompatible.
fn collect_dependency_paths(value: &toml::Value, root: &Path, output: &mut Vec<PathBuf>) -> Result<()> {
    let Some(table) = value.as_table() else {
        return Ok(());
    };
    for (key, value) in table {
        if matches!(
            key.as_str(),
            "dependencies" | "dev-dependencies" | "build-dependencies" | "replace"
        ) {
            if let Some(dependencies) = value.as_table() {
                for dependency in dependencies.values() {
                    if let Some(path) = dependency.get("path").and_then(toml::Value::as_str) {
                        validate_dependency_path(path)?;
                        output.push(root.join(path));
                    }
                }
            }
        } else if key == "patch" {
            if let Some(registries) = value.as_table() {
                for dependencies in registries.values().filter_map(toml::Value::as_table) {
                    for dependency in dependencies.values() {
                        if let Some(path) = dependency.get("path").and_then(toml::Value::as_str) {
                            validate_dependency_path(path)?;
                            output.push(root.join(path));
                        }
                    }
                }
            }
        } else {
            collect_dependency_paths(value, root, output)?;
        }
    }
    Ok(())
}

/// Rejects absolute or host-incompatible Cargo path declarations.
///
/// # Parameters
///
/// * `path` is the manifest path declaration to validate.
///
/// # Errors
///
/// Returns an error when `path` is absolute or uses incompatible separators.
fn validate_dependency_path(path: &str) -> Result<()> {
    ensure!(
        portable_relative_path(Path::new(path)),
        "absolute Cargo path dependency or incompatible path separators are unsupported: {path}"
    );
    Ok(())
}

/// Ensures every captured symlink chain resolves within manifested inputs.
///
/// # Parameters
///
/// * `entries` is the complete captured manifest whose links must be checked.
///
/// # Errors
///
/// Returns an error for escaping, incomplete, cyclic, or unsupported link
/// chains.
fn validate_symlink_targets(entries: &[SnapshotEntry]) -> Result<()> {
    let paths: BTreeSet<_> = entries.iter().map(|entry| entry.relative_path.as_path()).collect();
    let links: BTreeMap<_, _> = entries
        .iter()
        .filter_map(|entry| {
            entry
                .symlink_target
                .as_deref()
                .map(|target| (entry.relative_path.as_path(), target))
        })
        .collect();
    let directories: BTreeSet<_> = entries
        .iter()
        .flat_map(|entry| entry.relative_path.parent().into_iter().flat_map(Path::ancestors))
        .collect();
    for entry in entries.iter().filter(|entry| entry.symlink_target.is_some()) {
        let target = entry.symlink_target.as_deref().context("missing symlink target")?;
        let mut pending = symlink_components(target, &entry.relative_path)?;
        let mut resolved = entry
            .relative_path
            .parent()
            .context("symlink has no parent")?
            .to_owned();
        let mut traversed = 0;
        while let Some(component) = pending.pop_front() {
            match Path::new(&component)
                .components()
                .next()
                .context("empty symlink component")?
            {
                Component::CurDir => {}
                Component::ParentDir => ensure!(
                    resolved.pop(),
                    "symlink escapes snapshot: {}",
                    entry.relative_path.display()
                ),
                Component::Normal(name) => {
                    resolved.push(name);
                    if let Some(target) = links.get(resolved.as_path()) {
                        traversed += 1;
                        ensure!(
                            traversed <= 40,
                            "symlink cycle or chain exceeds 40 links: {}",
                            entry.relative_path.display()
                        );
                        let mut expansion = symlink_components(target, &entry.relative_path)?;
                        expansion.append(&mut pending);
                        pending = expansion;
                        resolved.pop();
                    } else if !pending.is_empty() {
                        ensure!(
                            directories.contains(resolved.as_path()),
                            "symlink target directory is not included in snapshot: {}",
                            entry.relative_path.display()
                        );
                    }
                }
                Component::RootDir | Component::Prefix(_) => bail!(
                    "absolute symlink target is unsupported: {}",
                    entry.relative_path.display()
                ),
            }
        }
        ensure!(
            paths.contains(resolved.as_path()) || directories.contains(resolved.as_path()),
            "symlink target is not included in snapshot: {}",
            entry.relative_path.display()
        );
    }
    Ok(())
}

/// Converts a safe relative symlink target into components for chain traversal.
///
/// # Parameters
///
/// * `target` is the relative link target to split.
/// * `link` identifies the link for contextual error messages.
///
/// # Returns
///
/// The target's path components in traversal order.
///
/// # Errors
///
/// Returns an error when the target is empty, absolute, or host-incompatible.
fn symlink_components(target: &Path, link: &Path) -> Result<VecDeque<std::ffi::OsString>> {
    ensure!(
        !target.as_os_str().is_empty() && portable_relative_path(target),
        "absolute symlink target or incompatible path separators are unsupported: {} -> {}",
        link.display(),
        target.display()
    );
    Ok(target
        .components()
        .map(|component| component.as_os_str().to_owned())
        .collect())
}

/// Checks that a path is relative and uses separators portable to this host.
///
/// # Parameters
///
/// * `path` is the path to check.
///
/// # Returns
///
/// `true` when `path` is relative and contains no host-incompatible separators.
#[must_use]
#[inline]
fn portable_relative_path(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    let foreign_absolute = raw.starts_with('\\') || raw.as_bytes().get(1) == Some(&b':');
    let foreign_separator = cfg!(not(windows)) && raw.contains('\\');
    !foreign_absolute
        && !foreign_separator
        && path
            .components()
            .all(|component| !matches!(component, Component::RootDir | Component::Prefix(_)))
}

/// Finds the shared filesystem ancestor used to preserve dependency layout.
///
/// # Parameters
///
/// * `roots` contains the canonical source roots whose shared ancestor is
///   needed.
///
/// # Returns
///
/// The deepest filesystem path that is an ancestor of every root.
///
/// # Errors
///
/// Returns an error when no root is provided or the roots have no shared
/// ancestor.
fn common_ancestor(roots: &[PathBuf]) -> Result<PathBuf> {
    let mut common = roots.first().context("no source roots")?.clone();
    while !roots.iter().all(|root| root.starts_with(&common)) {
        ensure!(common.pop(), "path dependencies do not share a filesystem root");
    }
    Ok(common)
}

/// Collects tracked, untracked, nonignored, and explicitly requested source
/// inputs.
///
/// # Parameters
///
/// * `roots` contains the project and recursively discovered dependency roots.
/// * `project` is the project root used to resolve explicitly selected data.
/// * `common` is the shared layout root used to key captured paths.
/// * `data` lists extra project-relative files or directories to include.
///
/// # Returns
///
/// A map from snapshot-relative paths to their original source paths.
///
/// # Errors
///
/// Returns an error when Git paths, selected data, or filesystem inputs are
/// unsafe or unreadable.
fn inputs(roots: &[PathBuf], project: &Path, common: &Path, data: &[PathBuf]) -> Result<BTreeMap<PathBuf, PathBuf>> {
    let mut result = BTreeMap::new();
    for root in roots {
        let git = Command::new("git")
            .arg("-C")
            .arg(root)
            .args([
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
                "--",
                ".",
            ])
            .output();
        if let Ok(output) = git
            && output.status.success()
        {
            for bytes in output.stdout.split(|byte| *byte == 0).filter(|bytes| !bytes.is_empty()) {
                #[cfg(unix)]
                let relative = {
                    use std::os::unix::ffi::OsStrExt;
                    PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
                };
                #[cfg(not(unix))]
                let relative = PathBuf::from(
                    std::str::from_utf8(bytes).context("non-UTF8 Git path cannot be represented on this host")?,
                );
                if excluded(&relative) {
                    continue;
                }
                let source = root.join(&relative);
                match fs::symlink_metadata(&source) {
                    Ok(metadata) if metadata.is_file() || metadata.file_type().is_symlink() => {
                        result.insert(source.strip_prefix(common)?.to_owned(), source);
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
        } else {
            collect_tree(root, common, &mut result)?;
        }
    }
    for relative in data {
        ensure!(
            !relative.as_os_str().is_empty()
                && relative
                    .components()
                    .all(|component| matches!(component, Component::Normal(_)))
                && !excluded(relative),
            "explicit data must be a safe project-relative input: {}",
            relative.display()
        );
        collect_tree(&project.join(relative), common, &mut result)?;
    }
    Ok(result)
}

/// Identifies repository metadata and build output excluded from snapshots.
///
/// # Parameters
///
/// * `path` is the path relative to a captured root.
///
/// # Returns
///
/// `true` when the path includes a `.git` or `target` component.
#[must_use]
#[inline]
fn excluded(path: &Path) -> bool {
    path.components()
        .any(|component| matches!(component, Component::Normal(name) if name == ".git" || name == "target"))
}

/// Returns whether every path component is a normal relative component.
///
/// # Parameters
///
/// * `path` is the path to check.
///
/// # Returns
///
/// `true` when `path` is nonempty and contains only normal components.
#[must_use]
#[inline]
fn safe_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

/// Opens a path's parent beneath a capability directory without following
/// links.
///
/// # Parameters
///
/// * `root` is the capability directory that bounds traversal.
/// * `path` is the safe relative input whose parent must be opened.
/// * `create` controls whether missing parent directories are created.
///
/// # Returns
///
/// A capability handle for the input's parent directory.
///
/// # Errors
///
/// Returns an error for an unsafe path or failed directory operation.
fn relative_parent(root: &Dir, path: &Path, create: bool) -> Result<Dir> {
    ensure!(safe_relative(path), "unsafe snapshot input path");
    let mut parent = root.try_clone()?;
    for component in path.parent().context("input has no parent")?.components() {
        let Component::Normal(name) = component else {
            bail!("unsafe snapshot parent");
        };
        if create {
            match parent.create_dir(name) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        parent = parent.open_dir_nofollow(name)?;
    }
    Ok(parent)
}

/// Recursively adds regular files and symlinks beneath an explicitly selected
/// tree.
///
/// # Parameters
///
/// * `source` is the file or directory to add.
/// * `common` is the root used to derive snapshot-relative paths.
/// * `output` receives each eligible source path keyed by its relative path.
///
/// # Errors
///
/// Returns an error for unsupported special files or failed filesystem
/// operations.
fn collect_tree(source: &Path, common: &Path, output: &mut BTreeMap<PathBuf, PathBuf>) -> Result<()> {
    let relative = source.strip_prefix(common)?;
    if excluded(relative) {
        return Ok(());
    }
    let parent = secure_dir(source.parent().context("source path has no parent")?, false)?;
    let name = source.file_name().context("source path has no name")?;
    let metadata = parent.symlink_metadata(name)?;
    if metadata.is_file() || metadata.file_type().is_symlink() {
        output.insert(relative.to_owned(), source.to_owned());
    } else if metadata.is_dir() {
        let directory = parent.open_dir_nofollow(name)?;
        for entry in directory.entries()? {
            collect_tree(&source.join(entry?.file_name()), common, output)?;
        }
    } else {
        bail!("unsupported special source input: {}", source.display());
    }
    Ok(())
}

/// Captures content, link target, and executable metadata for each input.
///
/// # Parameters
///
/// * `inputs` maps snapshot-relative paths to their original source paths.
///
/// # Returns
///
/// The stable manifest entries corresponding to the inputs.
///
/// # Errors
///
/// Returns an error when an input cannot be safely read or described.
fn manifest(inputs: &BTreeMap<PathBuf, PathBuf>) -> Result<Vec<SnapshotEntry>> {
    inputs
        .iter()
        .map(|(relative, source)| {
            let parent = secure_dir(source.parent().context("source has no parent")?, false)?;
            let name = source
                .file_name()
                .context("source has no name")?
                .to_str()
                .context("source file name is not UTF8")?;
            describe(&parent, name, relative)
        })
        .collect()
}

/// Rewrites captured absolute links to relative snapshot paths and validates
/// them.
///
/// # Parameters
///
/// * `source` is the manifest captured from the original files.
/// * `roots` contains the captured source roots allowed as absolute link
///   targets.
/// * `common` is the shared layout root used to map targets into the snapshot.
///
/// # Returns
///
/// A validated manifest with captured absolute links rewritten as relative
/// links.
///
/// # Errors
///
/// Returns an error for uncaptured, external, cyclic, or unsafe symlink
/// targets.
fn relocated_manifest(source: &[SnapshotEntry], roots: &[PathBuf], common: &Path) -> Result<Vec<SnapshotEntry>> {
    let captured: BTreeSet<_> = source
        .iter()
        .flat_map(|entry| entry.relative_path.ancestors().map(Path::to_owned))
        .collect();
    let mut output = source.to_vec();
    for entry in &mut output {
        let Some(target) = entry.symlink_target.as_deref().filter(|target| target.is_absolute()) else {
            continue;
        };
        let resolved = target.canonicalize().with_context(|| {
            format!(
                "cannot resolve absolute symlink target (missing or cyclic): {}",
                entry.relative_path.display()
            )
        })?;
        ensure!(
            roots.iter().any(|root| resolved.starts_with(root)),
            "external absolute symlink target is not captured: {} -> {}",
            entry.relative_path.display(),
            target.display()
        );
        let mapped = resolved
            .strip_prefix(common)
            .context("absolute symlink target is outside the captured source layout")?;
        ensure!(
            captured.contains(mapped),
            "absolute symlink target is not included in snapshot: {} -> {}",
            entry.relative_path.display(),
            target.display()
        );
        let parent = entry.relative_path.parent().context("symlink input has no parent")?;
        let relative = relative_link_target(parent, mapped);
        entry.digest = hex_digest(&serde_json::to_vec(&relative)?);
        entry.symlink_target = Some(relative);
    }
    validate_symlink_targets(&output)?;
    Ok(output)
}

/// Builds the relative path from a link's parent to its mapped snapshot target.
///
/// # Parameters
///
/// * `parent` is the link's directory within the snapshot.
/// * `target` is the mapped target path within the snapshot.
///
/// # Returns
///
/// The relative path from `parent` to `target`.
#[must_use]
fn relative_link_target(parent: &Path, target: &Path) -> PathBuf {
    let parent: Vec<_> = parent.components().collect();
    let target: Vec<_> = target.components().collect();
    let shared = parent
        .iter()
        .zip(&target)
        .take_while(|(left, right)| left == right)
        .count();
    let mut relative = PathBuf::new();
    for _ in &parent[shared..] {
        relative.push("..");
    }
    for component in &target[shared..] {
        relative.push(component.as_os_str());
    }
    if relative.as_os_str().is_empty() {
        relative.push(".");
    }
    relative
}

/// Reads one input's metadata and computes its content or symlink fingerprint.
///
/// # Parameters
///
/// * `parent` is a capability handle for the input's parent directory.
/// * `name` is the input filename relative to `parent`.
/// * `relative` is the input's path within the snapshot layout.
///
/// # Returns
///
/// The input's relative path, fingerprint, optional link target, and executable
/// metadata.
///
/// # Errors
///
/// Returns an error if the input changes type or cannot be read without
/// following links.
fn describe(parent: &Dir, name: &str, relative: &Path) -> Result<SnapshotEntry> {
    let metadata = parent.symlink_metadata(name)?;
    let (digest, target) = if metadata.file_type().is_symlink() {
        let target = parent.read_link_contents(name)?;
        (hex_digest(&serde_json::to_vec(&target)?), Some(target))
    } else {
        ensure!(metadata.is_file(), "snapshot input changed type");
        (hex_digest(&read_nofollow(parent, name)?), None)
    };
    #[cfg(unix)]
    let executable = {
        use cap_std::fs::MetadataExt;
        metadata.mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = false;
    Ok(SnapshotEntry {
        relative_path: relative.to_owned(),
        digest,
        symlink_target: target,
        executable,
    })
}

/// Copies one manifested input through capability directories without
/// following links.
///
/// # Parameters
///
/// * `source` is the original input path.
/// * `output` is the capability handle for the snapshot root.
/// * `entry` provides the validated destination path and captured metadata.
///
/// # Errors
///
/// Returns an error if the source changed type or a safe copy cannot be
/// completed.
fn copy_input(source: &Path, output: &Dir, entry: &SnapshotEntry) -> Result<()> {
    let relative = &entry.relative_path;
    let parent = secure_dir(source.parent().context("source has no parent")?, false)?;
    let name = source
        .file_name()
        .context("source has no name")?
        .to_str()
        .context("source file name is not UTF8")?;
    let metadata = parent.symlink_metadata(name)?;
    ensure!(
        metadata.file_type().is_symlink() == entry.symlink_target.is_some(),
        "source input changed type during snapshot copying"
    );
    let output = relative_parent(output, relative, true)?;
    let output_name = relative.file_name().context("snapshot input has no name")?;
    if metadata.file_type().is_symlink() {
        let target = entry
            .symlink_target
            .as_deref()
            .context("mapped symlink target is missing")?;
        #[cfg(unix)]
        output.symlink_contents(target, output_name)?;
        #[cfg(windows)]
        if fs::metadata(source).map(|metadata| metadata.is_dir()).unwrap_or(false) {
            output.symlink_dir(target, output_name)?;
        } else {
            output.symlink_file(target, output_name)?;
        }
        #[cfg(not(any(unix, windows)))]
        bail!("symbolic link snapshots are unsupported on this host");
    } else {
        let bytes = read_nofollow(&parent, name)?;
        let mut options = cap_std::fs::OpenOptions::new();
        use cap_fs_ext::FollowSymlinks;
        use cap_fs_ext::OpenOptionsFollowExt;
        options.write(true).create_new(true).follow(FollowSymlinks::No);
        use std::io::Write;
        let mut file = output.open_with(output_name, &options)?;
        file.write_all(&bytes)?;
        file.set_permissions(metadata.permissions())?;
    }
    Ok(())
}

/// Re-reads copied inputs to confirm the destination matches its expected
/// manifest.
///
/// # Parameters
///
/// * `output` is the capability handle for the snapshot root.
/// * `entries` is the expected manifest describing copied inputs.
///
/// # Returns
///
/// A newly read manifest for the destination inputs.
///
/// # Errors
///
/// Returns an error if any destination input cannot be safely read or
/// described.
fn manifest_in_output(output: &Dir, entries: &[SnapshotEntry]) -> Result<Vec<SnapshotEntry>> {
    entries
        .iter()
        .map(|entry| {
            let parent = relative_parent(output, &entry.relative_path, false)?;
            let name = entry
                .relative_path
                .file_name()
                .and_then(|name| name.to_str())
                .context("output name is not UTF8")?;
            describe(&parent, name, &entry.relative_path)
        })
        .collect()
}

/// Encodes a SHA-256 digest as lowercase hexadecimal text.
///
/// # Parameters
///
/// * `bytes` is the byte sequence to hash.
///
/// # Returns
///
/// The digest encoded as lowercase hexadecimal text.
#[must_use]
fn hex_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::fs;

    #[cfg(unix)]
    fn fixture_crate(root: &std::path::Path, name: &str, dependency: &str) {
        fs::create_dir_all(root.join("src")).expect("crate directories");
        fs::write(
            root.join("Cargo.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{dependency}"),
        )
        .expect("manifest");
        fs::write(root.join("src/lib.rs"), format!("// {name}\n")).expect("source");
    }

    #[test]
    fn test_foreign_windows_absolute_paths_are_rejected_before_host_interpretation() {
        for raw in [
            r"C:\external",
            "C:/external",
            r"\\server\share\external",
            r"\rooted",
            "C:drive-relative",
        ] {
            assert!(
                super::validate_dependency_path(raw).is_err(),
                "foreign dependency path: {raw}"
            );
            assert!(
                super::symlink_components(std::path::Path::new(raw), std::path::Path::new("link")).is_err(),
                "foreign symlink target: {raw}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_original_absolute_target_changes_remain_visible_when_mapping_is_identical() {
        use std::os::unix::fs::symlink;
        let fixture = tempfile::tempdir().expect("raw source target fixture");
        let project = fixture.path().join("project");
        fixture_crate(&project, "project", "");
        fs::write(project.join("data"), "captured").expect("captured data");
        let link = project.join("link");
        symlink(project.join("data"), &link).expect("first absolute spelling");
        let roots = super::discover_roots(&project).expect("source roots");
        let common = super::common_ancestor(&roots).expect("source layout");
        let before = super::manifest(&super::inputs(&roots, &project, &common, &[]).expect("before inputs"))
            .expect("raw before manifest");
        fs::remove_file(&link).expect("replace generated source link");
        symlink(format!("{}/./data", project.display()), &link).expect("different original target spelling");
        let after = super::manifest(&super::inputs(&roots, &project, &common, &[]).expect("after inputs"))
            .expect("raw after manifest");
        assert_ne!(
            before, after,
            "raw source fingerprint must preserve original target bytes"
        );
        assert_eq!(
            super::relocated_manifest(&before, &roots, &common).expect("before mapped manifest"),
            super::relocated_manifest(&after, &roots, &common).expect("after mapped manifest")
        );
    }
}
