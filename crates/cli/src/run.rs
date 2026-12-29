use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result};
use ast_grep_config::{Fixer, Rule, parse_selector};
use ast_grep_core::{MatchStrictness, Matcher, Pattern};
use ast_grep_language::{Language, LanguageExt};
use clap::{Args, Parser, ValueEnum, builder::PossibleValue};
use ignore::WalkParallel;

use crate::config::ProjectConfig;
use crate::lang::SgLang;
use crate::print::{
  ColoredPrinter, Diff, FileNamePrinter, Heading, InteractivePrinter, JSONPrinter, PrintProcessor,
  Printer,
};
use crate::utils::ErrorContext as EC;
use crate::utils::{ContextArgs, InputArgs, MatchUnit, OutputArgs, filter_file_pattern};
use crate::utils::{DebugFormat, FileTrace, RunTrace};
use crate::utils::{Items, PathWorker, StdInWorker, Worker};

fn lang_help() -> String {
  format!(
    "The language of the pattern. Supported languages are:\n{:?}",
    SgLang::all_langs()
  )
}

const LANG_HELP_LONG: &str = "The language of the pattern. For full language list, visit https://ast-grep.github.io/reference/languages.html";

#[derive(Clone)]
struct Strictness(MatchStrictness);
impl ValueEnum for Strictness {
  fn value_variants<'a>() -> &'a [Self] {
    use MatchStrictness as M;
    &[
      Strictness(M::Cst),
      Strictness(M::Smart),
      Strictness(M::Ast),
      Strictness(M::Relaxed),
      Strictness(M::Signature),
      Strictness(M::Template),
    ]
  }
  fn to_possible_value(&self) -> Option<PossibleValue> {
    use MatchStrictness as M;
    Some(match &self.0 {
      M::Cst => PossibleValue::new("cst").help("Match all nodes exactly"),
      M::Smart => PossibleValue::new("smart").help("Match all nodes except source trivial nodes"),
      M::Ast => PossibleValue::new("ast").help("Match only ast nodes"),
      M::Relaxed => PossibleValue::new("relaxed").help("Match ast nodes except comments"),
      M::Signature => {
        PossibleValue::new("signature").help("Match ast nodes except comments, without text")
      }
      M::Template => PossibleValue::new("template")
        .help("Similar to smart but match text only, node kinds are ignored"),
    })
  }
}

#[derive(Args)]
#[group(required = true)]
struct MatcherArg {
  /// AST pattern to match.
  #[clap(short, long, value_name = "PATTERN")]
  pattern: Option<String>,
  /// AST kind to extract sub-part of pattern to match.
  ///
  /// selector defines the sub-syntax node kind that is the actual matcher of the pattern.
  /// See https://ast-grep.github.io/guide/rule-config/atomic-rule.html#pattern-object.
  #[clap(
    long,
    value_name = "KIND",
    requires = "pattern",
    conflicts_with = "kind"
  )]
  selector: Option<String>,

  /// The strictness of the pattern.
  ///
  /// See https://ast-grep.github.io/guide/rule-config/atomic-rule.html#strictness
  #[clap(
    long,
    value_name = "STRICTNESS",
    requires = "pattern",
    conflicts_with = "kind"
  )]
  strictness: Option<Strictness>,
  /// AST kind to match.
  ///
  /// It accepts ESQuery style selector.
  /// See https://ast-grep.github.io/guide/rule-config/atomic-rule.html#esquery-style-kind
  #[clap(short, long, value_name = "KIND", conflicts_with = "pattern")]
  kind: Option<String>,
}

impl MatcherArg {
  fn build_matcher(&self, lang: SgLang) -> Result<Rule> {
    if let Some(kind) = &self.kind {
      parse_selector(kind, lang).context(EC::ParseSelector)
    } else if let Some(pattern) = &self.pattern {
      self.build_pattern(pattern, lang).map(Rule::Pattern)
    } else {
      Err(anyhow::anyhow!("Impossible code path"))
    }
  }

