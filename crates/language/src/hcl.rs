#![cfg(test)]
use super::*;
use crate::test::{test_match_lang, test_non_match_lang, test_replace_lang};

fn test_match(s1: &str, s2: &str) {
  test_match_lang(s1, s2, Hcl)
}

#[test]
fn test_hcl_pattern() {
  test_match("$A = $B", r#"foo = "bar""#);
  test_match(
    "resource $TYPE $NAME $BODY",
    r#"resource "aws_instance" "example" { ami = "ami-123" }"#,
  );
  test_match(
    "$BLOCK $BODY",
    r#"terraform { required_providers { aws = { source = "hashicorp/aws" } } }"#,
  );
  test_match(
    "variable $NAME $CONFIG",
    r#"variable "region" { default = "us-west-2" }"#,
  );
  test_match(
    "output $NAME $VALUE",
    r#"output "instance_ip" { value = aws_instance.example.public_ip }"#,
  );
  test_match("$VAR = [$$$ITEMS]", r#"tags = ["production", "web"]"#);
  test_match(
    "$VAR = { $$$PAIRS }",
    r#"labels = { environment = "prod", team = "backend" }"#,
  );
  test_match(r#"$VAR = "$CONTENT""#, r#"name = "instance""#);
}

fn test_replace(src: &str, pattern: &str, replacer: &str) -> String {
  test_replace_lang(src, pattern, replacer, Hcl)
}

#[test]
fn test_hcl_replace() {
  let ret = test_replace(r#"foo = "bar""#, r#"$A = $B"#, r#"$B = $A"#);
  assert_eq!(ret, r#""bar" = foo"#);

  let ret = test_replace(
    r#"resource "aws_instance" "example" { ami = "ami-123" }"#,
    r#"resource $TYPE $NAME $BODY"#,
    r#"resource $NAME $TYPE $BODY"#,
  );
  assert_eq!(
    ret,
    r#"resource "example" "aws_instance" { ami = "ami-123" }"#
  );

  let ret = test_replace(
    r#"variable "region" { default = "us-west-2" }"#,
    r#"variable "region" { default = $DEFAULT }"#,
    r#"variable "region" { default = "eu-west-1" }"#,
  );
  assert_eq!(ret, r#"variable "region" { default = "eu-west-1" }"#);
}

#[test]
fn test_hcl_multi_meta_in_block_body() {
  use ast_grep_core::{Pattern, matcher::MatcherExt};

  let source = r#"resource "aws_instance" "web" {
  ami           = "ami-123"
  instance_type = "t3.micro"
  nested {
    enabled = true
  }
}"#;
  for query in [
    r#"resource "aws_instance" $NAME { $$$BODY }"#,
    "resource \"aws_instance\" $NAME {\n  $$$BODY\n}",
  ] {
    let pattern = Pattern::try_new(query, Hcl).unwrap();
    let root = Hcl.ast_grep(source);
    let found = pattern.find_node(root.root()).expect(query);
    let captured = found.get_env().get_multiple_matches("BODY");
    let texts: Vec<_> = captured.iter().map(|n| n.text().to_string()).collect();
    assert_eq!(
      texts,
      vec![
        "ami           = \"ami-123\"",
        "instance_type = \"t3.micro\"",
        "nested {\n    enabled = true\n  }"
      ]
    );
  }

  test_match(r#"resource "aws_instance" $NAME { $$$ }"#, source);
  test_match(
    r#"resource "aws_eip" $NAME { $$$BODY }"#,
    r#"resource "aws_eip" "ip" {}"#,
  );
  test_match(
    r#"resource $TYPE $NAME { $$$ instance_type = $T $$$ }"#,
    source,
  );
  test_match(
    "terraform { required_providers { $$$PROVIDERS } }",
    r#"terraform { required_providers { aws = { source = "hashicorp/aws" } } }"#,
  );
  test_match(
    r#"resource $TYPE $NAME {
  $$$BEFORE
  instance_type = $T
  nested { $$$INNER }
}"#,
    source,
  );
}

#[test]
fn test_hcl_body_wildcards_preserve_other_contexts() {
  test_match("$VAR = [$$$ITEMS]", r#"tags = ["production", "web"]"#);
  test_match(
    "$VAR = { $$$PAIRS }",
    r#"labels = { environment = "prod", team = "backend" }"#,
  );
  test_match(
    r#"resource $TYPE $NAME {
  tags = { $$$PAIRS }
  items = [$$$ITEMS]
  $$$REST
}"#,
    r#"resource "a" "b" {
  tags = { environment = "prod" }
  items = [1, 2]
  enabled = true
}"#,
  );
  test_match("terraform { $$$INNER {} }", "terraform { providers {} }");
  let root = Hcl.ast_grep("terraform { providers { a = 1 } }");
  let pattern = ast_grep_core::Pattern::new("terraform { $$$INNER {} }", Hcl);
  use ast_grep_core::matcher::MatcherExt;
  assert!(pattern.find_node(root.root()).is_none());
}

#[test]
fn test_hcl_replace_with_body_wildcard() {
  let ret = test_replace(
    "resource \"a\" \"b\" {\n  x = 1\n  y = 2\n}",
    "resource $TYPE $NAME { $$$BODY }",
    "resource $NAME $TYPE {\n  $$$BODY\n}",
  );
  assert_eq!(ret, "resource \"b\" \"a\" {\n  x = 1\n  y = 2\n}");
}

#[test]
fn test_hcl_contextual_body_wildcard() {
  use ast_grep_core::{Pattern, matcher::MatcherExt};
  let pattern = Pattern::contextual(r#"resource "a" "b" { $$$BODY }"#, "block", Hcl).unwrap();
  assert!(!pattern.has_error());
  let root = Hcl.ast_grep(r#"resource "a" "b" { x = 1 }"#);
  let found = pattern.find_node(root.root()).unwrap();
  assert_eq!(found.get_env().get_multiple_matches("BODY").len(), 1);
}

#[test]
fn test_hcl_empty_trailing_body_wildcard() {
  let source = "resource \"a\" \"b\" {\n  instance_type = \"t3.micro\"\n}";
  test_match(
    "resource $TYPE $NAME { $$$ instance_type = $T $$$AFTER }",
    source,
  );
  test_non_match_lang(
    "resource $TYPE $NAME { $$$ instance_type = $T ami = $A $$$AFTER }",
    source,
    Hcl,
  );
  let root = Hcl.ast_grep("resource \"a\" \"b\" {\n  # only a comment\n}");
  use ast_grep_core::matcher::MatcherExt;
  let pattern = ast_grep_core::Pattern::new("resource $TYPE $NAME { $$$BODY }", Hcl);
  let found = pattern.find_node(root.root()).unwrap();
  assert!(found.get_env().get_multiple_matches("BODY").is_empty());
}
