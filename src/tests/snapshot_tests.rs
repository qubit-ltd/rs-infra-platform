// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Snapshot behavior tests that exercise crate-internal contracts.

use std::fs;

use crate::lease::Lease;
use crate::snapshot::Snapshot;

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
fn test_absolute_path_dependencies_are_rejected_in_every_manifest_section() {
    let fixture = tempfile::tempdir().expect("absolute dependency sections fixture");
    let project = fixture.path().join("project");
    let dependency = fixture.path().join("dependency");
    fixture_crate(&dependency, "dependency", "");
    for (index, section) in [
        "dependencies",
        "dev-dependencies",
        "build-dependencies",
        "target.'cfg(unix)'.dependencies",
        "workspace.dependencies",
        "patch.crates-io",
        "replace",
    ]
    .iter()
    .enumerate()
    {
        let key = if *section == "replace" {
            "\"dependency:0.1.0\""
        } else {
            "dependency"
        };
        fixture_crate(
            &project,
            "project",
            &format!("[{section}]\n{key} = {{ path = {dependency:?} }}\n"),
        );
        let result = Snapshot::create_with_data(&project, &fixture.path().join(format!("snapshot-{index}")), &[]);
        let error = result.expect_err("absolute dependency cannot preserve snapshot isolation");
        assert!(
            format!("{error:#}").contains("absolute Cargo path dependency"),
            "precise dependency rejection for {section}: {error:#}"
        );
    }
}

#[test]
fn test_absolute_workspace_members_cannot_point_back_to_original_tree() {
    let fixture = tempfile::tempdir().expect("absolute workspace member fixture");
    let project = fixture.path().join("project");
    let member = project.join("member");
    fixture_crate(&member, "member", "");
    fixture_crate(&project, "project", &format!("[workspace]\nmembers = [{member:?}]\n"));
    let result = Snapshot::create_with_data(&project, &fixture.path().join("snapshot"), &[]);
    assert!(
        result.is_err(),
        "absolute workspace members cannot retain original source paths"
    );
}

#[cfg(unix)]
#[test]
fn test_relative_symlink_validation_checks_complete_chain_and_manifest_membership() {
    use std::os::unix::fs::symlink;
    let fixture = tempfile::tempdir().expect("symlink chain fixture");
    let project = fixture.path().join("project");
    fixture_crate(&project, "project", "");
    symlink("src/lib.rs", project.join("inner")).expect("safe inner link");
    symlink("inner", project.join("outer")).expect("safe chain");
    Snapshot::create_with_data(&project, &fixture.path().join("safe"), &[]).expect("complete internal chain");
    fs::remove_file(project.join("inner")).expect("replace generated inner link");
    symlink("outer", project.join("inner")).expect("cycle");
    assert!(
        Snapshot::create_with_data(&project, &fixture.path().join("cycle"), &[]).is_err(),
        "cyclic chains are rejected"
    );
    fs::remove_file(project.join("inner")).expect("replace generated inner link");
    symlink("missing-input", project.join("inner")).expect("missing target");
    assert!(
        Snapshot::create_with_data(&project, &fixture.path().join("missing"), &[]).is_err(),
        "targets outside the copied manifest are rejected"
    );
}

#[test]
fn test_destination_inside_original_project_is_rejected_with_native_path_prefix() {
    let fixture = tempfile::tempdir().expect("destination boundary fixture");
    let project = fixture.path().join("project");
    fixture_crate(&project, "project", "");
    let destination = project.join("snapshot");
    let error = Snapshot::create_with_data(&project, &destination, &[])
        .expect_err("original project cannot contain the snapshot");
    assert!(format!("{error:#}").contains("overlaps source workspace"));
    assert!(!destination.exists());
}

