mod common;

use anyhow::Result;
use assert_cmd::{Command, cargo_bin};
use common::create_test_files;

const CONFIG: &str = "
ruleDirs: [rules]
testConfigs:
- testDir: cases
";

#[test]
fn new_test_uses_project_directory() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("cases/.gitkeep", ""),
    ("src/main.rs", ""),
  ])?;
  std::fs::create_dir(dir.path().join("src/cases"))?;
  Command::new(cargo_bin!())
    .current_dir(dir.path().join("src"))
    .args(["new", "test", "standalone", "--yes"])
    .assert()
    .success();
  assert!(dir.path().join("cases/standalone-test.yml").is_file());
  assert!(!dir.path().join("src/cases/standalone-test.yml").exists());
  Ok(())
}

#[test]
fn new_rule_creates_test_relative_to_project() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/.gitkeep", ""),
    ("cases/.gitkeep", ""),
    ("src/.gitkeep", ""),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path().join("src"))
    .args(["new", "rule", "companion", "--lang", "rust", "--yes"])
    .assert()
    .success();
  assert!(dir.path().join("rules/companion.yml").is_file());
  assert!(dir.path().join("cases/companion-test.yml").is_file());
  Ok(())
}
