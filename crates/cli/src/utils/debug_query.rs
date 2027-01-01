use crate::lang::SgLang;
use ansi_term::Style;
use ast_grep_core::{Language, Pattern, matcher::DumpPattern};
use ast_grep_language::LanguageExt;
use clap::ValueEnum;
use tree_sitter as ts;

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum DebugFormat {
  /// Print the query parsed in Pattern format
  Pattern,
  /// Print the query in tree-sitter AST format, only named nodes are shown
  Ast,
  /// Print the query in tree-sitter CST format, both named and unnamed nodes are shown
  Cst,
  /// Print the query in S-expression format
  Sexp,
}

fn get_mapping(lang: SgLang) -> impl Fn(u16) -> Option<Cow<'static, str>> {
  let ts_lang = lang.get_ts_language();
  move |kind_id: u16| {
    // tree-sitter is doing shitty lifetime for the fuck sake of wasm
    // the lifetime here does NOT reflect the actual tslanguage, tslanguage is Copy
    // change lifetime to ts_lang's does NOT solve the problem, ts_lang is used as local var too many times
    // https://github.com/tree-sitter/tree-sitter/commit/c68605f18d0e46a653f2ed89b02a6fab93dffac0
    ts_lang
      .node_kind_for_id(kind_id)
      .map(|s| Cow::Owned(s.to_owned()))
  }
}

impl DebugFormat {
  pub fn debug_pattern(&self, pattern: &Pattern, lang: SgLang, colored: bool) {
    match self {
      DebugFormat::Pattern => {
        let mut ret = String::new();
        let fmt = DumpFmt::named(colored);
        let Some(pattern_node) = pattern.dump(&get_mapping(lang)) else {
          eprintln!("Pattern has no root node");
          return;
        };
        if dump_pattern(&pattern_node, &fmt, 0, &mut ret).is_ok() {
          eprintln!("Debug Pattern:\n{ret}");
        } else {
          eprintln!("unexpected error in writing pattern string");
        }
      }
      DebugFormat::Sexp | DebugFormat::Ast | DebugFormat::Cst => {
        debug_assert!(false, "debug_pattern can only be called with pattern")
      }
    }
  }

  pub fn debug_tree(&self, src: &str, lang: SgLang, colored: bool) {
    // parse what the matcher parses: many languages need an expando char to accept meta variables
    let query = lang.pre_process_pattern(src);
    let root = lang.ast_grep(&query);
    match self {
      DebugFormat::Pattern => {
        debug_assert!(false, "debug_tree cannot be called with Pattern")
      }
      DebugFormat::Sexp => {
        eprintln!("Debug Sexp:\n{}", root.root().get_inner_node().to_sexp());
      }
      DebugFormat::Ast => {
        let mut dumped = dump_node(root.root().get_inner_node());
        dumped.map_columns(&query, src);
        eprintln!("Debug AST:\n{}", dumped.ast(colored));
      }
      DebugFormat::Cst => {
        let mut dumped = dump_node(root.root().get_inner_node());
        dumped.map_columns(&query, src);
        eprintln!("Debug CST:\n{}", dumped.cst(colored));
      }
    }
  }
}

fn dump_pattern(
  pattern: &DumpPattern,
  style: &DumpFmt,
  indent: usize,
  ret: &mut String,
) -> FmtResult {
  let indent_str = "  ".repeat(indent);
  if pattern.is_meta_var {
    let kind = style.field_style.paint("MetaVar");
    let text = style.kind_style.paint(&*pattern.text);
    writeln!(ret, "{indent_str}{kind} {text}")?;
  } else if let Some(kind) = &pattern.kind {
    let kind = style.kind_style.paint(kind.as_ref());
    let text = &pattern.text;
    if text.is_empty() {
      writeln!(ret, "{indent_str}{kind}")?;
    } else {
      writeln!(ret, "{indent_str}{kind} {text}")?;
    }
  } else {
    writeln!(ret, "{indent_str}{}", pattern.text)?;
  }
  for child in &pattern.children {
    dump_pattern(child, style, indent + 1, ret)?
  }
  Ok(())
}