#[cfg(unix)]
#[test]
fn test_retained_sync_rejects_unsafe_new_links_before_changing_old_snapshot() {
    use std::os::unix::fs::symlink;
    let fixture = tempfile::tempdir().expect("retained unsafe link fixture");
    let project = fixture.path().join("project");
    fixture_crate(&project, "project", "");
    let original = project.join("original-data");
    fs::write(&original, "original bytes").expect("original data");
    let snapshot =
        Snapshot::create_with_data(&project, &fixture.path().join("snapshot"), &[]).expect("initial safe snapshot");
    let external = fixture.path().join("external-data");
    fs::write(&external, "external bytes").expect("external data");
    symlink(&external, project.join("unsafe-link")).expect("new unsafe input");
    let lease = Lease::for_reuse(
        &fixture.path().join("leases"),
        &project,
        "native",
        &super::build_toolchain(),
    )
    .expect("reuse tuple lease");
    let error = snapshot
        .synchronize(&project, &[], &lease)
        .expect_err("unsafe link must fail before synchronization mutates the retained tree");
    assert!(format!("{error:#}").contains("absolute symlink"));
    assert!(!snapshot.root.join("unsafe-link").exists());
    assert_eq!(
        fs::read_to_string(snapshot.root.join("original-data")).expect("old snapshot intact"),
        "original bytes"
    );
    assert_eq!(fs::read_to_string(original).expect("original intact"), "original bytes");
}

#[cfg(unix)]
#[test]
fn test_captured_root_alias_and_cross_dependency_absolute_links_are_relocated() {
    use std::os::unix::fs::symlink;

    use sha2::Digest;
    use sha2::Sha256;

    let fixture = tempfile::tempdir().expect("absolute link mapping fixture");
    let project = fixture.path().join("project");
    let dependency = fixture.path().join("dependency");
    fixture_crate(
        &project,
        "project",
        "[dependencies]\ndependency = { path = \"../dependency\" }\n",
    );
    fixture_crate(&dependency, "dependency", "");
    fs::write(dependency.join("data"), "captured dependency bytes").expect("dependency data");
    symlink(&dependency, dependency.join("dependency")).expect("self-root alias");
    symlink(dependency.join("data"), project.join("linked-data")).expect("cross-dependency absolute link");
    let snapshot =
        Snapshot::create_with_data(&project, &fixture.path().join("snapshot"), &[]).expect("relocated absolute links");
    assert_eq!(
        fs::read_link(snapshot.root.join("dependency/dependency")).expect("root alias target"),
        std::path::PathBuf::from(".")
    );
    assert_eq!(
        fs::read_link(snapshot.root.join("project/linked-data")).expect("cross-dependency target"),
        std::path::PathBuf::from("../dependency/data")
    );
    assert_eq!(
        fs::read_to_string(snapshot.root.join("project/linked-data")).expect("captured link content"),
        "captured dependency bytes"
    );
    assert!(
        snapshot.entries.len() < 12,
        "self-root alias must never be recursively traversed"
    );
    assert_eq!(
        fs::read_link(dependency.join("dependency")).expect("source alias unchanged"),
        dependency
    );
    for entry in snapshot.entries.iter().filter(|entry| entry.symlink_target.is_some()) {
        assert!(!entry.symlink_target.as_ref().expect("mapped target").is_absolute());
        assert_eq!(
            entry.digest,
            Sha256::digest(
                serde_json::to_vec(entry.symlink_target.as_ref().expect("mapped target")).expect("target bytes"),
            )
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
        );
    }
}

