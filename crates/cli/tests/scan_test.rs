mod common;

use std::process::ExitCode;

use anyhow::Result;
use assert_cmd::{Command, cargo_bin};
use ast_grep::main_with_args;
use common::create_test_files;
use predicates::prelude::*;
use predicates::str::contains;
use serde_json::{Value, from_slice};
use tempfile::TempDir;

const CONFIG: &str = "
ruleDirs:
- rules
testConfigs:
- testDir: rule-tests
";
const RULE1: &str = "
id: on-rule
message: test rule
severity: warning
language: TypeScript
rule:
  pattern: Some($A)
";

const RULE2: &str = "
id: off-rule
severity: off
language: TypeScript
rule:
  pattern: Some($A)
";

const SEVERITY_RULES: &str = "
id: hint-rule
message: hint rule
severity: hint
language: TypeScript
rule: { pattern: Some($A) }
---
id: info-rule
message: info rule
severity: info
language: TypeScript
rule: { pattern: Some($A) }
---
id: warning-rule
message: warning rule
severity: warning
language: TypeScript
rule: { pattern: Some($A) }
---
id: error-rule
message: error rule
severity: error
language: TypeScript
rule: { pattern: Some($A) }
";

const FIXABLE_JS_RULE: &str = "
id: no-var
message: use let
severity: warning
language: JavaScript
rule:
  pattern: var $A = $B;
fix: let $A = $B;
";

const UNFIXABLE_JS_RULE: &str = "
id: no-console
message: no console
severity: warning
language: JavaScript
rule:
  pattern: console.log($A)
";

fn setup() -> Result<TempDir> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/on-rule.yml", RULE1),
    ("rules/off-rule.yml", RULE2),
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
fn test_sg_scan() -> Result<()> {
  let dir = setup()?;
  let config = dir.path().join("sgconfig.yml");
  let ret = sg(&format!("ast-grep scan -c {}", config.display()));
  assert!(ret.is_ok());
  let ret = sg(&format!("ast-grep scan -c={}", config.display()));
  assert!(ret.is_ok());
  let ret = sg(&format!("ast-grep scan --config {}", config.display()));
  assert!(ret.is_ok());
  let ret = sg(&format!("ast-grep scan --config={}", config.display()));
  assert!(ret.is_ok());
  drop(dir);
  Ok(())
}

#[test]
fn test_sg_rule_off() -> Result<()> {
  let dir = setup()?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan"])
    .assert()
    .success()
    .stdout(contains("on-rule"))
    .stdout(contains("off-rule").not())
    .stderr(contains("reportedDiagnosticCount").not());
  drop(dir);
  Ok(())
}

