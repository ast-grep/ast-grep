use super::{Diff, NodeMatch, PrintProcessor, Printer};
use crate::lang::SgLang;
use ast_grep_config::{RuleConfig, Severity};
use clap::ValueEnum;

use anyhow::Result;
use codespan_reporting::files::SimpleFile;
use serde_sarif::sarif;
use std::fmt;
use std::io::{Stdout, Write};

use std::borrow::Cow;
use std::path::Path;

#[derive(PartialEq, Eq, Clone, ValueEnum)]
#[clap(rename_all = "lower")]
pub enum Platform {
  GitHub,
  Sarif,
}

pub enum CloudOutput {
  GitHub(Vec<u8>),
  Sarif(Vec<sarif::Result>),
}

pub struct CloudPrinter<W: Write> {
  writer: W,
  platform: Platform,
  sarif_results: Vec<sarif::Result>,
}

impl<W: Write> CloudPrinter<W> {
  pub fn new(writer: W, platform: Platform) -> Self {
    Self {
      writer,
      platform,
      sarif_results: vec![],
    }
  }
}

impl CloudPrinter<Stdout> {
  pub fn stdout(platform: Platform) -> Self {
    Self::new(std::io::stdout(), platform)
  }
}

impl<W: Write> Printer for CloudPrinter<W> {
  type Processed = CloudOutput;
  type Processor = CloudProcessor;

  fn get_processor(&self) -> Self::Processor {
    CloudProcessor {
      platform: self.platform.clone(),
    }
  }

  fn process(&mut self, processed: Self::Processed) -> Result<()> {
    match processed {
      CloudOutput::GitHub(bytes) => {
        self.writer.write_all(&bytes)?;
      }
      CloudOutput::Sarif(results) => {
        self.sarif_results.extend(results);
      }
    }
    Ok(())
  }

  fn after_print(&mut self) -> Result<()> {
    if self.platform == Platform::Sarif {
      let tool_component = sarif::ToolComponent::builder()
        .name("ast-grep")
        .version(env!("CARGO_PKG_VERSION"))
        .build();
      let tool = sarif::Tool::builder().driver(tool_component).build();
      let mut run = sarif::Run::builder().tool(tool).build();
      run.results = Some(self.sarif_results.clone());
      // columns are counted in Unicode code points, not UTF-16 code units
      run.column_kind = Some(serde_json::json!(
        sarif::ResultColumnKind::UnicodeCodePoints.to_string()
      ));
      let sarif_log = sarif::Sarif::builder()
        .version(serde_json::json!(sarif::Version::V2_1_0.to_string()))
        .runs(vec![run])
        .build();
      let json = serde_json::to_string_pretty(&sarif_log)?;
      writeln!(self.writer, "{}", json)?;
    }
    Ok(())
  }
}

pub struct CloudProcessor {
  platform: Platform,
}

impl PrintProcessor<CloudOutput> for CloudProcessor {
  fn reports_severity(&self, severity: &Severity) -> bool {
    self.platform != Platform::GitHub || github_annotation_level(severity).is_some()
  }

  fn print_rule(
    &self,
    matches: Vec<NodeMatch>,
    file: SimpleFile<Cow<str>, &str>,
    rule: &RuleConfig<SgLang>,
  ) -> Result<CloudOutput> {
    match self.platform {
      Platform::GitHub => {
        let mut ret = vec![];
        let path = Path::new(file.name().as_ref());
        for m in matches {
          print_github_rule(&mut ret, m, path, rule)?;
        }
        Ok(CloudOutput::GitHub(ret))
      }
      Platform::Sarif => {
        let path = file.name();
        let results = matches
          .into_iter()
          .map(|nm| create_sarif_result(&nm, path, rule))
          .collect();
        Ok(CloudOutput::Sarif(results))
      }
    }
  }

  fn print_matches(&self, _m: Vec<NodeMatch>, _p: &Path) -> Result<CloudOutput> {
    unreachable!("cloud printer does not support pattern search")
  }

  fn print_diffs(&self, _d: Vec<Diff>, _p: &Path) -> Result<CloudOutput> {
    unreachable!("cloud printer does not support pattern rewrite")
  }