pub struct DumpNode {
  field: Option<String>,
  kind: String,
  start: Pos,
  end: Pos,
  is_named: bool,
  children: Vec<DumpNode>,
}

struct DumpFmt {
  kind_style: Style,
  field_style: Style,
  named_only: bool,
}

impl DumpFmt {
  fn named(colored: bool) -> Self {
    let style = Style::new();
    Self {
      kind_style: if colored { style.bold() } else { style },
      field_style: if colored { style.italic() } else { style },
      named_only: true,
    }
  }
  fn all(colored: bool) -> Self {
    let style = Style::new();
    Self {
      kind_style: if colored { style.bold() } else { style },
      field_style: if colored { style.italic() } else { style },
      named_only: false,
    }
  }
}

use std::{
  borrow::Cow,
  fmt::{Result as FmtResult, Write},
};
impl DumpNode {
  pub fn ast(&self, colored: bool) -> String {
    let mut result = String::new();
    let fmt = DumpFmt::named(colored);
    self
      .helper(&mut result, &fmt, 0)
      .expect("should write string");
    result
  }

  pub fn cst(&self, colored: bool) -> String {
    let mut result = String::new();
    let fmt = DumpFmt::all(colored);
    self
      .helper(&mut result, &fmt, 0)
      .expect("should write string");
    result
  }

  /// Maps columns of the pre-processed query back to the query the user wrote.
  /// An expando char replaces exactly one `$`, but it can take more than one byte.
  fn map_columns(&mut self, processed: &str, src: &str) {
    for pos in [&mut self.start, &mut self.end] {
      let processed_line = processed.split('\n').nth(pos.row).unwrap_or_default();
      let src_line = src.split('\n').nth(pos.row).unwrap_or_default();
      let chars = processed_line[..pos.column].chars().count();
      pos.column = src_line.chars().take(chars).map(char::len_utf8).sum();
    }
    for child in &mut self.children {
      child.map_columns(processed, src);
    }
  }

  fn helper(&self, result: &mut String, fmt: &DumpFmt, depth: usize) -> FmtResult {
    let indent = "  ".repeat(depth);
    if fmt.named_only && !self.is_named {
      return Ok(());
    }
    write!(result, "{indent}")?;
    if let Some(field) = &self.field {
      let field = fmt.field_style.paint(field);
      write!(result, "{field}: ")?;
    }
    write!(result, "{}", fmt.kind_style.paint(&self.kind))?;
    writeln!(result, " ({:?})-({:?})", self.start, self.end)?;
    for child in &self.children {
      child.helper(result, fmt, depth + 1)?;
    }
    Ok(())
  }
}

pub struct Pos {
  row: usize,
  column: usize,
}

impl std::fmt::Debug for Pos {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    write!(f, "{},{}", self.row, self.column)
  }
}

impl From<ts::Point> for Pos {
  #[inline]
  fn from(pt: ts::Point) -> Self {
    Pos {
      row: pt.row,
      column: pt.column,
    }
  }
}

fn dump_node(node: ts::Node) -> DumpNode {
  let mut cursor = node.walk();
  let mut nodes = vec![];
  dump_one_node(&mut cursor, &mut nodes);
  nodes.pop().expect("should have at least one node")
}

fn dump_one_node(cursor: &mut ts::TreeCursor, target: &mut Vec<DumpNode>) {
  let node = cursor.node();
  let kind = if node.is_missing() {
    format!("MISSING {}", node.kind())
  } else {
    node.kind().to_string()
  };
  let start = node.start_position().into();
  let end = node.end_position().into();
  let field = cursor.field_name().map(|c| c.to_string());
  let mut children = vec![];
  if cursor.goto_first_child() {
    dump_nodes(cursor, &mut children);
    cursor.goto_parent();
  }
  target.push(DumpNode {
    field,
    kind,
    start,
    end,
    children,
    is_named: node.is_named(),
  })
}

fn dump_nodes(cursor: &mut ts::TreeCursor, target: &mut Vec<DumpNode>) {
  loop {
    dump_one_node(cursor, target);
    if !cursor.goto_next_sibling() {
      break;
    }
  }
}