/// Verifies that scan honors project-configured hidden-file searches.
#[test]
fn test_no_ignore_from_config() -> Result<()> {
  let dir = create_test_files([
    (
      "sgconfig.yml",
      "ruleDirs:\n  - rules\nnoIgnore:\n  - hidden\n",
    ),
    ("rules/on-rule.yml", RULE1),
    (".hidden.ts", "Some(123)"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan"])
    .assert()
    .success()
    .stdout(contains("on-rule"));
  Ok(())
}

#[test]
fn test_sg_scan_update_all_reports_unfixable_rules() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/no-var.yml", FIXABLE_JS_RULE),
    ("rules/no-console.yml", UNFIXABLE_JS_RULE),
    ("test.js", "var x = 1;\nconsole.log(x);\n"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args([
      "scan",
      "--update-all",
      "--inspect=summary",
      "--color",
      "never",
      "--report-style",
      "short",
    ])
    .assert()
    .success()
    .stdout(contains("no-console"))
    .stdout(contains("no-var").not())
    .stderr(contains("reportedDiagnosticCount=1"))
    .stderr(contains("Applied 1 changes"));
  let updated = std::fs::read_to_string(dir.path().join("test.js"))?;
  assert_eq!(updated, "let x = 1;\nconsole.log(x);\n");
  Ok(())
}

#[test]
fn test_scan_summary_counts_fix_diagnostics_in_json() -> Result<()> {
  let dir = create_test_files([("rule.yml", FIXABLE_JS_RULE), ("test.js", "var x = 1;")])?;
  let result = Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args([
      "scan",
      "--rule",
      "rule.yml",
      "--update-all",
      "--json=compact",
      "--inspect=summary",
    ])
    .assert()
    .success()
    .stderr(contains("reportedDiagnosticCount=1"));
  let output: Value = from_slice(&result.get_output().stdout)?;
  assert_eq!(output.as_array().unwrap().len(), 1);
  Ok(())
}

#[test]
fn test_scan_json_fixes_share_result_limit_with_matches() -> Result<()> {
  for source in [
    "var a = 1; var b = 2; var c = 3; var d = 4;",
    "var a = 1; console.log(a); console.log(2);",
  ] {
    let dir = create_test_files([
      ("sgconfig.yml", CONFIG),
      ("rules/no-var.yml", FIXABLE_JS_RULE),
      ("rules/no-console.yml", UNFIXABLE_JS_RULE),
      ("test.js", source),
    ])?;
    let result = Command::new(cargo_bin!())
      .current_dir(dir.path())
      .args([
        "scan",
        "--update-all",
        "--json=compact",
        "--max-results=2",
        "--inspect=summary",
      ])
      .assert()
      .success()
      .stderr(contains("reportedDiagnosticCount=2"));
    let output: Value = from_slice(&result.get_output().stdout)?;
    assert_eq!(output.as_array().unwrap().len(), 2);
  }
  Ok(())
}

#[test]
fn test_scan_limits_visible_github_annotations() -> Result<()> {
  let hint = UNFIXABLE_JS_RULE.replace("severity: warning", "severity: hint");
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/hint.yml", hint.as_str()),
    ("rules/warning.yml", FIXABLE_JS_RULE),
    ("test.js", "console.log(a); var a = 1;"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args([
      "scan",
      "--format=github",
      "--max-results=1",
      "--inspect=summary",
    ])
    .assert()
    .success()
    .stdout(contains("::warning"))
    .stderr(contains("reportedDiagnosticCount=1"));
  Ok(())
}

#[test]
fn test_scan_limits_visible_fixes() -> Result<()> {
  let rule = format!("{RULE1}\nfix: $A\n");
  let source = "Some(Some(1)); Some(2);";
  let dir = create_test_files([("rule.yml", rule.as_str()), ("test.ts", source)])?;
  for stdin in [true, false] {
    let mut cmd = Command::new(cargo_bin!());
    cmd
      .current_dir(dir.path())
      .args(["scan", "--rule=rule.yml", "--inspect=summary"]);
    if stdin {
      cmd.arg("--stdin").write_stdin(source);
    }
    cmd
      .args(["--report-style=short", "--max-results=2"])
      .assert()
      .success()
      .stdout(contains("on-rule").count(2))
      .stderr(contains("reportedDiagnosticCount=2"));
  }
  Ok(())
}

#[test]
fn test_scan_limits_visible_stdin_diagnostics_after_rewrite() -> Result<()> {
  let rules = format!("{FIXABLE_JS_RULE}---\n{UNFIXABLE_JS_RULE}");
  Command::new(cargo_bin!())
    .args([
      "scan",
      "--stdin",
      "--inline-rules",
      &rules,
      "--update-all",
      "--max-results=1",
      "--inspect=summary",
      "--report-style=short",
    ])
    .write_stdin("var x = 1; var y = 2; console.log(x);")
    .assert()
    .success()
    .stdout(contains("let x = 1; let y = 2;"))
    .stdout(contains("no-console"))
    .stderr(contains("reportedDiagnosticCount=1"));
  Ok(())
}

#[test]
fn test_scan_summary_counts_github_annotations() -> Result<()> {
  let hint = FIXABLE_JS_RULE
    .replace("no-var", "no-var-hint")
    .replace("severity: warning", "severity: hint");
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/warning.yml", FIXABLE_JS_RULE),
    ("rules/hint.yml", hint.as_str()),
    ("test.js", "var x = 1;"),
  ])?;
  for flags in [&[][..], &["--update-all"][..]] {
    Command::new(cargo_bin!())
      .current_dir(dir.path())
      .args(["scan", "--format=github", "--inspect=summary"])
      .args(flags)
      .assert()
      .success()
      .stdout(contains("::warning"))
      .stdout(contains("no-var-hint").not())
      .stderr(contains("reportedDiagnosticCount=1"));
  }
  Ok(())
}

#[test]
fn test_scan_summary_excludes_automatically_applied_stdin_fix() -> Result<()> {
  Command::new(cargo_bin!())
    .args([
      "scan",
      "--stdin",
      "--inline-rules",
      FIXABLE_JS_RULE,
      "--update-all",
      "--inspect=summary",
    ])
    .write_stdin("var x = 1;")
    .assert()
    .success()
    .stdout(contains("let x = 1;"))
    .stderr(contains("Applied 1 changes"))
    .stderr(contains("reportedDiagnosticCount=0"));
  Ok(())
}

#[test]
fn test_sg_scan_update_all_in_host_and_injected_languages() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/no-var.yml", FIXABLE_JS_RULE),
    (
      "rules/no-red.yml",
      "{id: no-red, language: css, rule: {kind: plain_value, regex: ^red$}, fix: blue}",
    ),
    (
      "rules/no-hi.yml",
      "{id: no-hi, language: html, rule: {kind: text, regex: ^hi$}, fix: hello}",
    ),
    (
      "test.html",
      "<script>var x = 1;</script>\n<p>hi</p>\n<style>a { color: red; }</style>\n",
    ),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "--update-all"])
    .assert()
    .success()
    .stderr(contains("Applied 3 changes"));
  let updated = std::fs::read_to_string(dir.path().join("test.html"))?;
  assert_eq!(
    updated,
    "<script>let x = 1;</script>\n<p>hello</p>\n<style>a { color: blue; }</style>\n"
  );
  Ok(())
}

