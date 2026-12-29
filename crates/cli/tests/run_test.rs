mod common;

use anyhow::Result;
use assert_cmd::{Command, cargo_bin};
use common::create_test_files;
use predicates::prelude::*;
use predicates::str::contains;

#[test]
fn test_simple_infer_lang() -> Result<()> {
  let dir = create_test_files([("a.ts", "console.log(123)"), ("b.rs", "console.log(456)")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["-p", "console.log($A)"])
    .assert()
    .success()
    .stdout(contains("console.log(123)"))
    .stdout(contains("console.log(456)"));
  Ok(())
}

#[test]
fn test_simple_specific_lang() -> Result<()> {
  let dir = create_test_files([("a.ts", "console.log(123)"), ("b.rs", "console.log(456)")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["-p", "console.log($A)", "-l", "rs"])
    .assert()
    .success()
    .stdout(contains("console.log(123)").not())
    .stdout(contains("console.log(456)"));
  Ok(())
}

#[test]
fn test_strictness_finds_code_without_pattern_text() -> Result<()> {
  let dir = create_test_files([("a.ts", "let a = 1"), ("b.ts", "let b = 2")])?;
  let run = |strictness| {
    Command::new(cargo_bin!())
      .current_dir(dir.path())
      .args(["-p", "const $A = 1", "--strictness", strictness])
      .assert()
      .success()
      .stdout(contains("let a = 1"))
  };
  run("ast");
  run("relaxed");
  run("signature").stdout(contains("let b = 2"));
  Ok(())
}

#[test]
fn test_kind_selector() -> Result<()> {
  let dir = create_test_files([("a.js", "test(123)\nconst test = 456")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["run", "-k", "call_expression > identifier", "-l", "js"])
    .assert()
    .success()
    .stdout(contains("test(123)"))
    .stdout(contains("const test = 456").not());
  Ok(())
}

#[test]
fn test_default_run_with_kind_selector() -> Result<()> {
  let dir = create_test_files([("a.js", "test(123)\nconst test = 456")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["-k", "call_expression > identifier", "-l", "js"])
    .assert()
    .success()
    .stdout(contains("test(123)"))
    .stdout(contains("const test = 456").not());
  Ok(())
}

#[test]
fn test_kind_selector_error_context() -> Result<()> {
  let dir = create_test_files([("a.js", "test(123)")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["run", "-k", "call_expression >", "-l", "js"])
    .assert()
    .failure()
    .stderr(contains("Cannot parse kind as a valid selector."));
  Ok(())
}

#[test]
fn test_js_in_html() -> Result<()> {
  let dir = create_test_files([
    ("a.html", "<script>alert(1)</script>"),
    ("b.js", "alert(456)"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["-p", "alert($A)", "-l", "js"])
    .assert()
    .success()
    .stdout(contains("alert(1)"))
    .stdout(contains("alert(456)"));
  Ok(())
}

#[test]
fn test_outline_javascript_in_vue_as_html() -> Result<()> {
  let dir = create_test_files([
    (
      "sgconfig.yml",
      r#"ruleDirs: []
languageGlobs:
  html:
    - "*.vue"
"#,
    ),
    (
      "component.vue",
      r#"<template><main>Hello</main></template>
<script lang="typescript">
export function greet(name: string) {
  return `Hello ${name}`;
}
</script>"#,
    ),
  ])?;

  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["outline", "component.vue", "--json=compact"])
    .assert()
    .success()
    .stdout(contains(r#""language":"Html""#))
    .stdout(contains(r#""name":"greet""#));
  Ok(())
}

/// Verifies that outline honors project-configured hidden-file searches.
#[test]
fn test_outline_no_ignore_from_config() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", "ruleDirs: []\nnoIgnore:\n  - hidden\n"),
    (".hidden.js", "export function hiddenFunction() {}"),
  ])?;

  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["outline", ".", "--json=compact"])
    .assert()
    .success()
    .stdout(contains(r#""name":"hiddenFunction""#));
  Ok(())
}

#[test]
fn test_outline_javascript_in_html_stdin() -> Result<()> {
  Command::new(cargo_bin!())
    .args(["outline", "--stdin", "--lang", "html", "--json=compact"])
    .write_stdin(
      r#"<script lang="typescript">
export function greet(name: string) {
  return `Hello ${name}`;
}
</script>"#,
    )
    .assert()
    .success()
    .stdout(contains(r#""path":"STDIN""#))
    .stdout(contains(r#""language":"Html""#))
    .stdout(contains(r#""name":"greet""#));
  Ok(())
}

#[test]
fn test_outline_markdown_headings() -> Result<()> {
  let dir = create_test_files([(
    "guide.md",
    r#"# Introduction

Usage
=====

###### Details

References
----------

```markdown
# Not a heading
```
"#,
  )])?;

  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["outline", "guide.md", "--json=compact"])
    .assert()
    .success()
    .stdout(contains(r#""language":"Markdown""#))
    .stdout(contains(r#""name":"Introduction""#))
    .stdout(contains(r#""name":"Usage""#))
    .stdout(contains(r#""name":"Details""#))
    .stdout(contains(r#""name":"References""#))
    .stdout(contains(r#""name":"Not a heading""#).not());
  Ok(())
}

#[test]
fn test_outline_project_rules_are_additive() -> Result<()> {
  let dir = create_test_files([
    (
      "sgconfig.yml",
      "ruleDirs: []\noutlineRules:\n  javascript: extra.yml\ncustomLanguages:\n  unused:\n    libraryPath: missing.so\n    extensions: [unused]\n    outlineRules: missing.yml\n",
    ),
    (
      "extra.yml",
      r#"id: project-call
language: JavaScript
role: item
symbolType: function
rule:
  pattern: console.log($ARG)
name: project-note
"#,
    ),
    (
      "cli.yml",
      r#"id: cli-call
language: JavaScript
role: item
symbolType: function
rule:
  pattern: console.warn($ARG)
name: cli-note
"#,
    ),
    (
      "a.js",
      "function builtin() {}\nconsole.log('note');\nconsole.warn('cli');",
    ),
  ])?;

  // Bundled, project, and explicitly supplied rules are all retained.
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args([
      "outline",
      "a.js",
      "--outline-rules",
      "cli.yml",
      "--json=compact",
    ])
    .assert()
    .success()
    .stdout(contains(r#""name":"builtin""#))
    .stdout(contains(r#""name":"project-note""#))
    .stdout(contains(r#""name":"cli-note""#));

  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["outline", "a.js", "--json=compact"])
    .assert()
    .success()
    .stdout(contains(r#""name":"builtin""#))
    .stdout(contains(r#""name":"project-note""#));
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args([
      "outline",
      "a.js",
      "--no-default-outline-rules",
      "--json=compact",
    ])
    .assert()
    .success()
    .stdout(contains(r#""name":"project-note""#))
    .stdout(contains(r#""name":"builtin""#).not());
  Ok(())
}

#[test]
fn test_outline_project_rules_are_config_relative() -> Result<()> {
  let dir = create_test_files([
    (
      "config/sgconfig.yml",
      "ruleDirs: []\noutlineRules:\n  js: extra.yml\n",
    ),
    (
      "config/extra.yml",
      "id: project-call\nlanguage: JavaScript\nrole: item\nsymbolType: function\nrule:\n  pattern: console.log($ARG)\nname: project-note\n",
    ),
    ("a.js", "console.log('note');"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args([
      "--config",
      "config/sgconfig.yml",
      "outline",
      "a.js",
      "--json=compact",
    ])
    .assert()
    .success()
    .stdout(contains(r#""name":"project-note""#));
  Ok(())
}

#[test]
fn test_outline_project_rule_errors() -> Result<()> {
  for (file, message) in [
    ("missing.yml", "Cannot read outline rules"),
    ("invalid.yml", "Cannot parse outline rules"),
  ] {
    let config = format!("ruleDirs: []\noutlineRules:\n  javascript: {file}\n");
    let dir = create_test_files([
      ("sgconfig.yml", config.as_str()),
      ("invalid.yml", "["),
      ("a.js", "console.log('note');"),
    ])?;
    Command::new(cargo_bin!())
      .current_dir(dir.path())
      .args(["outline", "a.js"])
      .assert()
      .failure()
      .stderr(contains(message))
      .stderr(contains(file));
    // Other commands do not read outline rule files.
    Command::new(cargo_bin!())
      .current_dir(dir.path())
      .args(["run", "-p", "console.log($ARG)", "a.js"])
      .assert()
      .success()
      .stdout(contains("console.log('note')"));
  }
  Ok(())
}

#[test]
fn test_rewrite_js_in_html() -> Result<()> {
  let dir = create_test_files([("a.html", "<script>alert(1)</script>")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["-p", "alert($A)", "-r", "alert(456)"])
    .assert()
    .success()
    .stdout(contains("alert(1)"))
    .stdout(contains("alert(456)"));
  Ok(())
}

#[test]
fn test_update_all_rewrites_every_script_in_html() -> Result<()> {
  let html = r#"<script>var a = 1</script>
<script>var b = 2</script>
<script lang="ts">var c = 3</script>
"#;
  let js_only = html.replacen("var", "let", 2);
  let all = html.replace("var", "let");
  let rewrite = ["-p", "var $A = $B", "-r", "let $A = $B", "-U"];
  for (lang, count, expected) in [(&["-l", "js"][..], 2, js_only), (&[], 3, all)] {
    let dir = create_test_files([("a.html", html)])?;
    Command::new(cargo_bin!())
      .current_dir(dir.path())
      .args(rewrite)
      .args(lang)
      .assert()
      .success()
      .stderr(contains(format!("Applied {count} changes")));
    let updated = std::fs::read_to_string(dir.path().join("a.html"))?;
    assert_eq!(updated, expected);
  }
  Ok(())
}

#[test]
fn test_update_all_repeats_rewrite_passes() -> Result<()> {
  // nested matches are not reentrant, so each pass only unwraps the outermost call
  let source = "foo(foo(foo(1)))";
  for (flag, expected) in [
    ("-U", "foo(foo(1))"),
    ("--update-all=1", "foo(foo(1))"),
    ("--update-all=2", "foo(1)"),
    ("-U=10", "1"), // stops once no further change is made
  ] {
    let dir = create_test_files([("a.js", source)])?;
    Command::new(cargo_bin!())
      .current_dir(dir.path())
      .args(["-p", "foo($A)", "-r", "$A", flag])
      .assert()
      .success();
    let updated = std::fs::read_to_string(dir.path().join("a.js"))?;
    assert_eq!(updated, expected, "{flag}");
  }
  Ok(())
}

#[test]
fn test_update_all_repeat_rejects_stdin() -> Result<()> {
  Command::new(cargo_bin!())
    .args([
      "-p",
      "foo($A)",
      "-r",
      "$A",
      "-l",
      "js",
      "--stdin",
      "--update-all=2",
    ])
    .write_stdin("foo(foo(1))")
    .assert()
    .code(7)
    .stderr(contains("Repeated rewrite is incompatible"));
  Ok(())
}

#[test]
fn test_update_all_repeat_prints_trace_once() -> Result<()> {
  let dir = create_test_files([("a.js", "foo(foo(foo(1)))")])?;
  let output = Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["-p", "foo($A)", "-r", "$A", "-U=10", "--inspect=summary"])
    .assert()
    .success()
    .get_output()
    .clone();
  let stderr = String::from_utf8(output.stderr)?;
  assert_eq!(stderr.matches("scannedFileCount").count(), 1, "{stderr}");
  assert!(stderr.contains("scannedFileCount=1"), "{stderr}");
  Ok(())
}

#[test]
fn test_update_all_repeat_keeps_first_pass_matches() -> Result<()> {
  // the pattern has an ERROR node, the converged last pass matching nothing is not an error
  let dir = create_test_files([("a.js", "foo(foo(1)) +")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["-p", "foo($A) +", "-r", "$A +", "-l", "js", "-U=5"])
    .assert()
    .success()
    .stderr(contains("ERROR node").not());
  let updated = std::fs::read_to_string(dir.path().join("a.js"))?;
  assert_ne!(updated, "foo(foo(1)) +");
  Ok(())
}

#[test]
fn test_inspect() -> Result<()> {
  let dir = create_test_files([("a.js", "alert(1)"), ("b.js", "alert(456)")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["-p", "alert($A)", "-l", "js", "--inspect", "entity"])
    .assert()
    .success()
    .stdout(contains("alert(1)"))
    .stderr(contains("scannedFileCount=2"));
  Ok(())
}

#[test]
fn test_inspect_skipped_file() -> Result<()> {
  let dir = create_test_files([("a.js", "alert(1)"), ("empty.js", "")])?;
  // GBK-encoded comment, not valid UTF-8
  std::fs::write(dir.path().join("gbk.js"), b"alert(2) // \xd6\xd0\xce\xc4")?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["-p", "alert($A)", "-l", "js", "--inspect", "entity"])
    .assert()
    .success()
    .stderr(contains("sg: entity|file|gbk.js: skipped=invalidUtf8"))
    .stderr(contains("sg: entity|file|empty.js: skipped=emptyFile"))
    .stderr(contains("sg: entity|file|gbk.js: language").not())
    .stderr(contains("scannedFileCount=3,skippedFileCount=2"));
  Ok(())
}

#[test]
fn test_status_code_fail_with_no_match() -> Result<()> {
  let dir = create_test_files([("a.js", "alert(1)")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["-p", "no-match"])
    .assert()
    .failure()
    .stdout(predicate::str::is_empty());
  Ok(())
}

#[test]
fn test_debug_query() -> Result<()> {
  // should not print pattern if invalid
  Command::new(cargo_bin!())
    .args(["-p", "foo;bar;", "-l", "js", "--debug-query"])
    .assert()
    .failure()
    .stderr(contains("Debug Pattern").not())
    .stderr(contains("Cannot parse query as a valid pattern"));

  // should  print debug tree even for invalid pattern
  Command::new(cargo_bin!())
    .args(["-p", "foo;bar;", "-l", "js", "--debug-query=ast"])
    .assert()
    .failure()
    .stderr(contains("Debug AST"))
    .stderr(contains("Cannot parse query as a valid pattern"));

  Ok(())
}

#[test]
fn test_config_arg_in_default_run() -> Result<()> {
  let dir = create_test_files([("sgconfig.yml", "ruleDirs: []"), ("test.js", "alert(123)")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["-p", "alert($A)", "-c", "sgconfig.yml", "test.js"])
    .assert()
    .success()
    .stdout(contains("alert(123)"));
  Ok(())
}

/// Verifies that run honors project-configured hidden-file searches.
#[test]
fn test_no_ignore_from_config() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", "ruleDirs: []\nnoIgnore:\n  - hidden\n"),
    (".hidden.js", "alert(123)"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["-p", "alert($A)", "-l", "js"])
    .assert()
    .success()
    .stdout(contains("alert(123)"));
  Ok(())
}

#[test]
fn test_cli_no_ignore_overrides_config() -> Result<()> {
  let dir = create_test_files([
    ("sgconfig.yml", "ruleDirs: []\nnoIgnore: [hidden]\n"),
    (".hidden/a.js", "alert(123)"),
    ("visible.js", "alert(456)"),
  ])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["-p", "alert($A)", "-l", "js", "--no-ignore", "vcs"])
    .assert()
    .success()
    .stdout(contains("alert(456)"))
    .stdout(contains("alert(123)").not());
  Ok(())
}

#[test]
fn test_trace_default_project() -> Result<()> {
  let dir = create_test_files([("sgconfig.yml", "ruleDirs: []")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["-p", "alert($A)", "--inspect=summary"])
    .assert()
    .failure()
    .stderr(contains("isProject=true,projectDir"));
  Ok(())
}

#[test]
fn test_trace_project() -> Result<()> {
  let dir = create_test_files([("not.yml", "ruleDirs: []")])?;
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["-p", "alert($A)", "--inspect=summary"])
    .assert()
    .failure()
    .stderr(contains("isProject=false"));
  Command::new(cargo_bin!())
    .current_dir(dir.path())
    .args(["run", "-c=not.yml", "-p", "alert($A)", "--inspect=summary"])
    .assert()
    .failure()
    .stderr(contains("isProject=true,projectDir"));
  Ok(())
}