#[cfg(test)]
mod test {
  use super::*;
  use ast_grep_language::{C, JavaScript, TypeScript};

  const DUMPED: &str = r#"
program (0,0)-(0,11)
  variable_declaration (0,0)-(0,11)
    variable_declarator (0,4)-(0,11)
      name: identifier (0,4)-(0,5)
      value: number (0,8)-(0,11)"#;
  #[test]
  fn test_dump_node() {
    let lang = SgLang::Builtin(TypeScript.into());
    let root = lang.ast_grep("var a = 123");
    let dumped = dump_node(root.root().get_inner_node());
    assert_eq!(DUMPED.trim(), dumped.ast(false).trim());
  }

  const MISSING: &str = r#"
translation_unit (0,0)-(0,9)
  declaration (0,0)-(0,9)
    type: primitive_type (0,0)-(0,3)
    declarator: init_declarator (0,4)-(0,9)
      declarator: identifier (0,4)-(0,5)
      = (0,6)-(0,7)
      value: number_literal (0,8)-(0,9)
    MISSING ; (0,9)-(0,9)"#;
  #[test]
  fn test_missing_node() {
    let lang = SgLang::Builtin(C.into());
    let root = lang.ast_grep("int a = 1");
    let dumped = dump_node(root.root().get_inner_node());
    assert_eq!(MISSING.trim(), dumped.cst(false).trim());
  }

  #[test]
  fn test_dump_pattern_simple_metavar() {
    let lang = SgLang::Builtin(JavaScript.into());
    let pattern = Pattern::new("$VAR", lang);
    let fmt = DumpFmt::named(false);
    let mut result = String::new();

    let pattern_node = pattern
      .dump(&get_mapping(lang))
      .expect("pattern must have root node");
    dump_pattern(&pattern_node, &fmt, 0, &mut result).expect("dump_pattern should succeed");

    let expected = "MetaVar $VAR";
    assert_eq!(result.trim(), expected.trim());
  }

  #[test]
  fn test_dump_pattern_with_metavars() {
    let lang = SgLang::Builtin(JavaScript.into());
    let pattern = Pattern::new("let $VAR = $VALUE", lang);
    let fmt = DumpFmt::named(false);
    let mut result = String::new();

    let pattern_node = pattern
      .dump(&get_mapping(lang))
      .expect("pattern must have root node");
    dump_pattern(&pattern_node, &fmt, 0, &mut result).expect("dump_pattern should succeed");

    let expected = r#"lexical_declaration
  let
  variable_declarator
    MetaVar $VAR
    =
    MetaVar $VALUE"#;
    assert_eq!(result.trim(), expected.trim());
  }

  #[test]
  fn test_dump_pattern_multi_capture() {
    let lang = SgLang::Builtin(JavaScript.into());
    let pattern = Pattern::new("function foo($$$ARGS) {}", lang);
    let fmt = DumpFmt::named(false);
    let mut result = String::new();

    let pattern_node = pattern
      .dump(&get_mapping(lang))
      .expect("pattern must have root node");
    dump_pattern(&pattern_node, &fmt, 0, &mut result).expect("dump_pattern should succeed");

    let expected = r#"function_declaration
  function
  identifier foo
  formal_parameters
    (
    MetaVar $$$ARGS
    )
  statement_block
    {
    }"#;
    assert_eq!(result.trim(), expected.trim());
  }

  #[test]
  fn test_dump_pattern_nested_nodes() {
    let lang = SgLang::Builtin(JavaScript.into());
    let pattern = Pattern::new("console.log($MSG)", lang);
    let fmt = DumpFmt::named(false);
    let mut result = String::new();

    let pattern_node = pattern
      .dump(&get_mapping(lang))
      .expect("pattern must have root node");
    dump_pattern(&pattern_node, &fmt, 0, &mut result).expect("dump_pattern should succeed");

    let expected = r#"call_expression
  member_expression
    identifier console
    .
    property_identifier log
  arguments
    (
    MetaVar $MSG
    )"#;
    assert_eq!(result.trim(), expected.trim());
  }
}
