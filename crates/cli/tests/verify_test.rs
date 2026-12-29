mod common;

use std::process::ExitCode;

use anyhow::Result;
use assert_cmd::{Command, cargo_bin};
use ast_grep::main_with_args;
use common::create_test_files;
use predicates::str::contains;
use tempfile::TempDir;

const CONFIG: &str = "
ruleDirs:
- rules
testConfigs:
- testDir: rule-tests
";
const RULE: &str = "
id: test-rule
message: test rule
severity: warning
language: TypeScript
rule:
  pattern: Some($A)
";
const OFF_RULE: &str = "
id: test-rule
message: test rule
severity: off
language: TypeScript
rule:
  pattern: Some($A)
";

const TEST: &str = "
id: test-rule
valid:
- None
invalid:
- Some(123)
";

const WRONG_TEST: &str = "
id: test-rule
valid:
- Some(123)
invalid:
- None
";

fn setup() -> Result<TempDir> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/test-rule.yml", RULE),
    ("rule-tests/test-rule-test.yml", TEST),
    ("test.ts", "Some(123)"),
  ])?;
  assert!(dir.path().join("sgconfig.yml").exists());
  Ok(dir)
}

fn sg(s: &str) -> Result<ExitCode> {
  let args = s.split(' ').map(String::from);
  main_with_args(args)
}

#[test]
fn test_sg_test() -> Result<()> {
  let dir = setup()?;
  let config = dir.path().join("sgconfig.yml");
  let ret = sg(&format!(
    "ast-grep test -c {} --skip-snapshot-tests",
    config.display()
  ));
  assert!(ret.is_ok());
  drop(dir);
  Ok(())
}

fn setup_error() -> Result<TempDir> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/test-rule.yml", RULE),
    ("rule-tests/test-rule-test.yml", WRONG_TEST),
    ("test.ts", "Some(123)"),
  ])?;
  assert!(dir.path().join("sgconfig.yml").exists());
  Ok(dir)
}

#[test]
fn test_sg_test_error() -> Result<()> {
  let dir = setup_error()?;
  let config = dir.path().join("sgconfig.yml");
  let ret = sg(&format!(
    "ast-grep test -c {} --skip-snapshot-tests",
    config.display()
  ));
  assert!(ret.is_err());
  drop(dir);
  Ok(())
}

// should skip/pick wrong_test based on filter
#[test]
fn test_sg_test_filter() -> Result<()> {
  let dir = setup_error()?;
  let config = dir.path().join("sgconfig.yml");
  let ret = sg(&format!(
    "ast-grep test -c {} --skip-snapshot-tests -f error-rule",
    config.display()
  ));
  assert!(ret.is_err());
  let ret = sg(&format!(
    "ast-grep test -c {} --skip-snapshot-tests -f test-rule",
    config.display()
  ));
  assert!(ret.is_err());
  drop(dir);
  Ok(())
}

#[test]
fn test_sg_test_off_rule() -> Result<()> {
  let active_rule = RULE.replace("test-rule", "active-rule");
  let active_test = TEST.replace("test-rule", "active-rule");
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/active-rule.yml", &active_rule),
    ("rule-tests/active-rule-test.yml", &active_test),
    ("rules/test-rule.yml", OFF_RULE),
    ("rule-tests/test-rule-test.yml", WRONG_TEST),
    ("test.ts", "Some(123)"),
  ])?;
  let config = dir.path().join("sgconfig.yml");
  let ret = sg(&format!(
    "ast-grep test -c {} --skip-snapshot-tests",
    config.display()
  ));
  assert!(ret.is_ok());
  let ret = sg(&format!(
    "ast-grep test -c {} --skip-snapshot-tests --include-off",
    config.display()
  ));
  assert!(ret.is_err());
  drop(dir);
  Ok(())
}

#[test]
fn test_sg_test_unmatched_test_id() -> Result<()> {
  for (test, skip_snapshots, summary) in [
    (TEST, true, "test result: ok. 1 passed; 0 failed;"),
    (WRONG_TEST, true, "test failed. 0 passed; 1 failed;"),
    (TEST, false, "test failed. 0 passed; 1 failed;"),
  ] {
    let dir = create_test_files([
      ("sgconfig.yml", CONFIG),
      ("rules/test-rule.yml", RULE),
      ("rule-tests/test-rule-test.yml", test),
      (
        "rule-tests/renamed-test.yml",
        "id: no-such-rule\nvalid: ['a']\ninvalid: ['b']",
      ),
    ])?;
    let mut command = Command::new(cargo_bin!());
    command
      .current_dir(dir.path())
      .args(["test", "--color", "never"]);
    if skip_snapshots {
      command.arg("--skip-snapshot-tests");
    }
    command
      .assert()
      .code(4)
      .stdout(contains(summary))
      .stderr(contains("1 test case(s) matched no rule."));
  }
  Ok(())
}

