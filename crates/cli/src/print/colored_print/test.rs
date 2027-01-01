#![cfg(test)]

use super::*;
use ast_grep_config::{Fixer, GlobalRules, from_yaml_string};
use ast_grep_core::Pattern;
use ast_grep_language::{LanguageExt, SupportLang};
use codespan_reporting::term::termcolor::Buffer;

use std::fmt::Write;

fn make_test_printer() -> ColoredPrinter<Buffer> {
  ColoredPrinter::new(Buffer::no_color()).color(ColorChoice::Never)
}
fn get_text(printer: &ColoredPrinter<Buffer>) -> String {
  let buffer = &printer.writer;
  let bytes = buffer.as_slice();
  std::str::from_utf8(bytes)
    .expect("buffer should be valid utf8")
    .to_owned()
}

#[test]
fn test_empty_printer() {
  let printer = make_test_printer();
  assert_eq!(get_text(&printer), "");
}

// source, pattern, debug note
type Case<'a> = (&'a str, &'a str, &'a str);

const MATCHES_CASES: &[Case] = &[
  ("let a = 123", "a", "Simple match"),
  ("Some(1), Some(2), Some(3)", "Some", "Same line match"),
  (
    "Some(1), Some(2)\nSome(3), Some(4)",
    "Some",
    "Multiple line match",
  ),
  (
    "import a from 'b';import a from 'b';",
    "import a from 'b';",
    "immediate following but not overlapping",
  ),
  ("Some(Some(123))", "Some($A)", "overlapping"),
];
#[test]
fn test_print_matches() {
  let lang = SgLang::from(SupportLang::Tsx);
  for &(source, pattern, note) in MATCHES_CASES {
    // heading is required for CI
    let mut printer = make_test_printer().heading(Heading::Always);
    let grep = lang.ast_grep(source);
    let matches = grep.root().find_all(pattern).collect();
    let processor = printer.get_processor();
    let buffer = processor
      .print_matches(matches, "test.tsx".as_ref())
      .unwrap();
    printer.process(buffer).unwrap();
    let expected = source
      .lines()
      .enumerate()
      .fold(String::new(), |mut b, (i, l)| {
        _ = writeln!(b, "{}│{l}", i + 1);
        b
      });
    // append heading to expected
    let output = format!("test.tsx\n{expected}\n");
    assert_eq!(get_text(&printer), output, "{note}");
  }
}

#[test]
fn test_print_matches_without_heading() {
  let lang = SgLang::from(SupportLang::Tsx);
  for &(source, pattern, note) in MATCHES_CASES {
    let mut printer = make_test_printer().heading(Heading::Never);
    let grep = lang.ast_grep(source);
    let matches = grep.root().find_all(pattern).collect();
    let processor = printer.get_processor();
    let buffer = processor
      .print_matches(matches, "test.tsx".as_ref())
      .unwrap();
    printer.process(buffer).unwrap();
    // append heading to expected
    let output = source
      .lines()
      .enumerate()
      .fold(String::new(), |mut b, (i, e)| {
        _ = writeln!(b, "test.tsx:{}:{e}", i + 1);
        b
      });
    assert_eq!(get_text(&printer), output, "{note}");
  }
}

#[test]
fn test_print_rules() {
  let globals = GlobalRules::default();
  let lang = SgLang::from(SupportLang::TypeScript);
  for &(source, pattern, note) in MATCHES_CASES {
    let mut printer = make_test_printer()
      .heading(Heading::Never)
      .style(ReportStyle::Short);
    let grep = lang.ast_grep(source);
    let file = SimpleFile::new(Cow::Borrowed("test.tsx"), source);
    let rule = from_yaml_string(
      &format!(
        r"
id: test-id
message: test rule
severity: info
language: TypeScript
rule:
  pattern: {pattern}"
      ),
      &globals,
    )
    .expect("should parse")
    .pop()
    .unwrap();
    let matches = grep.root().find_all(&rule.matcher).collect();
    let processor = printer.get_processor();
    let buffer = processor
      .print_rule(matches, file, &rule)
      .expect("test only");
    printer.process(buffer).expect("test only");
    let text = get_text(&printer);
    assert!(text.contains("test.tsx"), "{note}");
    assert!(text.contains("note[test-id]"), "{note}");
    assert!(text.contains("test rule"), "{note}");
  }
}

// source, pattern, rewrite, debug note
type DiffCase<'a> = (&'a str, &'a str, &'a str, &'a str);

const DIFF_CASES: &[DiffCase] = &[
  ("let a = 123", "a", "b", "Simple match"),
  (
    "Some(1), Some(2), Some(3)",
    "Some",
    "Any",
    "Same line match",
  ),
  (
    "Some(1), Some(2)\nSome(3), Some(4)",
    "Some",
    "Any",
    "Multiple line match",
  ),
  (
    "import a from 'b';import a from 'b';",
    "import a from 'b';",
    "",
    "immediate following but not overlapping",
  ),
  (
    "\n\ntest",
    "test",
    "rest",
    // https://github.com/ast-grep/ast-grep/issues/517
    "leading empty space",
  ),
];