  fn print_rule_diffs(
    &self,
    diffs: Vec<(Diff<'_>, &RuleConfig<SgLang>)>,
    path: &Path,
  ) -> Result<CloudOutput> {
    match self.platform {
      Platform::GitHub => {
        let mut ret = vec![];
        for (diff, rule) in diffs {
          print_github_rule(&mut ret, diff.node_match, path, rule)?;
        }
        Ok(CloudOutput::GitHub(ret))
      }
      Platform::Sarif => {
        let path = path.to_string_lossy();
        let results = diffs
          .into_iter()
          .map(|(diff, rule)| {
            let ret = create_sarif_result(&diff.node_match, &path, rule);
            attach_sarif_fix(ret, &path, diff)
          })
          .collect();
        Ok(CloudOutput::Sarif(results))
      }
    }
  }
}

/// Formats GitHub workflow command values without intermediate strings.
/// See https://github.com/actions/toolkit/blob/main/packages/core/src/command.ts
enum GithubEscape<'a> {
  Data(&'a str),
  Property(&'a str),
}

impl fmt::Display for GithubEscape<'_> {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let value = match self {
      Self::Data(value) | Self::Property(value) => value,
    };
    let is_property = matches!(self, Self::Property(_));
    let mut start = 0;
    for (i, byte) in value.bytes().enumerate() {
      let escaped = match byte {
        b'%' => "%25",
        b'\r' => "%0D",
        b'\n' => "%0A",
        b':' if is_property => "%3A",
        b',' if is_property => "%2C",
        _ => continue,
      };
      f.write_str(&value[start..i])?;
      f.write_str(escaped)?;
      start = i + 1;
    }
    f.write_str(&value[start..])
  }
}

fn github_annotation_level(severity: &Severity) -> Option<&'static str> {
  match severity {
    Severity::Error => Some("error"),
    Severity::Warning => Some("warning"),
    Severity::Info => Some("notice"),
    Severity::Hint => None,
    Severity::Off => unreachable!("turned-off rule should not have match."),
  }
}

fn print_github_rule<W: Write>(
  writer: &mut W,
  m: NodeMatch,
  path: &Path,
  rule: &RuleConfig<SgLang>,
) -> Result<()> {
  let Some(level) = github_annotation_level(&rule.severity) else {
    return Ok(());
  };
  let line = m.start_pos().line() + 1;
  let end_line = m.end_pos().line() + 1;
  let message = rule.get_message(&m);
  let path = path.to_string_lossy();
  let title = GithubEscape::Property(&rule.id);
  let name = GithubEscape::Property(&path);
  let message = GithubEscape::Data(&message);
  writeln!(
    writer,
    "::{level} file={name},line={line},endLine={end_line},title={title}::{message}"
  )?;
  Ok(())
}

/// Converts a file path to a SARIF URI reference (RFC 3986), emitting a
/// `file:///` URI for absolute Windows drive paths and encoding reserved bytes.
fn path_to_sarif_uri(path: &str) -> String {
  // SARIF/serde-sarif cannot convert file paths to URI references, so we do it here.
  path_to_sarif_uri_with_separator(path, std::path::MAIN_SEPARATOR)
}

/// Encodes a path using the separator for its originating platform.
/// The separate argument lets tests cover Windows behavior on any host.
fn path_to_sarif_uri_with_separator(path: &str, separator: char) -> String {
  let bytes = path.as_bytes();
  let is_windows_drive_absolute = separator == '\\'
    && bytes.len() >= 3
    && bytes[0].is_ascii_alphabetic()
    && bytes[1] == b':'
    && matches!(bytes[2], b'\\' | b'/');
  let prefix = if is_windows_drive_absolute {
    "file:///"
  } else {
    ""
  };
  let mut uri = String::with_capacity(prefix.len() + path.len());
  uri.push_str(prefix);
  for (index, byte) in path.bytes().enumerate() {
    match byte {
      b':' if is_windows_drive_absolute && index == 1 => uri.push(':'),
      b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
        uri.push(byte as char)
      }
      b if char::from(b) == separator => uri.push('/'),
      b => uri.push_str(&format!("%{b:02X}")),
    }
  }
  uri
}

