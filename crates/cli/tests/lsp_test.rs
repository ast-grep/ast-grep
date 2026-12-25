mod common;

use anyhow::Result;
use assert_cmd::{Command, cargo_bin};
use common::create_test_files;
use predicates::prelude::*;
use predicates::str::contains;

#[test]
fn test_log_level_from_env() -> Result<()> {
  let dir = create_test_files([("sgconfig.yml", "ruleDirs: []")])?;
  let lsp = || {
    let mut cmd = Command::new(cargo_bin!());
    cmd
      .current_dir(dir.path())
      .arg("lsp")
      .write_stdin("Content-Length: 5\r\n\r\n{bad}");
    cmd
  };
  lsp()
    .env_remove("RUST_LOG")
    .assert()
    .success()
    .stderr(contains("ERROR").and(contains("TRACE").not()));
  lsp()
    .env("RUST_LOG", "tower_lsp=trace")
    .assert()
    .success()
    .stderr(contains("TRACE"));
  Ok(())
}