#[cfg(unix)]
#[test]
fn test_sg_scan_update_all_preserves_permissions() -> Result<()> {
  use std::os::unix::fs::PermissionsExt;

  let dir = create_test_files([
    ("rules/no-var.yml", FIXABLE_JS_RULE),
    ("test.js", "var x = 1;\n"),
  ])?;
  let path = dir.path().join("test.js");
  std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o751))?;
  let mode = std::fs::metadata(&path)?.permissions().mode();
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args([
      "scan",
      "--rule",
      "rules/no-var.yml",
      "--update-all",
      "test.js",
    ])
    .assert()
    .success();
  assert_eq!(std::fs::read_to_string(&path)?, "let x = 1;\n");
  assert_eq!(std::fs::metadata(&path)?.permissions().mode(), mode);
  Ok(())
}

#[cfg(unix)]
#[test]
fn test_sg_scan_update_all_rejects_read_only_file() -> Result<()> {
  use std::os::unix::fs::PermissionsExt;

  let dir = create_test_files([
    ("rules/no-var.yml", FIXABLE_JS_RULE),
    ("test.js", "var x = 1;\n"),
  ])?;
  let path = dir.path().join("test.js");
  std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444))?;
  // Privileged users can still write read-only files, just as with std::fs::write.
  if std::fs::OpenOptions::new().write(true).open(&path).is_ok() {
    return Ok(());
  }
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args([
      "scan",
      "--rule",
      "rules/no-var.yml",
      "--update-all",
      "test.js",
    ])
    .assert()
    .failure()
    .stderr(contains("Cannot rewrite file test.js"));
  assert_eq!(std::fs::read_to_string(&path)?, "var x = 1;\n");
  assert_eq!(
    std::fs::metadata(&path)?.permissions().mode() & 0o777,
    0o444
  );
  Ok(())
}

#[cfg(unix)]
#[test]
fn test_sg_scan_update_all_preserves_file_when_write_fails() -> Result<()> {
  let dir = create_test_files([
    ("rules/no-var.yml", FIXABLE_JS_RULE),
    ("test.js", "var x = 1;\n"),
  ])?;
  Command::new("/bin/sh")
    .args(["-c", "ulimit -f 0; exec \"$@\"", "sh"])
    .arg(cargo_bin!())
    .args([
      "scan",
      "--rule",
      "rules/no-var.yml",
      "--update-all",
      "test.js",
    ])
    .current_dir(dir.path())
    .assert()
    .failure();
  let updated = std::fs::read_to_string(dir.path().join("test.js"))?;
  assert_eq!(updated, "var x = 1;\n");
  Ok(())
}