#[cfg(unix)]
#[test]
fn test_retained_sync_maps_new_internal_absolute_link_without_writing_original() {
    use std::os::unix::fs::symlink;
    let fixture = tempfile::tempdir().expect("retained absolute mapping fixture");
    let project = fixture.path().join("project");
    fixture_crate(&project, "project", "");
    let original = project.join("data");
    fs::write(&original, "original bytes").expect("source data");
    let snapshot =
        Snapshot::create_with_data(&project, &fixture.path().join("snapshot"), &[]).expect("initial snapshot");
    symlink(&original, project.join("absolute-link")).expect("new internal absolute link");
    let lease = Lease::for_reuse(
        &fixture.path().join("leases"),
        &project,
        "native",
        &super::build_toolchain(),
    )
    .expect("reuse tuple lease");
    let updated = snapshot
        .synchronize(&project, &[], &lease)
        .expect("incremental relocated link");
    assert_eq!(
        fs::read_link(updated.root.join("absolute-link")).expect("updated relative target"),
        std::path::PathBuf::from("data")
    );
    fs::write(updated.root.join("absolute-link"), "snapshot bytes").expect("write only retained snapshot");
    assert_eq!(
        fs::read_to_string(original).expect("original unchanged"),
        "original bytes"
    );
}

#[cfg(unix)]
#[test]
fn test_uncaptured_absolute_targets_and_absolute_cycles_are_rejected() {
    use std::os::unix::fs::symlink;
    use std::process::Command;

    let fixture = tempfile::tempdir().expect("unmapped absolute link fixture");
    let project = fixture.path().join("project");
    fixture_crate(&project, "project", "");
    assert!(
        Command::new("git")
            .arg("init")
            .arg(&project)
            .output()
            .expect("initialize generated Git fixture")
            .status
            .success()
    );
    fs::write(project.join(".gitignore"), "ignored-data\n").expect("ignored input rule");
    fs::write(project.join("ignored-data"), "uncaptured bytes").expect("ignored source data");
    let link = project.join("link");
    symlink(project.join("ignored-data"), &link).expect("uncaptured absolute target");
    let error = Snapshot::create_with_data(&project, &fixture.path().join("uncaptured"), &[])
        .expect_err("ignored target is not copied by dereference");
    assert!(format!("{error:#}").contains("not included in snapshot"));
    fs::remove_file(&link).expect("replace generated link");
    symlink(&link, &link).expect("absolute self cycle");
    let error = Snapshot::create_with_data(&project, &fixture.path().join("cyclic"), &[])
        .expect_err("absolute cycle must be rejected");
    assert!(format!("{error:#}").contains("cyclic"));
}

#[test]
fn test_recursive_dependencies_preserve_layout_and_original_inputs() {
    let fixture = tempfile::tempdir().expect("snapshot fixture");
    let project = fixture.path().join("project");
    fixture_crate(
        &project,
        "project",
        "[dependencies]\ndependency = { path = \"../dependency\" }\n",
    );
    fixture_crate(
        &fixture.path().join("dependency"),
        "dependency",
        "[dependencies]\ntransitive = { path = \"../transitive\" }\n",
    );
    fixture_crate(&fixture.path().join("transitive"), "transitive", "");
    fs::create_dir_all(project.join("target")).expect("original target");
    fs::write(project.join("target/keep"), "original target").expect("target fixture");
    fs::write(project.join("untracked.rs"), "new input").expect("untracked fixture");
    let destination = fixture.path().join("snapshot");
    let snapshot = Snapshot::create_with_data(&project, &destination, &[]).expect("create snapshot");
    assert_eq!(
        fs::read_to_string(snapshot.root.join(&snapshot.project_relative).join("untracked.rs"))
            .expect("copied untracked"),
        "new input"
    );
    assert_eq!(
        fs::read_to_string(destination.join("transitive/src/lib.rs")).expect("transitive copy"),
        "// transitive\n"
    );
    assert!(!destination.join("project/target").exists());
    assert!(!project.join("Cargo.lock").exists());
    assert_eq!(
        fs::read_to_string(project.join("target/keep")).expect("untouched target"),
        "original target"
    );
    assert!(!snapshot.digest.is_empty());
}