fn severity_to_sarif_level(severity: &Severity) -> sarif::ResultLevel {
  match severity {
    Severity::Error => sarif::ResultLevel::Error,
    Severity::Warning => sarif::ResultLevel::Warning,
    Severity::Info => sarif::ResultLevel::Note,
    Severity::Hint => sarif::ResultLevel::Note,
    Severity::Off => sarif::ResultLevel::None,
  }
}

fn create_sarif_result(
  node_match: &NodeMatch,
  path: &str,
  rule: &RuleConfig<SgLang>,
) -> sarif::Result {
  let message = rule.get_message(node_match);

  // Create the location
  let start_pos = node_match.start_pos();
  let end_pos = node_match.end_pos();
  let range = node_match.range();

  let region = sarif::Region::builder()
    .start_line((start_pos.line() + 1) as i64)
    .start_column((start_pos.column(node_match) + 1) as i64)
    .end_line((end_pos.line() + 1) as i64)
    .end_column((end_pos.column(node_match) + 1) as i64)
    .byte_offset(range.start as i64)
    .byte_length((range.end - range.start) as i64)
    .snippet(
      sarif::ArtifactContent::builder()
        .text(node_match.text().to_string())
        .build(),
    )
    .build();

  let physical_location = sarif::PhysicalLocation::builder()
    .artifact_location(
      sarif::ArtifactLocation::builder()
        .uri(path_to_sarif_uri(path))
        .build(),
    )
    .region(region)
    .build();

  let location = sarif::Location::builder()
    .physical_location(physical_location)
    .build();

  let mut result = sarif::Result::builder()
    .message(sarif::Message::builder().text(message.clone()).build())
    .build();

  result.rule_id = Some(rule.id.clone());
  result.level = Some(severity_to_sarif_level(&rule.severity));
  result.locations = Some(vec![location]);
  result
}

fn attach_sarif_fix(mut result: sarif::Result, path: &str, diff: Diff<'_>) -> sarif::Result {
  let range = diff.range;
  // Add fix information if replacement is available
  let mut deleted_region = sarif::Region::builder()
    .byte_offset(range.start as i64)
    .byte_length((range.end - range.start) as i64)
    .build();

  // only add line/column info if the diff range matches node range
  // because diff range can be larger than node range when expandStart/expandEnd is used
  // TODO: support line/column for expanded range
  let node_match = diff.node_match;
  if range == node_match.range() {
    let start_pos = node_match.start_pos();
    let end_pos = node_match.end_pos();
    deleted_region.start_line = Some(start_pos.line() as i64 + 1);
    deleted_region.start_column = Some(start_pos.column(&node_match) as i64 + 1);
    deleted_region.end_line = Some(end_pos.line() as i64 + 1);
    deleted_region.end_column = Some(end_pos.column(&node_match) as i64 + 1);
  }

  let replacement = sarif::Replacement {
    deleted_region,
    inserted_content: Some(
      sarif::ArtifactContent::builder()
        .text(diff.replacement)
        .build(),
    ),
    properties: None,
  };

  let artifact_change = sarif::ArtifactChange {
    artifact_location: sarif::ArtifactLocation::builder()
      .uri(path_to_sarif_uri(path))
      .build(),
    replacements: vec![replacement],
    properties: None,
  };

  result.fixes = Some(vec![sarif::Fix {
    description: Some(
      sarif::Message::builder()
        .text("Apply suggested fix".to_string())
        .build(),
    ),
    artifact_changes: vec![artifact_change],
    properties: None,
  }]);
  result
}

#[cfg(test)]
mod test {
  use super::*;
  use ast_grep_config::{GlobalRules, from_yaml_string};
  use ast_grep_language::{LanguageExt, SupportLang};
  use codespan_reporting::term::termcolor::Buffer;

  fn make_test_printer() -> CloudPrinter<Buffer> {
    CloudPrinter::new(Buffer::no_color(), Platform::GitHub)
  }

