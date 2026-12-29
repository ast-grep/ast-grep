mod args;
mod debug_query;
mod error_context;
mod inspect;
mod print_diff;
mod rule_overwrite;
mod worker;

pub use args::{ContextArgs, IgnoreFile, InputArgs, OutputArgs, OverwriteArgs};
pub use debug_query::DebugFormat;
pub use error_context::{ErrorContext, exit_with_error};
pub use inspect::{DiagnosticTrace, FileTrace, Granularity, RuleTrace, RunTrace, ScanTrace};
pub use print_diff::DiffStyles;
pub use rule_overwrite::RuleOverwrite;
pub use worker::{Items, MaxItemCounter, PathWorker, StdInWorker, Worker};

use crate::lang::SgLang;

use anyhow::{Context, Result};
use crossterm::{
  cursor::MoveTo,
  event::{self, Event, KeyCode, KeyModifiers},
  execute,
  terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
  terminal::{Clear, ClearType},
};
use smallvec::{SmallVec, smallvec};

use ast_grep_config::{Rule, RuleCollection};
use ast_grep_core::{Matcher, tree_sitter::StrDoc};
use ast_grep_language::{Language, LanguageExt};

use std::fmt;
use std::fs::read_to_string;
use std::io::Write;
use std::io::stdout;
use std::path::{Path, PathBuf};
use std::str::FromStr;

type AstGrep = ast_grep_core::AstGrep<StrDoc<SgLang>>;

fn read_char() -> Result<char> {
  loop {
    if let Event::Key(evt) = event::read()? {
      match evt.code {
        KeyCode::Tab => break Ok('\t'),
        KeyCode::Enter => break Ok('\n'),
        KeyCode::Char('c') if evt.modifiers.contains(KeyModifiers::CONTROL) => break Ok('q'),
        KeyCode::Char(c) => break Ok(c),
        _ => (),
      }
    }
  }
}

/// Prompts for user input on STDOUT
fn prompt_reply_stdout(prompt: &str) -> Result<char> {
  let mut stdout = std::io::stdout();
  write!(stdout, "{prompt}")?;
  stdout.flush()?;
  terminal::enable_raw_mode()?;
  let ret = read_char();
  terminal::disable_raw_mode()?;
  ret
}

// clear screen
pub fn clear() -> Result<()> {
  execute!(stdout(), Clear(ClearType::All), MoveTo(0, 0))?;
  Ok(())
  // https://github.com/console-rs/console/blob/be1c2879536c90ffc2b54938b5964084f5fef67d/src/common_term.rs#L56
  // print!("\r\x1b[2J\r\x1b[H");
}

pub fn run_in_alternate_screen<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
  execute!(stdout(), EnterAlternateScreen)?;
  clear()?;
  let ret = f();
  // it is possible f panics and leaves the terminal in alternate screen mode
  // this may not be worth handling, see #1499
  execute!(stdout(), LeaveAlternateScreen)?;
  ret
}

pub fn prompt(prompt_text: &str, letters: &str, default: Option<char>) -> Result<char> {
  loop {
    let input = prompt_reply_stdout(prompt_text)?;
    if let Some(default) = default
      && input == '\n'
    {
      return Ok(default);
    }
    if letters.contains(input) {
      return Ok(input);
    }
    eprintln!("Unrecognized command, try again?")
  }
}

#[derive(Debug)]
pub(crate) struct EmptyFile;

impl fmt::Display for EmptyFile {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("File is empty")
  }
}

impl std::error::Error for EmptyFile {}

#[derive(Debug)]
pub(crate) struct FileTooLarge;

impl fmt::Display for FileTooLarge {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("File is too large")
  }
}

impl std::error::Error for FileTooLarge {}

pub(crate) fn read_file(path: &Path) -> Result<String> {
  let file_content =
    read_to_string(path).with_context(|| format!("Cannot read file {}", path.to_string_lossy()))?;
  // skip large files or empty file
  if file_too_large(&file_content) {
    Err(FileTooLarge.into())
  } else if file_content.is_empty() {
    Err(EmptyFile.into())
  } else {
    Ok(file_content)
  }
}

fn collect_file_stats(
  path: &Path,
  lang: SgLang,
  configs: &RuleCollection<SgLang>,
  rule_stats: &ScanTrace,
) -> Result<()> {
  let rules = configs.get_rule_from_lang(path, lang);
  rule_stats.print_file(path, lang, &rules)?;
  Ok(())
}

pub fn filter_file_rule(
  path: &Path,
  configs: &RuleCollection<SgLang>,
  trace: &ScanTrace,
) -> Result<SmallVec<[AstGrep; 1]>> {
  let Some(lang) = SgLang::from_path(path) else {
    return Ok(smallvec![]);
  };
  let file_content = read_file(path)?;
  let grep = lang.ast_grep(file_content);
  collect_file_stats(path, lang, configs, trace)?;
  let mut ret = smallvec![grep.clone()];
  if lang.injectable_languages().is_some() {
    let sub_roots = grep.get_injections(|s| SgLang::from_str(s).ok());
    for root in sub_roots {
      collect_file_stats(path, *root.lang(), configs, trace).ok();
      ret.push(root);
    }
  }
  Ok(ret)
}