#[test]
fn test_print_diffs() {
  for &(source, pattern, rewrite, note) in DIFF_CASES {
    // heading is required for CI
    let mut printer = make_test_printer().heading(Heading::Always);
    let lang = SgLang::from(SupportLang::Tsx);
    let fixer = Fixer::from_str(rewrite, &lang).expect("should work");
    let grep = lang.ast_grep(source);
    let root = grep.root();
    let matches = root.find_all(pattern);
    let diffs = matches
      .map(|n| Diff::generate(n, &pattern, &fixer))
      .collect();
    let buffer = printer
      .get_processor()
      .print_diffs(diffs, "test.tsx".as_ref())
      .unwrap();
    printer.process(buffer).unwrap();
    assert!(get_text(&printer).contains(rewrite), "{note}");
  }
}

fn test_overlap_print_impl(heading: Heading) {
  let src = "
    Some(1)
    // empty
    Some(2)
  ";
  let mut printer = make_test_printer().heading(heading).context((1, 1));
  let lang = SgLang::from(SupportLang::Tsx);
  let grep = lang.ast_grep(src);
  let matches = grep.root().find_all("Some($A)").collect();
  let buffer = printer
    .get_processor()
    .print_matches(matches, "test.tsx".as_ref())
    .unwrap();
  printer.process(buffer).unwrap();
  let text = get_text(&printer);
  // Overlapped match should only print once.
  assert_eq!(text.matches("Some(1)").count(), 1);
  assert_eq!(text.matches("empty").count(), 1);
  assert_eq!(text.matches("Some(2)").count(), 1);
}

#[test]
fn test_overlap_print() {
  // test_overlap_print_impl(Heading::Always);
  test_overlap_print_impl(Heading::Never);
  // test_overlap_print_impl(Heading::Auto);
}

fn test_chained_adjacent_matches_impl(heading: Heading) {
  let src = "Some(1)\n// a\nSome(2)\n// b\nSome(3)\n";
  let mut printer = make_test_printer().heading(heading).context((1, 1));
  let lang = SgLang::from(SupportLang::Tsx);
  let grep = lang.ast_grep(src);
  let matches = grep.root().find_all("Some($A)").collect();
  let buffer = printer
    .get_processor()
    .print_matches(matches, "test.tsx".as_ref())
    .unwrap();
  printer.process(buffer).unwrap();
  let text = get_text(&printer);
  assert_eq!(text.matches("Some(1)").count(), 1);
  assert_eq!(text.matches("// a").count(), 1);
  assert_eq!(text.matches("Some(2)").count(), 1);
  assert_eq!(text.matches("// b").count(), 1);
  assert_eq!(text.matches("Some(3)").count(), 1);
  assert!(!text.contains("--"));
  assert!(!text.contains('┤'));
}

#[test]
fn test_chained_adjacent_matches() {
  test_chained_adjacent_matches_impl(Heading::Always);
  test_chained_adjacent_matches_impl(Heading::Never);
}

#[test]
fn test_chained_after_context_matches() {
  let src = "Some(1)\nSome(2)\nSome(3)\nSome(4)\n";
  let mut printer = make_test_printer().heading(Heading::Never).context((0, 1));
  let lang = SgLang::from(SupportLang::Tsx);
  let grep = lang.ast_grep(src);
  let matches = grep.root().find_all("Some($A)").collect();
  let buffer = printer
    .get_processor()
    .print_matches(matches, "test.tsx".as_ref())
    .unwrap();
  printer.process(buffer).unwrap();
  let text = get_text(&printer);
  assert_eq!(text.matches("Some(1)").count(), 1);
  assert_eq!(text.matches("Some(2)").count(), 1);
  assert_eq!(text.matches("Some(3)").count(), 1);
  assert_eq!(text.matches("Some(4)").count(), 1);
  assert!(!text.contains("--"));
}

fn test_non_overlap_print_impl(heading: Heading) {
  let src = "
    Some(1)
    // empty
    Some(2)
  ";
  let mut printer = make_test_printer().heading(heading);
  let lang = SgLang::from(SupportLang::Tsx);
  let grep = lang.ast_grep(src);
  let matches = grep.root().find_all("Some($A)").collect();
  let buffer = printer
    .get_processor()
    .print_matches(matches, "test.tsx".as_ref())
    .unwrap();
  printer.process(buffer).unwrap();
  let text = get_text(&printer);
  assert_eq!(text.matches("Some(1)").count(), 1);
  assert!(!text.contains("empty"));
  assert_eq!(text.matches("Some(2)").count(), 1);
}

#[test]
fn test_non_overlap_print() {
  test_non_overlap_print_impl(Heading::Always);
  test_non_overlap_print_impl(Heading::Never);
  test_non_overlap_print_impl(Heading::Auto);
}