  fn build_pattern(&self, pattern: &str, lang: SgLang) -> Result<Pattern> {
    let pattern = if let Some(sel) = &self.selector {
      Pattern::contextual(pattern, sel, lang)
    } else {
      Pattern::try_new(pattern, lang)
    }
    .context(EC::ParsePattern)?;
    if let Some(strictness) = &self.strictness {
      Ok(pattern.with_strictness(strictness.0.clone()))
    } else {
      Ok(pattern)
    }
  }
}

#[derive(Parser)]
// update_all is shared with scan, which needs no --rewrite
#[command(mut_arg("update_all", |arg| arg.requires("rewrite")))]
pub struct RunArg {
  // search pattern related options
  #[clap(flatten)]
  matcher: MatcherArg,

  /// String to replace the matched AST node.
  #[clap(short, long, value_name = "FIX")]
  rewrite: Option<String>,

  /// The language of the pattern query.
  #[clap(short, long, help(lang_help()), long_help=LANG_HELP_LONG)]
  lang: Option<SgLang>,

  /// Print query pattern's tree-sitter AST. Requires lang be set explicitly.
  #[clap(
      long,
      requires = "lang",
      value_name="format",
      num_args(0..=1),
      require_equals = true,
      default_missing_value = "pattern"
  )]
  debug_query: Option<DebugFormat>,

  /// input related options
  #[clap(flatten)]
  input: InputArgs,

  /// output related options
  #[clap(flatten)]
  output: OutputArgs,

  /// context related options
  #[clap(flatten)]
  context: ContextArgs,

  /// Controls whether to print the file name as heading.
  ///
  /// If heading is used, the file name will be printed as heading before all matches of that file.
  /// If heading is not used, ast-grep will print the file path before each match as prefix.
  /// The default value `auto` is to use heading when printing to a terminal
  /// and to disable heading when piping to another program or redirected to files.
  #[clap(long, default_value = "auto", value_name = "WHEN")]
  heading: Heading,
}

impl RunArg {
  fn build_matcher(&self, lang: SgLang) -> Result<Rule> {
    self.matcher.build_matcher(lang)
  }

  // do not unwrap pattern here, we should allow non-pattern to be debugged as tree
  fn debug_pattern_if_needed(&self, rule_ret: &Result<Rule>, lang: SgLang) {
    let Some(debug_query) = &self.debug_query else {
      return;
    };
    let colored = self.output.color.should_use_color();
    if !matches!(debug_query, DebugFormat::Pattern) {
      if let Some(pattern) = &self.matcher.pattern {
        debug_query.debug_tree(pattern, lang, colored);
      }
    } else if let Ok(Rule::Pattern(pattern)) = rule_ret {
      debug_query.debug_pattern(pattern, lang, colored);
    }
  }
}

// Every run will include Search or Replace
// Search or Replace by arguments `pattern` and `rewrite` passed from CLI
pub fn run_with_pattern(mut arg: RunArg, project: Result<ProjectConfig>) -> Result<ExitCode> {
  if let Ok(config) = &project {
    arg.input.apply_config(config);
  }
  let proj = arg.output.inspect.project_trace();
  proj.print_project(&project)?;
  let context = arg.context.get();
  if arg.output.files_with_matches {
    let printer = FileNamePrinter::stdout(arg.output.color);
    return run_pattern_with_printer(arg, printer);
  }
  if let Some(json) = arg.output.json {
    let printer = JSONPrinter::stdout(json).context(context);
    return run_pattern_with_printer(arg, printer);
  }
  let printer = ColoredPrinter::stdout(arg.output.color)
    .heading(arg.heading)
    .context(context);
  let interactive = arg.output.needs_interactive();
  if interactive {
    let from_stdin = arg.input.stdin;
    let printer = InteractivePrinter::new(printer, arg.output.update_all, from_stdin)?;
    run_pattern_with_printer(arg, printer)
  } else {
    run_pattern_with_printer(arg, printer)
  }
}