  fn make_sarif_test_printer() -> CloudPrinter<Buffer> {
    CloudPrinter::new(Buffer::no_color(), Platform::Sarif)
  }
  fn get_text(printer: &mut CloudPrinter<Buffer>) -> String {
    let buffer = &mut printer.writer;
    let bytes = buffer.as_slice();
    std::str::from_utf8(bytes)
      .expect("buffer should be valid utf8")
      .to_owned()
  }

  fn make_rule(rule: &str) -> RuleConfig<SgLang> {
    let globals = GlobalRules::default();
    from_yaml_string(
      &format!(
        r"
id: test
message: test rule
language: TypeScript
{rule}"
      ),
      &globals,
    )
    .unwrap()
    .pop()
    .unwrap()
  }

  fn test_output(src: &str, rule_str: &str, expect: &str) {
    let mut printer = make_test_printer();
    let grep = SgLang::from(SupportLang::Tsx).ast_grep(src);
    let rule = make_rule(rule_str);
    let matches = grep.root().find_all(&rule.matcher).collect();
    let file = SimpleFile::new(Cow::Borrowed("test.tsx"), src);
    let buffer = printer
      .get_processor()
      .print_rule(matches, file, &rule)
      .unwrap();
    printer.process(buffer).expect("should work");
    let actual = get_text(&mut printer);
    assert_eq!(actual, expect);
  }

  #[test]
  fn test_no_match_output() {
    test_output("let a = 123", "rule: { pattern: console }", "");
    test_output(
      "let a = 123",
      "
rule: { pattern: console }
severity: error",
      "",
    );
  }

  #[test]
  fn test_hint_output() {
    test_output(
      "console.log(123)",
      "
rule: { pattern: console }
severity: hint
",
      "",
    );
  }

  #[test]
  fn test_info_output() {
    test_output(
      "console.log(123)",
      "
rule: { pattern: console }
severity: info
",
      "::notice file=test.tsx,line=1,endLine=1,title=test::test rule\n",
    );
  }

  #[test]
  fn test_warning_output() {
    test_output(
      "console.log(123)",
      "
rule: { pattern: console }
severity: warning
",
      "::warning file=test.tsx,line=1,endLine=1,title=test::test rule\n",
    );
  }

  #[test]
  fn test_escape_message_output() {
    let src = "console.log(123)";
    let rule_str = r#"
id: test,a:b%0A
language: TypeScript
rule: { pattern: console }
severity: warning
message: "100% sure\r\nsecond line %0A, : café 🦀""#;
    let rule = from_yaml_string::<SgLang>(rule_str, &GlobalRules::default())
      .unwrap()
      .pop()
      .unwrap();
    let mut printer = make_test_printer();
    let grep = SgLang::from(SupportLang::Tsx).ast_grep(src);
    let matches = grep.root().find_all(&rule.matcher).collect();
    let file = SimpleFile::new(Cow::Borrowed("dir%,a:b\r\né.tsx"), src);
    let buffer = printer
      .get_processor()
      .print_rule(matches, file, &rule)
      .unwrap();
    printer.process(buffer).expect("should work");
    assert_eq!(
      get_text(&mut printer),
      "::warning file=dir%25%2Ca%3Ab%0D%0Aé.tsx,line=1,endLine=1,title=test%2Ca%3Ab%250A::100%25 sure%0D%0Asecond line %250A, : café 🦀\n"
    );
  }

  #[test]
  fn test_error_output() {
    test_output(
      "console.log(123)",
      "
rule: { pattern: console }
severity: error
",
      "::error file=test.tsx,line=1,endLine=1,title=test::test rule\n",
    );
  }