#[test]
fn test_sg_test_no_cases() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/test-rule.yml", RULE),
    ("rule-tests/.keep", ""),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["test", "--skip-snapshot-tests"])
    .assert()
    .code(4)
    .stderr(contains("No test cases were run."));

  std::fs::write(
    dir.path().join("rule-tests/test-rule-test.yml"),
    "id: test-rule",
  )?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["test", "--skip-snapshot-tests"])
    .assert()
    .code(4)
    .stderr(contains("No test cases were run."));
  Ok(())
}

#[test]
fn test_sg_test_no_cases_match_filter() -> Result<()> {
  let dir = setup()?;
  std::fs::write(
    dir.path().join("rules/untested-rule.yml"),
    RULE.replace("test-rule", "untested-rule"),
  )?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args([
      "test",
      "--skip-snapshot-tests",
      "--filter",
      "^untested-rule$",
    ])
    .assert()
    .code(4)
    .stderr(contains("No test cases were run."));
  Ok(())
}

#[test]
fn test_sg_test_only_off_rule() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/test-rule.yml", OFF_RULE),
    ("rule-tests/test-rule-test.yml", TEST),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["test", "--skip-snapshot-tests"])
    .assert()
    .code(4)
    .stderr(contains("No test cases were run."));
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["test", "--skip-snapshot-tests", "--include-off"])
    .assert()
    .success();
  Ok(())
}

#[test]
fn test_sg_test_unmatched_test_id_with_off_rule() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/test-rule.yml", OFF_RULE),
    ("rule-tests/test-rule-test.yml", WRONG_TEST),
    (
      "rule-tests/renamed-test.yml",
      "id: no-such-rule\nvalid: ['a']\ninvalid: ['b']",
    ),
  ])?;
  let config = dir.path().join("sgconfig.yml");
  let error = sg(&format!(
    "ast-grep test -c {} --skip-snapshot-tests",
    config.display()
  ))
  .unwrap_err();
  assert_eq!(error.to_string(), "1 test case(s) matched no rule.");
  drop(dir);
  Ok(())
}

#[cfg(unix)]
#[test]
fn test_sg_test_follow_symlinked_test_dir() -> Result<()> {
  use std::os::unix::fs::symlink;

  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/test-rule.yml", RULE),
    ("rule-tests/.keep", ""),
    ("real-rule-tests/test-rule-test.yml", WRONG_TEST),
  ])?;
  symlink(
    dir.path().join("real-rule-tests"),
    dir.path().join("rule-tests").join("linked"),
  )?;

  let config = dir.path().join("sgconfig.yml");
  let ret = sg(&format!(
    "ast-grep test -c {} --skip-snapshot-tests",
    config.display()
  ));
  assert_eq!(ret.unwrap_err().to_string(), "No test cases were run.");

  let ret = sg(&format!(
    "ast-grep test -c {} --skip-snapshot-tests --follow",
    config.display()
  ));
  assert!(ret.is_err());
  drop(dir);
  Ok(())
}

#[test]
fn test_sg_test_reuses_generated_snapshots() -> Result<()> {
  for snapshot_dir in [
    "__snapshots__",
    "snapshots",
    "./snapshots",
    "snapshots/rules",
  ] {
    let config = format!("{CONFIG}  snapshotDir: {snapshot_dir}\n");
    let dir = create_test_files([
      ("sgconfig.yml", config.as_str()),
      ("rules/test-rule.yml", RULE),
      ("rule-tests/test-rule-test.yml", TEST),
    ])?;
    Command::new(cargo_bin!())
      .current_dir(dir.path())
      .args(["test", "--update-all"])
      .assert()
      .success();
    assert!(
      dir
        .path()
        .join("rule-tests")
        .join(snapshot_dir)
        .join("test-rule-snapshot.yml")
        .is_file()
    );
    Command::new(cargo_bin!())
      .current_dir(dir.path())
      .arg("test")
      .assert()
      .success();
  }
  Ok(())
}