fn run_pattern_with_printer(arg: RunArg, printer: impl Printer + 'static) -> Result<ExitCode> {
  let trace = arg.output.inspect.run_trace();
  if arg.input.stdin {
    RunWithSpecificLang::new(arg, trace)?.run_std_in(printer)
  } else if arg.lang.is_some() {
    RunWithSpecificLang::new(arg, trace)?.run_path(printer)
  } else {
    RunWithInferredLang {
      arg,
      trace,
      has_matches: AtomicBool::new(false),
    }
    .run_path(printer)
  }
}

/// Print one pass of items and record whether any pass has matches.
fn consume_matches<P: Printer>(
  items: Items<P::Processed>,
  printer: &mut P,
  has_matches: &AtomicBool,
) -> Result<()> {
  printer.before_print()?;
  for item in items {
    printer.process(item)?;
    has_matches.store(true, Ordering::Release);
  }
  printer.after_print()
}

fn match_exit_code(has_matches: &AtomicBool) -> ExitCode {
  ExitCode::from(if has_matches.load(Ordering::Acquire) {
    0
  } else {
    1
  })
}

struct RunWithInferredLang {
  arg: RunArg,
  trace: RunTrace,
  /// whether any pass has matches, later passes of `--update-all=NUM` may find nothing
  has_matches: AtomicBool,
}
impl Worker for RunWithInferredLang {
  fn consume_items<P: Printer>(&self, items: Items<P::Processed>, printer: &mut P) -> Result<()> {
    consume_matches(items, printer, &self.has_matches)
  }
  fn finish(&self) -> Result<ExitCode> {
    self.trace.print()?;
    Ok(match_exit_code(&self.has_matches))
  }
}

impl PathWorker for RunWithInferredLang {
  fn build_walk(&self) -> Result<WalkParallel> {
    self.arg.input.walk()
  }
  fn get_trace(&self) -> &FileTrace {
    &self.trace.inner
  }
  fn print_skip(&self, path: &Path, err: &anyhow::Error) -> Result<()> {
    self.trace.print_skip(path, err)
  }

  fn produce_item<P: Printer>(
    &self,
    path: &Path,
    processor: &P::Processor,
  ) -> Result<Vec<P::Processed>> {
    let Some(lang) = SgLang::from_path(path) else {
      return Ok(vec![]);
    };
    let matcher = self.arg.build_matcher(lang)?;
    // match sub region
    let sub_langs = lang.injectable_sg_langs().into_iter().flatten();
    let sub_matchers = sub_langs
      .filter_map(|l| {
        let maybe_pattern = self.arg.build_matcher(l);
        maybe_pattern.ok().map(|pattern| (l, pattern))
      })
      .collect::<Vec<_>>();

    let items = filter_file_pattern(
      path,
      lang,
      Some(&matcher),
      sub_matchers.iter().map(|(l, rule)| (*l, rule)),
    )?;
    self.trace.print_file(path, lang)?;
    let mut ret = Vec::with_capacity(items.len());
    let mut diffs = vec![];
    let rewrite_str = self.arg.rewrite.as_ref();

    for unit in &items {
      let i_lang = unit.grep.lang();
      let rewrite = rewrite_str
        .map(|s| Fixer::from_str(s, i_lang))
        .transpose()
        .unwrap_or_else(|e| {
          eprintln!("⚠️  Rewriting was skipped because pattern fails to parse. Error detail:");
          eprintln!("╰▻ {e}");
          None
        });
      let Some(processed) = match_one_file(processor, unit, &rewrite, &mut diffs)? else {
        continue;
      };
      ret.push(processed);
    }
    ret.extend(print_file_diffs(processor, path, diffs)?);
    Ok(ret)
  }
}