  #[test]
  fn test_sarif_output() {
    let mut printer = make_sarif_test_printer();
    let source = "let a = 123";
    let grep = SgLang::from(SupportLang::Tsx).ast_grep(source);
    let rule = make_rule("rule: { pattern: a }\nseverity: error");
    let matches: Vec<_> = grep.root().find_all(&rule.matcher).collect();
    printer.before_print().unwrap();
    let file = SimpleFile::new(Cow::Borrowed("test.ts"), source);
    let buffer = printer
      .get_processor()
      .print_rule(matches, file, &rule)
      .unwrap();
    printer.process(buffer).unwrap();
    printer.after_print().unwrap();
    let json_str = get_text(&mut printer);

    // Verify it's valid JSON
    let sarif_log: sarif::Sarif = serde_json::from_str(&json_str).expect("should be valid SARIF");
    assert_eq!(sarif_log.version, serde_json::json!("2.1.0"));
    assert_eq!(sarif_log.runs.len(), 1);

    let run = &sarif_log.runs[0];
    assert_eq!(
      run.tool.driver.version.as_deref(),
      Some(env!("CARGO_PKG_VERSION"))
    );
    let results = run.results.as_ref().unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].rule_id.as_ref().unwrap(), "test");
  }

  #[test]
  fn test_sarif_column_kind_matches_columns() {
    let mut printer = make_sarif_test_printer();
    // the emoji is one code point but two UTF-16 code units
    let source = "let a = '😀'; b";
    let grep = SgLang::from(SupportLang::Tsx).ast_grep(source);
    let rule = make_rule("rule: { pattern: b }\nseverity: error");
    let matches: Vec<_> = grep.root().find_all(&rule.matcher).collect();
    printer.before_print().unwrap();
    let file = SimpleFile::new(Cow::Borrowed("test.ts"), source);
    let buffer = printer
      .get_processor()
      .print_rule(matches, file, &rule)
      .unwrap();
    printer.process(buffer).unwrap();
    printer.after_print().unwrap();
    let json_str = get_text(&mut printer);
    let sarif_log: sarif::Sarif = serde_json::from_str(&json_str).expect("should be valid SARIF");
    let run = &sarif_log.runs[0];
    assert_eq!(
      run.column_kind,
      Some(serde_json::json!("unicodeCodePoints"))
    );
    let results = run.results.as_ref().unwrap();
    let region = results[0].locations.as_ref().unwrap()[0]
      .physical_location
      .as_ref()
      .unwrap()
      .region
      .as_ref()
      .unwrap();
    assert_eq!(region.start_column, Some(14));
  }

  #[test]
  fn test_sarif_uri_is_percent_encoded() {
    let mut printer = make_sarif_test_printer();
    let source = "let a = 123";
    let grep = SgLang::from(SupportLang::Tsx).ast_grep(source);
    let rule = make_rule("rule: { pattern: a }\nseverity: error");
    let matches: Vec<_> = grep.root().find_all(&rule.matcher).collect();
    printer.before_print().unwrap();
    let file = SimpleFile::new(Cow::Borrowed("dir one/100%#a?b é.ts"), source);
    let buffer = printer
      .get_processor()
      .print_rule(matches, file, &rule)
      .unwrap();
    printer.process(buffer).unwrap();
    printer.after_print().unwrap();
    let json_str = get_text(&mut printer);
    let sarif_log: sarif::Sarif = serde_json::from_str(&json_str).expect("should be valid SARIF");
    let results = sarif_log.runs[0].results.as_ref().unwrap();
    let location = results[0].locations.as_ref().unwrap()[0]
      .physical_location
      .as_ref()
      .unwrap();
    assert_eq!(
      location.artifact_location.as_ref().unwrap().uri.as_deref(),
      Some("dir%20one/100%25%23a%3Fb%20%C3%A9.ts")
    );
  }

  #[test]
  fn test_windows_drive_absolute_path_is_file_uri() {
    assert_eq!(
      path_to_sarif_uri_with_separator(r"C:\work dir\100%.ts", '\\'),
      "file:///C:/work%20dir/100%25.ts"
    );
    assert_eq!(
      path_to_sarif_uri_with_separator(r"C:work dir\100%.ts", '\\'),
      "C%3Awork%20dir/100%25.ts"
    );
    assert_eq!(
      path_to_sarif_uri_with_separator(r"C:\work dir\100%.ts", '/'),
      "C%3A%5Cwork%20dir%5C100%25.ts"
    );
  }
}