#[cfg(unix)]
#[test]
fn test_git_modified_untracked_ignored_data_and_symlink_manifest() {
    use std::io::Write;
    use std::os::unix::fs::symlink;
    use std::process::Command;
    use std::process::Stdio;

    let fixture = tempfile::tempdir().expect("git snapshot fixture");
    let project = fixture.path().join("project");
    fixture_crate(&project, "project", "");
    assert!(
        Command::new("git")
            .arg("init")
            .arg(&project)
            .output()
            .expect("init fixture Git repository")
            .status
            .success()
    );
    let mut hash = Command::new("git")
        .arg("-C")
        .arg(&project)
        .args(["hash-object", "-w", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("write fixture tracked object");
    hash.stdin
        .take()
        .expect("object stdin")
        .write_all(b"// committed\n")
        .expect("object bytes");
    let hash = hash.wait_with_output().expect("fixture object hash");
    let hash = String::from_utf8(hash.stdout).expect("ASCII object hash");
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(&project)
            .args([
                "update-index",
                "--add",
                "--cacheinfo",
                "100644",
                hash.trim(),
                "src/lib.rs"
            ])
            .status()
            .expect("track fixture source")
            .success()
    );
    fs::write(project.join("src/lib.rs"), "// modified\n").expect("modified tracked source");
    fs::write(project.join(".gitignore"), "ignored/\n").expect("ignore rules");
    fs::create_dir(project.join("ignored")).expect("ignored directory");
    fs::write(project.join("ignored/data.bin"), "explicit data").expect("ignored fixture");
    fs::write(project.join("fresh.txt"), "untracked").expect("untracked fixture");
    symlink("src/lib.rs", project.join("source-link")).expect("source link");
    let snapshot = Snapshot::create_with_data(&project, &fixture.path().join("snapshot"), &["ignored/data.bin".into()])
        .expect("snapshot with explicit ignored data");
    assert_eq!(
        fs::read_to_string(snapshot.root.join("src/lib.rs")).expect("modified copy"),
        "// modified\n"
    );
    assert_eq!(
        fs::read_to_string(snapshot.root.join("ignored/data.bin")).expect("explicit data copy"),
        "explicit data"
    );
    assert_eq!(
        fs::read_link(snapshot.root.join("source-link")).expect("preserved link"),
        std::path::PathBuf::from("src/lib.rs")
    );
    assert!(!snapshot.root.join(".git").exists());
    assert_eq!(snapshot.entries.len(), 6);
    assert!(snapshot.entries.iter().all(|entry| !entry.digest.is_empty()));
    assert_eq!(
        fs::read_to_string(project.join("src/lib.rs")).expect("original modified source"),
        "// modified\n"
    );
    assert!(!project.join("Cargo.lock").exists());
}

#[test]
fn test_workspace_member_globs_discover_external_dependency_graph() {
    let fixture = tempfile::tempdir().expect("workspace fixture");
    let workspace = fixture.path().join("workspace");
    let main = workspace.join("crates/main");
    fixture_crate(&main, "main", "");
    fixture_crate(
        &workspace.join("crates/other"),
        "other",
        "[dependencies]\nexternal = { path = \"../../../external\" }\n",
    );
    fixture_crate(&fixture.path().join("external"), "external", "");
    fs::write(
        workspace.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/*\"]\nresolver = \"3\"\n",
    )
    .expect("workspace manifest");
    let snapshot =
        Snapshot::create_with_data(&main, &fixture.path().join("snapshot"), &[]).expect("workspace snapshot");
    assert!(snapshot.root.join("external/Cargo.toml").is_file());
    assert_eq!(
        snapshot.project_relative,
        std::path::PathBuf::from("workspace/crates/main")
    );
}

#[test]
fn test_retained_sync_deletes_only_old_manifest_inputs_and_keeps_artifacts() {
    let fixture = tempfile::tempdir().expect("retained sync fixture");
    let project = fixture.path().join("project");
    fixture_crate(&project, "project", "");
    fs::write(project.join("removed.txt"), "old input").expect("old input");
    let snapshot =
        Snapshot::create_with_data(&project, &fixture.path().join("snapshot"), &[]).expect("initial snapshot");
    fs::create_dir(snapshot.root.join("target")).expect("artifact directory");
    fs::write(snapshot.root.join("target/artifact"), "cached").expect("artifact cache");
    fs::write(snapshot.root.join("unknown.txt"), "external file").expect("unknown file");
    fs::remove_file(project.join("removed.txt")).expect("remove disposable fixture input");
    fs::write(project.join("fresh.txt"), "new input").expect("fresh input");
    let lease = Lease::for_reuse(
        &fixture.path().join("leases"),
        &project,
        "native-linux",
        &super::build_toolchain(),
    )
    .expect("reuse tuple lease");
    let updated = snapshot
        .synchronize(&project, &[], &lease)
        .expect("incremental synchronization");
    assert!(!updated.root.join("removed.txt").exists());
    assert_eq!(
        fs::read_to_string(updated.root.join("fresh.txt")).expect("fresh copy"),
        "new input"
    );
    assert_eq!(
        fs::read_to_string(updated.root.join("target/artifact")).expect("preserved cache"),
        "cached"
    );
    assert_eq!(
        fs::read_to_string(updated.root.join("unknown.txt")).expect("preserved unknown input"),
        "external file"
    );
    let generic = Lease::acquire(&fixture.path().join("leases"), "unrelated").expect("unrelated lease");
    assert!(updated.synchronize(&project, &[], &generic).is_err());
}

#[test]
fn test_retained_sync_leaves_inputs_intact_when_new_source_collides_with_retained_file() {
    let fixture = tempfile::tempdir().expect("retained collision fixture");
    let project = fixture.path().join("project");
    fixture_crate(&project, "project", "");
    let snapshot =
        Snapshot::create_with_data(&project, &fixture.path().join("snapshot"), &[]).expect("initial snapshot");
    let retained_input = snapshot.root.join("src/lib.rs");
    let retained_artifact = snapshot.root.join("generated.txt");
    fs::write(&retained_artifact, "retained output").expect("existing output");
    fs::write(project.join("generated.txt"), "new input").expect("new source input");
    fs::write(project.join("src/lib.rs"), "// changed source").expect("edit source");
    let lease = Lease::for_reuse(
        &fixture.path().join("leases"),
        &project,
        "native",
        &super::build_toolchain(),
    )
    .expect("reuse tuple lease");

    let error = snapshot
        .synchronize(&project, &[], &lease)
        .expect_err("retained artifact collision");

    assert!(format!("{error:#}").contains("new input collides with an unknown retained file: generated.txt"));
    assert_eq!(
        fs::read_to_string(retained_input).expect("previous input"),
        "// project\n"
    );
    assert_eq!(
        fs::read_to_string(retained_artifact).expect("previous output"),
        "retained output"
    );
}

#[test]
fn test_retained_sync_rejects_an_incompatible_dependency_layout() {
    let fixture = tempfile::tempdir().expect("retained dependency fixture");
    let project = fixture.path().join("project");
    let dependency = fixture.path().join("dependency");
    fixture_crate(&project, "project", "");
    let snapshot =
        Snapshot::create_with_data(&project, &fixture.path().join("snapshot"), &[]).expect("initial snapshot");
    let original = fs::read(snapshot.root.join("Cargo.toml")).expect("previous manifest");
    fixture_crate(&dependency, "dependency", "");
    fixture_crate(
        &project,
        "project",
        "[dependencies]\ndependency = { path = \"../dependency\" }\n",
    );
    let lease = Lease::for_reuse(
        &fixture.path().join("leases"),
        &project,
        "native",
        &super::build_toolchain(),
    )
    .expect("reuse tuple lease");

    let error = snapshot
        .synchronize(&project, &[], &lease)
        .expect_err("dependency outside the original snapshot layout");

    assert!(format!("{error:#}").contains("dependency layout changed; create a new snapshot"));
    assert_eq!(
        fs::read(snapshot.root.join("Cargo.toml")).expect("retained manifest"),
        original
    );
    assert!(!snapshot.root.join("dependency").exists());
}