#[test]
fn test_sg_scan_inline_rules() -> Result<()> {
  let inline_rules = "{id: test, language: ts, rule: {pattern: console.log($A)}}";
  Command::new(cargo_bin!())
    .args(["scan", "--stdin", "--inline-rules", inline_rules, "--json"])
    .write_stdin("console.log(123)")
    .assert()
    .stdout(contains("\"text\": \"console.log(123)\""))
    .stdout(predicate::function(|n| from_slice::<Value>(n).is_ok()));
  Ok(())
}

const MULTI_RULES: &str = "
id: rule-1
language: TypeScript
rule: { pattern: Some($A) }
---
id: rule-2
language: TypeScript
rule: { pattern: None }
";

#[test]
fn test_sg_scan_multiple_rules_in_one_file() -> Result<()> {
  let dir = create_test_files([("rule.yml", MULTI_RULES), ("test.ts", "Some(123) + None")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "-r", "rule.yml"])
    .assert()
    .success()
    .stdout(contains("rule-1"))
    .stdout(contains("rule-2"))
    .stdout(contains("rule-3").not());
  Ok(())
}

// see #517, #668
#[test]
fn test_sg_scan_py_empty_text() -> Result<()> {
  let inline_rules = "{id: test, language: py, rule: {pattern: None}}";
  Command::new(cargo_bin!())
    .args(["scan", "--stdin", "--inline-rules", inline_rules])
    .write_stdin("\n\n\n\n\nNone")
    .assert()
    .stdout(contains("STDIN:6:1"));
  Ok(())
}

#[test]
fn test_sg_scan_html() -> Result<()> {
  let dir = create_test_files([
    ("rule.yml", RULE1),
    ("test.html", "<script lang=ts>Some(123)</script>"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "-r", "rule.yml", "--inspect=summary"])
    .assert()
    .success()
    .stdout(contains("on-rule"))
    .stdout(contains("script"))
    .stdout(contains("rule-3").not())
    .stderr(contains("scannedFileCount=1"))
    .stderr(contains("reportedDiagnosticCount=1"));
  Ok(())
}

#[test]
fn test_scan_unused_suppression() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/rule.yml", RULE1),
    ("test.ts", "None(123) // ast-grep-ignore"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan"])
    .assert()
    .success()
    .stdout(contains("unused-suppression"));
  Ok(())
}

#[test]
fn test_scan_update_all_removes_unused_suppression() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/rule.yml", RULE1),
    ("test.ts", "None(123) // ast-grep-ignore"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "--update-all", "--color", "never"])
    .assert()
    .success();
  let updated = std::fs::read_to_string(dir.path().join("test.ts"))?;
  assert!(!updated.contains("ast-grep-ignore"));
  Ok(())
}

#[test]
fn test_unused_suppression_only_in_scan() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/rule.yml", RULE1),
    ("test.ts", "None(123) // ast-grep-ignore"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "-r", "rules/rule.yml"])
    .assert()
    .success()
    .stdout(contains("unused-suppression").not());
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "--filter", "on-rule"])
    .assert()
    .success()
    .stdout(contains("unused-suppression").not());
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "--off", "on-rule"])
    .assert()
    .success()
    .stdout(contains("unused-suppression").not());
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "--inline-rules", RULE1])
    .assert()
    .success()
    .stdout(contains("unused-suppression").not());
  Ok(())
}

#[test]
fn test_scan_unused_suppression_off() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/rule.yml", RULE1),
    ("test.ts", "None(123) // ast-grep-ignore"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "--off"])
    .assert()
    .success();
  Ok(())
}

#[test]
fn test_severity_override() -> Result<()> {
  let dir = setup()?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "--error"])
    .assert()
    .failure()
    .stdout(contains("error"));
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "--error=on-rule"])
    .assert()
    .failure()
    .stdout(contains("error"));
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "--error=not-exist"])
    .assert()
    .success()
    .stdout(contains("warning"));
  Ok(())
}

#[test]
fn test_severity_threshold_filters_output_and_rule_tally() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/severity.yml", SEVERITY_RULES),
    ("test.ts", "Some(123)"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args([
      "scan",
      "--min-severity",
      "warning",
      "--color=never",
      "--report-style=short",
      "--inspect=summary",
    ])
    .assert()
    .failure()
    .stdout(contains("error-rule"))
    .stdout(contains("warning-rule"))
    .stdout(contains("info-rule").not())
    .stdout(contains("hint-rule").not())
    .stderr(contains("effectiveRuleCount=2,skippedRuleCount=2"))
    .stderr(contains("reportedDiagnosticCount=2"))
    .stderr(contains("1 error(s) found in code"));
  Ok(())
}