#[test]
fn test_sg_test_rejects_invalid_snapshot_directories() -> Result<()> {
  let absolute_root = TempDir::new()?;
  let absolute_snapshot_dir = absolute_root.path().join("snapshots");
  let absolute_snapshot_dir = absolute_snapshot_dir
    .to_str()
    .expect("valid temporary path");
  for snapshot_dir in [
    "",
    ".",
    "../snapshots",
    "snapshots/../other",
    absolute_snapshot_dir,
  ] {
    let snapshot_dir_yaml = serde_saphyr::to_string(&snapshot_dir)?;
    let config = format!("{CONFIG}  snapshotDir: {snapshot_dir_yaml}");
    let dir = create_test_files([
      ("sgconfig.yml", config.as_str()),
      ("rules/test-rule.yml", RULE),
      ("rule-tests/test-rule-test.yml", TEST),
    ])?;
    Command::new(cargo_bin!())
      .current_dir(dir.path())
      .args(["test", "--update-all"])
      .assert()
      .code(8)
      .stderr(contains(format!("Invalid snapshotDir `{snapshot_dir}`")));
    assert_eq!(std::fs::read_dir(dir.path().join("rule-tests"))?.count(), 1);
    assert!(!dir.path().join("snapshots").exists());
    assert!(!absolute_root.path().join("snapshots").exists());
  }
  Ok(())
}

#[test]
fn test_sg_test_preserves_orphaned_snapshots() -> Result<()> {
  let dir = setup()?;
  let snapshots = dir.path().join("rule-tests/__snapshots__");
  std::fs::create_dir(&snapshots)?;
  let orphan = snapshots.join("old-snapshot.yml");
  let original = "id: nested/foo\nsnapshots: {}\n";
  std::fs::write(&orphan, original)?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["test", "--update-all"])
    .assert()
    .success();
  assert_eq!(std::fs::read_to_string(orphan)?, original);
  assert!(snapshots.join("test-rule-snapshot.yml").is_file());
  Ok(())
}

#[test]
fn test_sg_test_rejects_paths_in_snapshot_ids() -> Result<()> {
  let root = TempDir::new()?;
  let absolute = root.path().join("test-rule");
  for id in [
    "../test-rule",
    "nested/../test-rule",
    "nested/test-rule",
    "./test-rule",
    absolute.to_str().unwrap(),
  ] {
    let rule = RULE.replace("test-rule", id);
    let test = TEST.replace("test-rule", id);
    // Include a valid case to check that updates fail before any writes.
    let dir = setup()?;
    std::fs::write(dir.path().join("rules/other.yml"), rule)?;
    std::fs::write(dir.path().join("rule-tests/other-test.yml"), test)?;
    for flag in [None, Some("--update-all"), Some("-i")] {
      Command::new(cargo_bin!())
        .current_dir(dir.path())
        .arg("test")
        .args(flag)
        .assert()
        .code(8)
        .stdout(predicates::str::is_empty())
        .stderr(contains(format!("Invalid snapshot ID `{id}`")))
        .stderr(contains("Snapshot IDs must be single file names"))
        .stderr(contains("other-test.yml"));
    }
    assert!(!dir.path().join("rule-tests/__snapshots__").exists());
    assert!(
      !dir
        .path()
        .join("rule-tests/test-rule-snapshot.yml")
        .exists()
    );
    assert!(!root.path().join("test-rule-snapshot.yml").exists());
  }
  Ok(())
}

#[test]
fn test_sg_test_ignores_parent_ignore_files() -> Result<()> {
  for ignore_file in [".gitignore", ".ignore"] {
    let dir = setup()?;
    std::fs::create_dir(dir.path().join(".git"))?;
    std::fs::write(dir.path().join(ignore_file), "*.yml\n")?;
    for explicit_dir in [false, true] {
      let mut command = Command::new(cargo_bin!());
      command
        .current_dir(dir.path())
        .args(["test", "--skip-snapshot-tests", "--color", "never"]);
      if explicit_dir {
        command.args(["--test-dir", "rule-tests"]);
      }
      command
        .assert()
        .success()
        .stdout(contains("test result: ok. 1 passed; 0 failed;"));
    }
  }
  Ok(())
}

#[test]
fn test_sg_test_respects_local_ignore_files() -> Result<()> {
  let dir = setup()?;
  std::fs::create_dir(dir.path().join(".git"))?;
  std::fs::write(dir.path().join("rule-tests/.gitignore"), "ignored.yml\n")?;
  std::fs::write(dir.path().join("rule-tests/ignored.yml"), WRONG_TEST)?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["test", "--skip-snapshot-tests", "--color", "never"])
    .assert()
    .success()
    .stdout(contains("test result: ok. 1 passed; 0 failed;"));
  Ok(())
}