struct RunWithSpecificLang {
  arg: RunArg,
  rule: Rule,
  rewrite: Option<Fixer>,
  stats: RunTrace,
  /// whether any pass has matches, later passes of `--update-all=NUM` may find nothing
  has_matches: AtomicBool,
}

impl RunWithSpecificLang {
  fn new(arg: RunArg, stats: RunTrace) -> Result<Self> {
    let lang = arg.lang.ok_or(anyhow::anyhow!(EC::LanguageNotSpecified))?;
    // do not unwrap result here
    let pattern_ret = arg.build_matcher(lang);
    arg.debug_pattern_if_needed(&pattern_ret, lang);
    let rewrite = if let Some(s) = &arg.rewrite {
      Some(Fixer::from_str(s, &lang).context(EC::ParsePattern)?)
    } else {
      None
    };
    Ok(Self {
      arg,
      rule: pattern_ret?,
      rewrite,
      stats,
      has_matches: AtomicBool::new(false),
    })
  }
}

impl Worker for RunWithSpecificLang {
  fn consume_items<P: Printer>(&self, items: Items<P::Processed>, printer: &mut P) -> Result<()> {
    consume_matches(items, printer, &self.has_matches)
  }
  fn finish(&self) -> Result<ExitCode> {
    self.stats.print()?;
    if !self.has_matches.load(Ordering::Acquire)
      && let Rule::Pattern(pattern) = &self.rule
      && pattern.has_error()
    {
      return Err(anyhow::anyhow!(EC::PatternHasError));
    }
    Ok(match_exit_code(&self.has_matches))
  }
}

impl PathWorker for RunWithSpecificLang {
  fn build_walk(&self) -> Result<WalkParallel> {
    let lang = self.arg.lang.expect("must present");
    self.arg.input.walk_lang(lang)
  }
  fn get_trace(&self) -> &FileTrace {
    &self.stats.inner
  }
  fn print_skip(&self, path: &Path, err: &anyhow::Error) -> Result<()> {
    self.stats.print_skip(path, err)
  }
  fn produce_item<P: Printer>(
    &self,
    path: &Path,
    processor: &P::Processor,
  ) -> Result<Vec<P::Processed>> {
    let arg = &self.arg;
    let pattern = &self.rule;
    let lang = arg.lang.expect("must present");
    let Some(path_lang) = SgLang::from_path(path) else {
      return Ok(vec![]);
    };
    let root_matcher = (path_lang == lang).then_some(pattern);
    let sub_matcher = (path_lang != lang).then_some((lang, pattern));
    let filtered = filter_file_pattern(path, path_lang, root_matcher, sub_matcher)?;
    self.stats.print_file(path, path_lang)?;
    let mut ret = Vec::with_capacity(filtered.len());
    let mut diffs = vec![];
    for unit in &filtered {
      let Some(processed) = match_one_file(processor, unit, &self.rewrite, &mut diffs)? else {
        continue;
      };
      ret.push(processed);
    }
    ret.extend(print_file_diffs(processor, path, diffs)?);
    Ok(ret)
  }
}

impl StdInWorker for RunWithSpecificLang {
  fn parse_stdin<P: Printer>(
    &self,
    src: String,
    processor: &P::Processor,
  ) -> Result<Vec<P::Processed>> {
    let lang = self.arg.lang.expect("must present");
    let grep = lang.ast_grep(src);
    let root = grep.root();
    let mut matches = root.find_all(&self.rule).peekable();
    if matches.peek().is_none() {
      return Ok(vec![]);
    }
    let rewrite = &self.rewrite;
    let path = Path::new("STDIN");
    let processed = if let Some(rewrite) = rewrite {
      let diffs = matches.map(|m| Diff::generate(m, &self.rule, rewrite));
      processor.print_diffs(diffs.collect(), path)?
    } else {
      processor.print_matches(matches.collect(), path)?
    };
    Ok(vec![processed])
  }
}
/// Prints the matches of one unit, or collects them into `diffs` if there is a rewrite.
fn match_one_file<'a, T, P: PrintProcessor<T>>(
  processor: &P,
  match_unit: &'a MatchUnit<impl Matcher>,
  rewrite: &Option<Fixer>,
  diffs: &mut Vec<Diff<'a>>,
) -> Result<Option<T>> {
  let MatchUnit {
    path,
    grep,
    matcher,
  } = match_unit;

  let root = grep.root();
  let mut matches = root.find_all(matcher).peekable();
  if matches.peek().is_none() {
    return Ok(None);
  }
  if let Some(rewrite) = rewrite {
    diffs.extend(matches.map(|m| Diff::generate(m, matcher, rewrite)));
    return Ok(None);
  }
  processor.print_matches(matches.collect(), path).map(Some)
}