fn get_printed_text(mut printer: ColoredPrinter<Buffer>, diff_case: &DiffCase) -> String {
  let (source, pattern, rewrite, _) = diff_case;
  let globals = GlobalRules::default();
  let grep = SgLang::from(SupportLang::TypeScript).ast_grep(source);
  let rule = from_yaml_string(
    &format!(
      r"
id: test-id
message: test rule
severity: info
language: TypeScript
rule:
  pattern: {pattern}
fix: '{rewrite}'"
    ),
    &globals,
  )
  .expect("should parse")
  .pop()
  .unwrap();
  let fixer = rule.fixer.first().expect("should have fixer");
  let root = grep.root();
  let matches = root.find_all(&rule.matcher);
  let diffs = matches.map(|n| (Diff::generate(n, &pattern, fixer), &rule));
  let buffer = printer
    .get_processor()
    .print_rule_diffs(diffs.collect(), Path::new("test.tsx"))
    .expect("test only");
  printer.process(buffer).expect("test only");
  get_text(&printer)
}

#[test]
fn test_print_rule_diffs() {
  for diff_case in DIFF_CASES {
    let printer = make_test_printer()
      .heading(Heading::Never)
      .style(ReportStyle::Rich);
    let text = get_printed_text(printer, diff_case);
    let (_, _, rewrite, note) = diff_case;
    assert!(text.contains("test.tsx"), "{note}");
    assert!(text.contains("note[test-id]"), "{note}");
    assert!(text.contains(rewrite), "{note}");
  }
}

#[test]
fn test_print_rule_diffs_with_expanded_start() {
  let source = "// 1\n// 2\n// 3\n// 4\nold();\nfoo();\n";
  let rule = r"
id: test-id
language: TypeScript
rule: { pattern: foo(); }
fix:
  template: bar();
  expandStart: { pattern: old(); }";
  let rule: RuleConfig<SgLang> = from_yaml_string(rule, &GlobalRules::default())
    .expect("should parse")
    .pop()
    .unwrap();
  let grep = SgLang::from(SupportLang::TypeScript).ast_grep(source);
  let matched = grep.root().find(&rule.matcher).expect("should match");
  let diff = Diff::generate(matched, &rule.matcher, &rule.fixer[0]);
  let mut printer = make_test_printer();
  let buffer = printer
    .get_processor()
    .print_rule_diffs(vec![(diff, &rule)], Path::new("test.ts"))
    .unwrap();
  printer.process(buffer).unwrap();
  assert!(get_text(&printer).contains("5  │-old();\n6  │-foo();\n  5│+bar();\n"));
}

#[test]
fn test_print_diffs_merges_rewrites() {
  let source = "// 1\n// 2\n// 3\n// 4\nfoo(1);\n// 6\nfoo(2);\n";
  let lang = SgLang::from(SupportLang::TypeScript);
  let pattern = Pattern::try_new("foo($A)", lang).expect("should parse");
  let fixer = Fixer::from_str("bar($A)", &lang).expect("should parse");
  let grep = lang.ast_grep(source);
  let root = grep.root();
  let matches = root.find_all(&pattern);
  let diffs = matches
    .map(|m| Diff::generate(m, &pattern, &fixer))
    .collect();
  let mut printer = make_test_printer();
  let buffer = printer
    .get_processor()
    .print_diffs(diffs, Path::new("test.ts"))
    .unwrap();
  printer.process(buffer).unwrap();
  let expected = "5  │-foo(1);\n  5│+bar(1);\n6 6│ // 6\n7  │-foo(2);\n  7│+bar(2);\n";
  let text = get_text(&printer);
  assert!(text.contains(expected), "{text}");
}

#[test]
fn test_print_rule_diffs_short() {
  for diff_case in DIFF_CASES {
    let printer = make_test_printer()
      .heading(Heading::Never)
      .style(ReportStyle::Short);
    let text = get_printed_text(printer, diff_case);
    let (_, _, rewrite, note) = diff_case;
    assert!(text.contains("test.tsx:"), "{note}");
    assert!(text.contains("note[test-id]"), "{note}");
    assert!(rewrite.is_empty() || !text.contains(rewrite), "{note}");
  }
}

#[test]
fn test_before_after() {
  let src = "
    // b 3
    // b 2
    // b 1
    Some(match)
    // a 1
    // a 2
    // a 3
  ";
  for b in 0..3 {
    for a in 0..3 {
      let mut printer = make_test_printer().context((b, a));
      let lang = SgLang::from(SupportLang::Tsx);
      let grep = lang.ast_grep(src);
      let matches = grep.root().find_all("Some($A)").collect();
      let buffer = printer
        .get_processor()
        .print_matches(matches, "test.tsx".as_ref())
        .unwrap();
      printer.process(buffer).unwrap();
      let text = get_text(&printer);
      // Overlapped match should only print once.
      assert!(text.contains("Some(match)"));
      for i in 1..3 {
        let contains_before = text.contains(&format!("b {i}"));
        let b_in_bound = i <= b;
        let contains_after = text.contains(&format!("a {i}"));
        let a_in_bound = i <= a;
        // text occurrence should be the same as inbound check
        assert_eq!(contains_before, b_in_bound);
        assert_eq!(contains_after, a_in_bound);
      }
    }
  }
}