// sub_matchers are the injected languages
// e.g. js/css in html
pub fn filter_file_pattern<'a>(
  path: &Path,
  lang: SgLang,
  root_matcher: Option<&'a Rule>,
  sub_matchers: impl IntoIterator<Item = (SgLang, &'a Rule)>,
) -> Result<SmallVec<[MatchUnit<&'a Rule>; 1]>> {
  let source = read_file(path)?;
  Ok(filter_source_pattern(
    path,
    &source,
    root_matcher,
    sub_matchers,
    |src| lang.ast_grep(src),
  ))
}

fn filter_source_pattern<'a>(
  path: &Path,
  source: &str,
  root_matcher: Option<&'a Rule>,
  sub_matchers: impl IntoIterator<Item = (SgLang, &'a Rule)>,
  parse: impl FnOnce(&str) -> AstGrep,
) -> SmallVec<[MatchUnit<&'a Rule>; 1]> {
  // Check the host source once per rule, before parsing any language.
  let may_match = |matcher: &Rule| match matcher {
    Rule::Pattern(pat) => source.contains(&*pat.fixed_string()),
    _ => true,
  };
  let root = root_matcher.filter(|rule| may_match(rule));
  let subs: SmallVec<[_; 2]> = sub_matchers
    .into_iter()
    .filter(|(_, rule)| may_match(rule))
    .collect();
  if root.is_none() && subs.is_empty() {
    return smallvec![];
  }

  let grep = parse(source);
  let unit = |grep, matcher| MatchUnit {
    grep,
    path: path.to_path_buf(),
    matcher,
  };
  let matcher_for = |lang| subs.iter().find(|(l, _)| *l == lang).map(|(_, rule)| *rule);
  let injections = if subs.is_empty() {
    vec![]
  } else {
    grep.get_injections(|name| {
      let lang = SgLang::from_str(name).ok()?;
      matcher_for(lang).map(|_| lang)
    })
  };
  let mut ret = smallvec![];
  if let Some(matcher) = root {
    ret.push(unit(grep, matcher));
  }
  for inner in injections {
    if let Some(matcher) = matcher_for(*inner.lang()) {
      ret.push(unit(inner, matcher));
    }
  }
  ret
}

const MAX_FILE_SIZE: usize = 3_000_000;
const MAX_LINE_COUNT: usize = 200_000;

// skip files that are too large in size AND have too many lines
fn file_too_large(file_content: &str) -> bool {
  // the && operator is intentional here to include more files
  file_content.len() > MAX_FILE_SIZE && file_content.lines().count() > MAX_LINE_COUNT
}

/// A single atomic unit where matches happen.
/// It contains the file path, sg instance and matcher.
/// An analogy to compilation unit in C programming language.
pub struct MatchUnit<M: Matcher> {
  pub path: PathBuf,
  pub grep: AstGrep,
  pub matcher: M,
}

#[cfg(test)]
mod test {
  use super::*;
  use ast_grep_core::Pattern;
  use ast_grep_language::SupportLang;

  #[test]
  fn test_skip_parse_when_no_pattern_can_match() {
    let js = SgLang::Builtin(SupportLang::JavaScript);
    let html = SgLang::Builtin(SupportLang::Html);
    let root = Rule::Pattern(Pattern::new("<div></div>", html));
    let script = Rule::Pattern(Pattern::new("target()", js));
    let units = filter_source_pattern(
      Path::new("test.html"),
      "<script>other()</script>",
      Some(&root),
      [(js, &script)],
      |_| panic!("missing fixed text should skip parsing"),
    );
    assert!(units.is_empty());
  }

  #[test]
  fn test_injected_pattern_can_match_without_root() {
    let html = SgLang::Builtin(SupportLang::Html);
    let js = SgLang::Builtin(SupportLang::JavaScript);
    let root = Rule::Pattern(Pattern::new("<div></div>", html));
    let script = Rule::Pattern(Pattern::new("target()", js));
    let units = filter_source_pattern(
      Path::new("test.html"),
      "<script>target()</script>",
      Some(&root),
      [(js, &script)],
      |src| html.ast_grep(src),
    );
    assert_eq!(units.len(), 1);
    assert_eq!(*units[0].grep.lang(), js);
  }

  #[test]
  fn test_html_embedding() {
    let root =
      SgLang::Builtin(SupportLang::Html).ast_grep("<script lang=typescript>alert(123)</script>");
    let docs = root.get_injections(|s| SgLang::from_str(s).ok());
    assert_eq!(docs.len(), 1);
    let script = docs[0].root().child(0).expect("should exist");
    assert_eq!(script.kind(), "expression_statement");
  }

  #[test]
  fn test_html_embedding_lang_not_found() {
    let root = SgLang::Builtin(SupportLang::Html).ast_grep("<script lang=xxx>alert(123)</script>");
    let docs = root.get_injections(|s| SgLang::from_str(s).ok());
    assert_eq!(docs.len(), 0);
  }
}