/// Injected languages edit the same file, so their diffs must be applied together.
fn print_file_diffs<T>(
  processor: &impl PrintProcessor<T>,
  path: &Path,
  mut diffs: Vec<Diff>,
) -> Result<Option<T>> {
  if diffs.is_empty() {
    return Ok(None);
  }
  diffs.sort_by_key(|diff| diff.node_match.range().start);
  processor.print_diffs(diffs, path).map(Some)
}

#[cfg(test)]
mod test {
  use super::*;
  use crate::print::ColorArg;
  use ast_grep_language::SupportLang;
  use std::path::PathBuf;

  fn default_matcher_arg() -> MatcherArg {
    MatcherArg {
      pattern: None,
      strictness: None,
      selector: None,
      kind: None,
    }
  }

  fn default_run_arg() -> RunArg {
    RunArg {
      matcher: default_matcher_arg(),
      rewrite: None,
      lang: None,
      heading: Heading::Never,
      debug_query: None,
      input: InputArgs {
        no_ignore: vec![],
        stdin: false,
        follow: false,
        paths: vec![PathBuf::from(".")],
        globs: vec![],
        threads: 0,
      },
      output: OutputArgs {
        color: ColorArg::Never,
        interactive: false,
        json: None,
        files_with_matches: false,
        update_all: None,
        inspect: Default::default(),
      },
      context: ContextArgs {
        before: 0,
        after: 0,
        context: 0,
      },
    }
  }

  #[test]
  fn test_run_with_pattern() {
    let arg = RunArg {
      matcher: MatcherArg {
        pattern: Some("console.log".to_string()),
        ..default_matcher_arg()
      },
      ..default_run_arg()
    };
    let proj = Err(anyhow::anyhow!("no project"));
    assert!(run_with_pattern(arg, proj).is_ok())
  }

  #[test]
  fn test_run_with_strictness() {
    let arg = RunArg {
      matcher: MatcherArg {
        pattern: Some("console.log".to_string()),
        strictness: Some(Strictness(MatchStrictness::Ast)),
        ..default_matcher_arg()
      },
      ..default_run_arg()
    };
    let proj = Err(anyhow::anyhow!("no project"));
    assert!(run_with_pattern(arg, proj).is_ok())
  }

  #[test]
  fn test_run_with_specific_lang() {
    let arg = RunArg {
      matcher: MatcherArg {
        pattern: Some("Some(result)".to_string()),
        ..default_matcher_arg()
      },
      lang: Some(SupportLang::Rust.into()),
      ..default_run_arg()
    };
    let proj = Err(anyhow::anyhow!("no project"));
    assert!(run_with_pattern(arg, proj).is_ok())
  }

  #[test]
  fn test_run_with_invalid_kind() {
    let arg = RunArg {
      matcher: MatcherArg {
        kind: Some("gibberish".to_string()),
        ..default_matcher_arg()
      },
      lang: Some(SupportLang::Rust.into()),
      ..default_run_arg()
    };
    let proj = Err(anyhow::anyhow!("no project"));
    assert!(run_with_pattern(arg, proj).is_err())
  }
}