#[test]
fn test_severity_threshold_uses_overwritten_severity() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/severity.yml", SEVERITY_RULES),
    ("test.ts", "Some(123)"),
  ])?;

  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args([
      "scan",
      "--min-severity=error",
      "--warning=error-rule",
      "--json=compact",
    ])
    .assert()
    .success()
    .stdout(contains("error-rule").not());
  Ok(())
}

#[test]
fn test_min_severity_filters_all_stdin_rules() -> Result<()> {
  let inline_rule =
    "{id: hint-rule, severity: hint, language: ts, rule: {pattern: console.log($A)}}";
  Command::new(cargo_bin!())
    .args([
      "scan",
      "--stdin",
      "--min-severity=warning",
      "--inline-rules",
      inline_rule,
      "--json=compact",
    ])
    .write_stdin("console.log(123)")
    .assert()
    .success()
    .stdout(predicate::eq("[]\n"));
  Ok(())
}

#[test]
fn test_min_severity_filters_builtin_rules() -> Result<()> {
  let unused = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/rule.yml", RULE1),
    ("test.ts", "None(123) // ast-grep-ignore"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(unused.path())
    .args([
      "scan",
      "--min-severity=warning",
      "--hint=unused-suppression",
    ])
    .assert()
    .success()
    .stdout(contains("unused-suppression").not());

  let suppress_all = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/rule.yml", RULE1),
    ("test.ts", "Some(123) // ast-grep-ignore"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(suppress_all.path())
    .args(["scan", "--min-severity=error", "--warning=no-suppress-all"])
    .assert()
    .success()
    .stdout(contains("no-suppress-all").not());
  Ok(())
}

#[test]
fn test_severity_override_with_rule_path() -> Result<()> {
  let dir = setup()?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "--error", "--rule", "rules/on-rule.yml"])
    .assert()
    .failure()
    .stdout(contains("error"));
  Ok(())
}

#[test]
fn test_severity_override_with_inline_rule() -> Result<()> {
  let dir = create_test_files([("sgconfig.yml", CONFIG), ("test.ts", "Some(123)")])?;

  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "--error", "--inline-rules", RULE1])
    .assert()
    .failure()
    .stdout(contains("error"));

  Ok(())
}

#[test]
fn test_severity_override_with_inline_rule_and_stdin() -> Result<()> {
  Command::new(cargo_bin!())
    .args([
      "scan",
      "--error",
      "--stdin",
      "--inline-rules",
      "{language: ts, rule: {pattern: console.log($A)}}",
      "--json",
    ])
    .write_stdin("console.log(123)")
    .assert()
    .failure()
    .stdout(contains("error"));
  Ok(())
}

const PY_RULE: &str = r"
id: transform-indent
language: python
rule: { pattern: 'class $CN(): $A' }
transform:
  AR:
    substring: { source: $A }
fix: |-
  class $CN():
      $AR
";

const PY_FILE: &str = r"
if something:
    class B():
        def replace(self):
        print(self1)
";

#[test]
fn test_transform_indent() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/rule.yml", PY_RULE),
    ("test.py", PY_FILE),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan"])
    .assert()
    .success()
    .stdout(contains("print").not())
    .stdout(contains("transform-indent"));
  Ok(())
}

const LABEL_RULE: &str = r"
id: label-test
language: TypeScript
rule: { all: [pattern: Some($A), pattern: $B] }
labels:
  A:
    style: primary
    message: primary-label
  B:
    style: secondary
    message: secondary-label
";

#[test]
fn test_label() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/rule.yml", LABEL_RULE),
    ("test.ts", "Some(123) + None"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan"])
    .assert()
    .success()
    .stdout(contains("primary-label"))
    .stdout(contains("secondary-label"))
    .stdout(contains(" -----^^^-")) // a label range test
    .stdout(contains(" -----^^^--").not());
  Ok(())
}
const FILE_RULE: &str = "
id: file-rule
message: test rule
language: TypeScript
rule: { pattern: Some($A) }
files: [ test/*.ts ]
";

#[test]
fn test_file() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/rule.yml", FILE_RULE),
    ("test/hit.ts", "Some(123)"),
    ("not.ts", "Some(456)"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path().join("test"))
    .args(["scan"])
    .assert()
    .success()
    .stdout(contains("hit.ts"))
    .stdout(contains("not.ts").not());
  Command::new(cargo_bin!())
    .current_dir(dir.path().join("test"))
    .args(["scan", "-c", "../sgconfig.yml"])
    .assert()
    .success()
    .stdout(contains("hit.ts"))
    .stdout(contains("not.ts").not());
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "-c", "sgconfig.yml"])
    .assert()
    .success()
    .stdout(contains("hit.ts"))
    .stdout(contains("not.ts").not());
  Ok(())
}

const MAX_DIAG_RULE: &str = "
id: max-result-rule
message: test rule
severity: warning
language: TypeScript
rule: { pattern: Some($A) }
";

#[test]
fn test_max_diagnostics_shown() -> Result<()> {
  // Create 4 files, each with one match
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/rule.yml", MAX_DIAG_RULE),
    ("a.ts", "Some(1)"),
    ("b.ts", "Some(2)"),
    ("c.ts", "Some(3)"),
    ("d.ts", "Some(4)"),
  ])?;
  // With --max-results=2, should only output 2 matches
  let output = Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "--json", "--max-results=2"])
    .assert()
    .success()
    .get_output()
    .stdout
    .clone();
  let json: Value = from_slice(&output)?;
  let matches = json.as_array().expect("should be array");
  assert_eq!(matches.len(), 2, "should output exactly 2 matches");
  Ok(())
}

#[test]
fn test_max_diagnostics_shown_single_file() -> Result<()> {
  // Single file with 4 matches
  let dir = create_test_files([
    ("sgconfig.yml", CONFIG),
    ("rules/rule.yml", MAX_DIAG_RULE),
    ("test.ts", "Some(1); Some(2); Some(3); Some(4)"),
  ])?;
  // With --max-results=2, should only output 2 matches
  let output = Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "--json", "--max-results=2"])
    .assert()
    .success()
    .get_output()
    .stdout
    .clone();
  let json: Value = from_slice(&output)?;
  let matches = json.as_array().expect("should be array");
  assert_eq!(
    matches.len(),
    2,
    "should output exactly 2 matches from single file"
  );
  Ok(())
}

#[test]
fn test_max_diagnostics_shown_stdin() -> Result<()> {
  // Test --max-results with stdin input
  let input = "Some(1); Some(2); Some(3); Some(4)";
  let output = Command::new(cargo_bin!())
    .args([
      "scan",
      "--stdin",
      "--json",
      "--inspect=summary",
      "--inline-rules",
      MAX_DIAG_RULE,
      "--max-results=2",
    ])
    .write_stdin(input)
    .assert()
    .success()
    .stderr(contains("reportedDiagnosticCount=2"))
    .get_output()
    .stdout
    .clone();
  let json: Value = from_slice(&output)?;
  let matches = json.as_array().expect("should be array");
  assert_eq!(
    matches.len(),
    2,
    "should output exactly 2 matches from stdin"
  );
  Ok(())
}

#[test]
fn test_yaml_sgconfig_extension() -> Result<()> {
  let dir = create_test_files([("sgconfig.yaml", CONFIG), ("rules/rule.yml", FILE_RULE)])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan"])
    .assert()
    .success();
  Ok(())
}

#[test]
fn test_rule_dir_ignores_parent_gitignore() -> Result<()> {
  let dir = TempDir::new()?;
  let venv = dir.path().join(".venv");
  let rules = venv.join("rules");
  let src = dir.path().join("src");
  std::fs::create_dir(dir.path().join(".git"))?;
  std::fs::create_dir_all(&rules)?;
  std::fs::create_dir_all(&src)?;
  std::fs::write(venv.join(".gitignore"), "*\n")?;
  std::fs::write(venv.join("sgconfig.yml"), "ruleDirs:\n- rules\n")?;
  std::fs::write(rules.join("no-print.yml"), UNFIXABLE_JS_RULE)?;
  std::fs::write(src.join("example.js"), "console.log('hello')\n")?;

  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args([
      "scan",
      "--config",
      ".venv/sgconfig.yml",
      "--color",
      "never",
      "src",
    ])
    .assert()
    .success()
    .stdout(contains("no-console"));
  Ok(())
}

#[test]
fn test_sg_scan_sarif_output() -> Result<()> {
  let dir = setup()?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "--format", "sarif"])
    .assert()
    .success()
    .stdout(contains("\"version\": \"2.1.0\""))
    .stdout(contains("\"runs\""))
    .stdout(contains("\"results\""))
    .stdout(contains("\"ruleId\": \"on-rule\""))
    .stdout(predicate::function(|output: &str| {
      // Verify it's valid JSON
      from_slice::<Value>(output.as_bytes()).is_ok()
    }));
  Ok(())
}

#[test]
fn test_sg_scan_sarif_with_fixes() -> Result<()> {
  let rule = "
id: use-let
message: Use let instead of var
severity: error
language: JavaScript
rule:
  pattern: var $VAR = $VAL
fix: let $VAR = $VAL
";
  let dir = create_test_files([("rule.yml", rule), ("test.js", "var x = 123;")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "-r", "rule.yml", "--format", "sarif"])
    .assert()
    .stdout(contains("\"fixes\""))
    .stdout(contains("\"artifactChanges\""))
    .stdout(contains("\"replacements\""))
    .stdout(contains("\"deletedRegion\""))
    .stdout(contains("\"insertedContent\""))
    .stdout(predicate::function(|output: &str| {
      from_slice::<Value>(output.as_bytes()).is_ok()
    }));
  Ok(())
}

#[test]
fn test_status_code_success_with_no_match() -> Result<()> {
  let dir = create_test_files([("rule.yml", RULE1)])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "-r", "rule.yml"])
    .assert()
    .stdout(predicate::str::is_empty())
    .success();
  Ok(())
}

const GLOBAL_UTIL_RULE: &str = "
id: hook
language: TypeScript
rule:
  kind: arrow_function
";

const GLOBAL_UTIL_CONSUMER: &str = "id: p\nlanguage: TypeScript\nrule: { matches: hook }";

#[test]
fn test_scan_ad_hoc_rules_with_util_dirs() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", "ruleDirs: [rules]\nutilDirs: [utils]"),
    ("utils/hook.yml", GLOBAL_UTIL_RULE),
    ("rule.yml", GLOBAL_UTIL_CONSUMER),
    ("test.ts", "const f = () => 1;"),
  ])?;

  // Explicit config path, scanning files.
  for args in [
    vec![
      "scan",
      "--config",
      "sgconfig.yml",
      "--rule",
      "rule.yml",
      "--json",
    ],
    vec![
      "scan",
      "--config",
      "sgconfig.yml",
      "--inline-rules",
      GLOBAL_UTIL_CONSUMER,
      "--json",
    ],
  ] {
    Command::new(cargo_bin!())
      .current_dir(dir.path())
      .args(args)
      .assert()
      .success()
      .stdout(contains("\"ruleId\": \"p\""))
      .stdout(contains("\"text\": \"() => 1\""));
  }

  // Implicit config discovery, parsing code from stdin.
  for args in [
    vec!["scan", "--stdin", "--rule", "rule.yml", "--json"],
    vec![
      "scan",
      "--stdin",
      "--inline-rules",
      GLOBAL_UTIL_CONSUMER,
      "--json",
    ],
  ] {
    Command::new(cargo_bin!())
      .current_dir(dir.path())
      .args(args)
      .write_stdin("const f = () => 1;")
      .assert()
      .success()
      .stdout(contains("\"ruleId\": \"p\""))
      .stdout(contains("\"text\": \"() => 1\""));
  }
  Ok(())
}

#[test]
fn test_scan_rule_without_project_from_stdin() -> Result<()> {
  let dir = create_test_files([("rule.yml", RULE1)])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "--stdin", "--rule", "rule.yml", "--json"])
    .write_stdin("Some(123)")
    .assert()
    .success()
    .stdout(contains("\"ruleId\": \"on-rule\""));
  Ok(())
}

#[test]
fn test_scan_inline_rules_no_id() -> Result<()> {
  Command::new(cargo_bin!())
    .args([
      "scan",
      "--stdin",
      "--inline-rules",
      "{language: ts, rule: {pattern: console.log($A)}}",
      "--json",
    ])
    .write_stdin("console.log(123)")
    .assert()
    .success()
    .stdout(contains("\"text\": \"console.log(123)\""));
  Ok(())
}

#[test]
fn test_scan_rule_id_defaults_to_filename() -> Result<()> {
  let rule = "
language: TypeScript
rule: { pattern: Some($A) }
";
  let dir = create_test_files([("no-some-call.yml", rule), ("test.ts", "Some(123)")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "-r", "no-some-call.yml", "--json"])
    .assert()
    .success()
    .stdout(contains("no-some-call"));
  Ok(())
}

#[test]
fn test_scan_explicit_id_not_overwritten() -> Result<()> {
  let rule = "
id: my-explicit-id
language: TypeScript
rule: { pattern: Some($A) }
";
  let dir = create_test_files([("other-name.yml", rule), ("test.ts", "Some(123)")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "-r", "other-name.yml", "--json"])
    .assert()
    .success()
    .stdout(contains("my-explicit-id"));
  Ok(())
}

#[test]
fn test_scan_multi_rule_file_auto_numbered_ids() -> Result<()> {
  let rules = "
language: TypeScript
rule: { pattern: Some($A) }
---
language: TypeScript
rule: { pattern: None }
";
  let dir = create_test_files([("my-rules.yml", rules), ("test.ts", "Some(123)\nNone")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "-r", "my-rules.yml", "--json"])
    .assert()
    .success()
    .stdout(contains("my-rules-0"))
    .stdout(contains("my-rules-1"));
  Ok(())
}

#[test]
fn test_scan_multi_rule_file_mixed_ids() -> Result<()> {
  let rules = "
id: first-rule
language: TypeScript
rule: { pattern: Some($A) }
---
language: TypeScript
rule: { pattern: None }
---
id: third-rule
language: TypeScript
rule: { pattern: 'hello' }
";
  let dir = create_test_files([
    ("my-rules.yml", rules),
    ("test.ts", "Some(123)\nNone\nhello"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "-r", "my-rules.yml", "--json"])
    .assert()
    .success()
    .stdout(contains("first-rule"))
    .stdout(contains("my-rules-1"))
    .stdout(contains("third-rule"))
    .stdout(contains("my-rules-0").not())
    .stdout(contains("my-rules-2").not());
  Ok(())
}

#[test]
fn test_scan_multi_rule_file_with_explicit_ids() -> Result<()> {
  let rules = "
id: find-some
language: TypeScript
rule: { pattern: Some($A) }
---
id: find-none
language: TypeScript
rule: { pattern: None }
";
  let dir = create_test_files([("my-rules.yml", rules), ("test.ts", "Some(123)\nNone")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan", "-r", "my-rules.yml", "--json"])
    .assert()
    .success()
    .stdout(contains("find-some"))
    .stdout(contains("find-none"));
  Ok(())
}

#[test]
fn test_scan_duplicate_default_ids() -> Result<()> {
  let rule = "
language: TypeScript
rule: { pattern: Some($A) }
";
  let dir = create_test_files([
    ("sgconfig.yml", "ruleDirs:\n- rules"),
    ("rules/check.yml", rule),
    ("rules/check.yaml", rule),
    ("test.ts", "Some(123)"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan"])
    .assert()
    .failure()
    .stderr(contains("Duplicate rule id `check`"));
  Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn test_scan_invalid_rule_id() -> Result<()> {
  use std::ffi::OsStr;
  use std::os::unix::ffi::OsStrExt;
  let dir = TempDir::new()?;
  let rules_dir = dir.path().join("rules");
  std::fs::create_dir_all(&rules_dir)?;
  std::fs::write(dir.path().join("sgconfig.yml"), "ruleDirs:\n- rules")?;
  std::fs::write(
    rules_dir.join(OsStr::from_bytes(b"\xff.yml")),
    "language: TypeScript\nrule: { pattern: Some($A) }",
  )?;
  std::fs::write(dir.path().join("test.ts"), "Some(123)")?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["scan"])
    .assert()
    .failure()
    .stderr(contains("Cannot infer rule id"));
  Ok(())
}
