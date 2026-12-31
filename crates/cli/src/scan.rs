use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use ast_grep_config::{
  CombinedScan, GlobalRules, NO_SUPPRESS_ALL_ID, RuleCollection, RuleConfig, Severity,
  UNUSED_SUPPRESSION_ID, from_yaml_string,
};
use ast_grep_core::{NodeMatch, tree_sitter::StrDoc};
use ast_grep_language::SupportLang;
use clap::Args;
use ignore::WalkParallel;

use crate::config::{ProjectConfig, read_rule_file, with_rule_stats};
use crate::lang::SgLang;
use crate::print::{
  CloudPrinter, ColoredPrinter, Diff, FileNamePrinter, InteractivePrinter, JSONPrinter, Platform,
  PrintProcessor, Printer, ReportStyle, SimpleFile,
};
use crate::utils::RuleOverwrite;
use crate::utils::{ContextArgs, InputArgs, OutputArgs, OverwriteArgs, filter_file_rule};
use crate::utils::{DiagnosticTrace, FileTrace, ScanTrace};
use crate::utils::{ErrorContext as EC, MaxItemCounter};
use crate::utils::{Items, PathWorker, StdInWorker, Worker};

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Args)]
pub struct ScanArg {
  /// Scan the codebase with the single rule located at the path RULE_FILE.
  ///
  /// It is useful to run single rule without project setup or sgconfig.yml.
  #[clap(short, long, value_name = "RULE_FILE")]
  rule: Option<PathBuf>,

  /// Scan the codebase with a rule defined by the provided RULE_TEXT.
  ///
  /// Use this argument if you want to test a rule without creating a YAML file on disk.
  /// You can run multiple rules by separating them with `---` in the RULE_TEXT.
  /// --inline-rules is incompatible with --rule.
  #[clap(long, conflicts_with = "rule", value_name = "RULE_TEXT")]
  inline_rules: Option<String>,

  /// Output warning/error messages in different formats.
  ///
  /// Supported formats: GitHub Action, SARIF (Static Analysis Results Interchange Format).
  #[clap(long, conflicts_with = "json", conflicts_with = "interactive")]
  format: Option<Platform>,

  #[clap(long, default_value = "rich", conflicts_with = "json")]
  report_style: ReportStyle,

  /// Include rule metadata in the json output.
  ///
  /// This flags requires --json output. Default is false.
  #[clap(long, requires = "json")]
  include_metadata: bool,

  /// severity related options
  #[clap(flatten)]
  overwrite: OverwriteArgs,

  /// input related options
  #[clap(flatten)]
  input: InputArgs,
  /// output related options
  #[clap(flatten)]
  output: OutputArgs,
  /// context related options
  #[clap(flatten)]
  context: ContextArgs,

  /// Show at most NUM results and stop running once the limit is reached.
  ///
  /// Useful for big codebase to fail scan/search fast.
  #[clap(long, conflicts_with = "interactive", value_name = "NUM")]
  max_results: Option<u16>,
}

impl ScanArg {
  // whether the scan includes all rules available in the project
  fn include_all_rules(&self) -> bool {
    self.overwrite.include_all_rules() && self.rule.is_none() && self.inline_rules.is_none()
  }

  fn uses_structured_output(&self) -> bool {
    self.format.is_some() || self.output.json.is_some()
  }
}

pub fn run_with_config(mut arg: ScanArg, project: Result<ProjectConfig>) -> Result<ExitCode> {
  if let Ok(config) = &project {
    arg.input.apply_config(config);
  }
  let project_trace = arg.output.inspect.project_trace();
  project_trace.print_project(&project)?;
  let context = arg.context.get();
  if arg.output.files_with_matches {
    let printer = FileNamePrinter::stdout(arg.output.color);
    return run_scan(arg, printer, project);
  }
  if let Some(format) = &arg.format {
    let printer = CloudPrinter::stdout(format.clone());
    return run_scan(arg, printer, project);
  }
  if let Some(json) = arg.output.json {
    let printer = JSONPrinter::stdout(json).include_metadata(arg.include_metadata);
    return run_scan(arg, printer, project);
  }
  let printer = ColoredPrinter::stdout(arg.output.color)
    .style(arg.report_style)
    .context(context);
  let interactive = arg.output.needs_interactive();
  if interactive {
    let from_stdin = arg.input.stdin;
    let printer = InteractivePrinter::new(printer, arg.output.update_all, from_stdin)?;
    run_scan(arg, printer, project)
  } else {
    run_scan(arg, printer, project)
  }
}

/// Ad-hoc rules can reference global utils declared in `sgconfig.yml`'s utilDirs.
/// If no project config is found, fall back to no global rules.
fn global_rules_from_project(project: &Result<ProjectConfig>) -> Result<GlobalRules> {
  match project {
    Ok(config) => config.find_utils(),
    Err(_) => Ok(GlobalRules::default()),
  }
}

fn run_scan<P: Printer + 'static>(
  arg: ScanArg,
  printer: P,
  project: Result<ProjectConfig>,
) -> Result<ExitCode> {
  if arg.input.stdin {
    let worker = ScanStdin::try_new(arg, project)?;
    // TODO: report a soft error if rules have different languages
    worker.run_std_in(printer)
  } else {
    let worker = ScanWithConfig::try_new(arg, project)?;
    worker.run_path(printer)
  }
}

struct ScanWithConfig {
  arg: ScanArg,
  configs: RuleCollection<SgLang>,
  unused_suppression_rule: RuleConfig<SgLang>,
  no_suppress_all_rule: RuleConfig<SgLang>,
  trace: ScanTrace,
  diagnostic_trace: DiagnosticTrace,
  proj_dir: PathBuf,
  // TODO: remove this
  error_count: AtomicUsize,
  max_item_counter: Option<MaxItemCounter>,
}
impl ScanWithConfig {
  fn try_new(arg: ScanArg, project: Result<ProjectConfig>) -> Result<Self> {
    let overwrite = RuleOverwrite::new(&arg.overwrite)?;
    let unused_suppression_rule = unused_suppression_rule_config(&arg, &overwrite);
    let no_suppress_all_rule = no_suppress_all_rule_config(&overwrite);
    let mut proj_dir = PathBuf::from(".");
    let (configs, rule_trace) = if let Some(path) = &arg.rule {
      let global_rules = global_rules_from_project(&project)?;
      let rules = read_rule_file(path, &global_rules)
        .and_then(|configs| overwrite.process_configs(configs))?;
      proj_dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
      with_rule_stats(rules)?
    } else if let Some(text) = &arg.inline_rules {
      let global_rules = global_rules_from_project(&project)?;
      let configs = from_yaml_string(text, &global_rules)
        .with_context(|| EC::ParseRule("INLINE_RULES".into()))?;
      let rules = overwrite.process_configs(configs)?;
      with_rule_stats(rules)?
    } else {
      // Configured scans require a project; ad-hoc rules can fall back without one.
      let project_config = project?;
      proj_dir = project_config.project_dir.clone();
      project_config.find_rules(overwrite)?
    };
    let trace = arg.output.inspect.scan_trace(rule_trace);
    trace.print_rules(&configs)?;
    let diagnostic_trace = arg.output.inspect.diagnostic_trace();
    let absolute_proj_dir = proj_dir
      .canonicalize()
      .or_else(|_| std::env::current_dir())?;
    let max_item_counter = arg.max_results.map(MaxItemCounter::new);
    Ok(Self {
      arg,
      configs,
      unused_suppression_rule,
      no_suppress_all_rule,
      trace,
      diagnostic_trace,
      proj_dir: absolute_proj_dir,
      error_count: AtomicUsize::new(0),
      max_item_counter,
    })
  }
}
impl Worker for ScanWithConfig {
  fn consume_items<P: Printer>(
    &self,
    items: Items<P::Processed>,
    mut printer: P,
  ) -> Result<ExitCode> {
    printer.before_print()?;
    for item in items {
      printer.process(item)?;
    }
    printer.after_print()?;
    self.trace.print()?;
    self
      .diagnostic_trace
      .add_diagnostics(printer.reported_fix_count());
    self.diagnostic_trace.print()?;
    let error_count = self.error_count.load(Ordering::Acquire);
    if error_count > 0 {
      Err(anyhow::anyhow!(EC::DiagnosticError(error_count)))
    } else {
      Ok(ExitCode::SUCCESS)
    }
  }
}

// we should only suggest unused suppression if scan includes all rules
// otherwise, keep silent about unused suppressions because they may used by other rules
// this is a "smart" heuristic but user always can override it
fn default_unused_suppression_rule_severity(arg: &ScanArg) -> Severity {
  if arg.include_all_rules() {
    Severity::Hint
  } else {
    Severity::Off
  }
}

fn no_suppress_all_rule_config(overwrite: &RuleOverwrite) -> RuleConfig<SgLang> {
  let severity = overwrite
    .find(NO_SUPPRESS_ALL_ID)
    .severity
    .unwrap_or(Severity::Off);
  let severity = overwrite.apply_min_severity(severity);
  CombinedScan::no_suppress_all_config(severity, SupportLang::Rust.into())
}

fn unused_suppression_rule_config(arg: &ScanArg, overwrite: &RuleOverwrite) -> RuleConfig<SgLang> {
  let severity = overwrite
    .find(UNUSED_SUPPRESSION_ID)
    .severity
    .unwrap_or_else(|| default_unused_suppression_rule_severity(arg));
  let severity = overwrite.apply_min_severity(severity);
  CombinedScan::unused_config(severity, SupportLang::Rust.into())
}

impl PathWorker for ScanWithConfig {
  fn get_trace(&self) -> &FileTrace {
    &self.trace.inner.file_trace
  }
  fn print_skip(&self, path: &Path, err: &anyhow::Error) -> Result<()> {
    self.trace.print_skip(path, err)
  }
  fn build_walk(&self) -> Result<WalkParallel> {
    let mut langs = HashSet::new();
    self.configs.for_each_rule(|rule| {
      langs.insert(rule.language);
    });
    self.arg.input.walk_langs(langs.into_iter())
  }
  fn produce_item<P: Printer>(
    &self,
    path: &Path,
    processor: &P::Processor,
  ) -> Result<Vec<P::Processed>> {
    let items = filter_file_rule(path, &self.configs, &self.trace)?;
    let interactive = self.arg.output.needs_interactive();
    let mut error_count = 0usize;
    let mut diagnostic_count = 0usize;
    let mut file_diffs = vec![];
    let mut ret = vec![];
    for grep in &items {
      let file_content = grep.source();
      // use path relative to project director
      let abs_path = path.canonicalize()?;
      let normalized_path = abs_path.strip_prefix(&self.proj_dir).unwrap_or(path);
      let rules = self
        .configs
        .get_rule_from_lang(normalized_path, *grep.lang());
      let mut combined = CombinedScan::new(rules);
      combined.set_unused_suppression_rule(&self.unused_suppression_rule);
      combined.set_no_suppress_all_rule(&self.no_suppress_all_rule);
      // exclude_fix rule because we already have diff inspection before
      let scanned = combined.scan(grep, /* separate_fix*/ interactive);
      if interactive {
        let mut diffs = scanned.diffs;
        // Structured output reports fixes as diagnostics. Silent edits do not use result slots.
        if self.arg.uses_structured_output() {
          diffs.retain(|(rule, _)| {
            !rule.fixer.is_empty() && processor.reports_severity(&rule.severity)
          });
          if let Some(counter) = &self.max_item_counter {
            diffs.truncate(counter.claim(diffs.len()));
          }
          diagnostic_count += diffs.len();
        }
        file_diffs.extend(diffs);
      }
      for (rule, matches) in scanned.matches {
        if self.should_stop() {
          break;
        }
        let Some((processed, count)) = match_rule_on_file(
          path,
          matches,
          rule,
          file_content,
          processor,
          self.max_item_counter.as_ref(),
        )?
        else {
          continue;
        };
        diagnostic_count += count;
        if matches!(rule.severity, Severity::Error) {
          error_count = error_count.saturating_add(count);
        }
        ret.push(processed);
      }
    }
    if interactive {
      // injected languages edit the same file, so their diffs must be applied together
      file_diffs.sort_by_key(|(_, nm)| nm.range().start);
      let processed = match_rule_diff_on_file(path, file_diffs, processor)?;
      ret.insert(0, processed);
    }
    self.error_count.fetch_add(error_count, Ordering::AcqRel);
    self.diagnostic_trace.add_diagnostics(diagnostic_count);
    Ok(ret)
  }

  fn should_stop(&self) -> bool {
    match &self.max_item_counter {
      Some(max) => max.reached_max(),
      None => false,
    }
  }
}

struct ScanStdin {
  rules: Vec<RuleConfig<SgLang>>,
  diagnostic_trace: DiagnosticTrace,
  // TODO: remove this
  error_count: AtomicUsize,
  max_item_counter: Option<MaxItemCounter>,
  rewrites_input: bool,
}
impl ScanStdin {
  fn try_new(arg: ScanArg, project: Result<ProjectConfig>) -> Result<Self> {
    let overwrite = RuleOverwrite::new(&arg.overwrite)?;
    let rules = if let Some(path) = &arg.rule {
      let global_rules = global_rules_from_project(&project)?;
      read_rule_file(path, &global_rules).and_then(|configs| overwrite.process_configs(configs))?
    } else if let Some(text) = &arg.inline_rules {
      let global_rules = global_rules_from_project(&project)?;
      let configs = from_yaml_string(text, &global_rules)
        .with_context(|| EC::ParseRule("INLINE_RULES".into()))?;
      overwrite.process_configs(configs)?
    } else {
      return Err(anyhow::anyhow!(EC::RuleNotSpecified));
    };
    Ok(Self {
      rules,
      diagnostic_trace: arg.output.inspect.diagnostic_trace(),
      error_count: AtomicUsize::new(0),
      max_item_counter: arg.max_results.map(MaxItemCounter::new),
      rewrites_input: arg.output.update_all && !arg.uses_structured_output(),
    })
  }
}

impl Worker for ScanStdin {
  fn consume_items<P: Printer>(
    &self,
    items: Items<P::Processed>,
    mut printer: P,
  ) -> Result<ExitCode> {
    printer.before_print()?;
    for item in items {
      printer.process(item)?;
    }
    printer.after_print()?;
    self.diagnostic_trace.print()?;
    let error_count = self.error_count.load(Ordering::Acquire);
    if error_count > 0 {
      Err(anyhow::anyhow!(EC::DiagnosticError(error_count)))
    } else {
      Ok(ExitCode::SUCCESS)
    }
  }
}

impl StdInWorker for ScanStdin {
  fn parse_stdin<P: Printer>(
    &self,
    src: String,
    processor: &P::Processor,
  ) -> Result<Vec<P::Processed>> {
    use ast_grep_core::tree_sitter::LanguageExt;
    let Some(first_rule) = self.rules.first() else {
      return Ok(vec![]);
    };
    let lang = first_rule.language;
    let combined = CombinedScan::new(self.rules.iter().collect());
    let grep = lang.ast_grep(src);
    let path = Path::new("STDIN");
    let file_content = grep.source();
    // do not separate_fix rule in stdin mode
    let scanned = combined.scan(&grep, false);
    let mut error_count = 0usize;
    let mut reported_count = 0usize;
    let mut ret = vec![];
    for (rule, matches) in scanned.matches {
      // Even after the last diagnostic, a later rule may still rewrite stdin.
      let silent = self.rewrites_input && !rule.fixer.is_empty();
      let limit = if silent {
        None
      } else {
        self.max_item_counter.as_ref()
      };
      if limit.is_some_and(MaxItemCounter::reached_max) {
        continue;
      }
      let Some((processed, count)) =
        match_rule_on_file(path, matches, rule, file_content, processor, limit)?
      else {
        continue;
      };
      if !silent {
        reported_count += count;
      }
      if matches!(rule.severity, Severity::Error) {
        error_count = error_count.saturating_add(count);
      }
      ret.push(processed);
    }
    self.error_count.fetch_add(error_count, Ordering::AcqRel);
    self.diagnostic_trace.add_diagnostics(reported_count);
    Ok(ret)
  }
}
fn match_rule_diff_on_file<T>(
  path: &Path,
  matches: Vec<(&RuleConfig<SgLang>, NodeMatch<StrDoc<SgLang>>)>,
  processor: &impl PrintProcessor<T>,
) -> Result<T> {
  let diffs: Vec<_> = matches
    .into_iter()
    .filter_map(|(rule, m)| {
      let fixers = &rule.fixer;
      let diff = Diff::multiple(m, &rule.matcher, fixers)?;
      Some((diff, rule))
    })
    .collect();
  processor.print_rule_diffs(diffs, path)
}

fn match_rule_on_file<T>(
  path: &Path,
  mut matches: Vec<NodeMatch<StrDoc<SgLang>>>,
  rule: &RuleConfig<SgLang>,
  file_content: &str,
  processor: &impl PrintProcessor<T>,
  limit: Option<&MaxItemCounter>,
) -> Result<Option<(T, usize)>> {
  if !processor.reports_severity(&rule.severity) || matches.is_empty() {
    return Ok(None);
  }
  if let Some(fixer) = rule.fixer.first() {
    let diffs = matches
      .into_iter()
      .map(|m| Diff::generate(m, &rule.matcher, fixer));
    let diffs: Vec<_> = processor
      .select_rule_diffs(diffs)
      .take_while(|_| limit.is_none_or(|counter| counter.claim(1) != 0))
      .map(|diff| (diff, rule))
      .collect();
    if diffs.is_empty() {
      return Ok(None);
    }
    let count = diffs.len();
    Ok(Some((processor.print_rule_diffs(diffs, path)?, count)))
  } else {
    if let Some(counter) = limit {
      matches.truncate(counter.claim(matches.len()));
      if matches.is_empty() {
        return Ok(None);
      }
    }
    let count = matches.len();
    let file = SimpleFile::new(path.to_string_lossy(), file_content);
    Ok(Some((processor.print_rule(matches, file, rule)?, count)))
  }
}

#[cfg(test)]
mod test {
  use super::*;
  use crate::custom_language::CustomLanguageAction;
  use crate::print::ColorArg;
  use std::fs::File;
  use std::io::Write;
  use tempfile::TempDir;

  const RULE: &str = r#"
id: test
message: Add your rule message here....
severity: error # error, warning, hint, info
language: Rust
rule:
  pattern: Some(123)
"#;

  // TODO: unify with verify::test
  pub fn create_test_files<'a>(
    names_and_contents: impl IntoIterator<Item = (&'a str, &'a str)>,
  ) -> TempDir {
    let dir = TempDir::new().unwrap();
    for (name, contents) in names_and_contents {
      let path = dir.path().join(name);
      let mut file = File::create(path.clone()).unwrap();
      file.write_all(contents.as_bytes()).unwrap();
      file.sync_all().unwrap();
    }
    dir
  }

  fn default_scan_arg() -> ScanArg {
    ScanArg {
      rule: None,
      inline_rules: None,
      report_style: ReportStyle::Rich,
      include_metadata: false,
      input: InputArgs {
        no_ignore: vec![],
        paths: vec![PathBuf::from(".")],
        stdin: false,
        follow: false,
        globs: vec![],
        threads: 0,
      },
      overwrite: OverwriteArgs {
        filter: None,
        min_severity: Severity::Off,
        error: None,
        warning: None,
        info: None,
        hint: None,
        off: None,
      },
      output: OutputArgs {
        interactive: false,
        json: None,
        files_with_matches: false,
        update_all: false,
        color: ColorArg::Never,
        inspect: Default::default(),
      },
      context: ContextArgs {
        before: 0,
        after: 0,
        context: 0,
      },
      format: None,
      max_results: None,
    }
  }

  #[test]
  fn test_run_with_config() {
    let dir = create_test_files([("sgconfig.yml", "ruleDirs: [rules]")]);
    std::fs::create_dir_all(dir.path().join("rules")).unwrap();
    let mut file = File::create(dir.path().join("rules/test.yml")).unwrap();
    file.write_all(RULE.as_bytes()).unwrap();
    let mut file = File::create(dir.path().join("test.rs")).unwrap();
    file
      .write_all("fn test() { Some(123) }".as_bytes())
      .unwrap();
    file.sync_all().unwrap();
    let project_config = ProjectConfig::setup(
      Some(dir.path().join("sgconfig.yml")),
      CustomLanguageAction::Ignore,
    )
    .unwrap();
    let arg = default_scan_arg();
    assert!(run_with_config(arg, project_config).is_ok());
  }

  #[test]
  fn test_scan_with_inline_rules() {
    let inline_rules = "{id: test, language: ts, rule: {pattern: readFileSync}}".to_string();
    let arg = ScanArg {
      inline_rules: Some(inline_rules),
      ..default_scan_arg()
    };
    assert!(run_with_config(arg, Err(anyhow::anyhow!("not found"))).is_ok());
  }

  #[test]
  fn test_exhausted_stdin_limit_stays_exhausted() {
    let other = RULE.replace("id: test", "id: other");
    let arg = ScanArg {
      inline_rules: Some(format!("{RULE}---\n{other}")),
      max_results: Some(1),
      ..default_scan_arg()
    };
    let scan = ScanStdin::try_new(arg, Err(anyhow::anyhow!("not found"))).unwrap();
    // Simulate a large first rule without allocating millions of matches.
    let counter = scan.max_item_counter.as_ref().unwrap();
    assert_eq!(counter.claim(usize::MAX), 1);
    let printer = JSONPrinter::new(Vec::new(), crate::print::JsonStyle::Compact);
    let results = scan
      .parse_stdin::<JSONPrinter<Vec<u8>>>(
        "fn main() { Some(123); Some(123); }".into(),
        &printer.get_processor(),
      )
      .unwrap();
    assert!(results.is_empty());
    assert!(counter.reached_max());
  }

  #[test]
  fn test_scan_with_inline_rules_diff() {
    let inline_rules =
      "{id: test, language: ts, rule: {pattern: readFileSync}, fix: 'nnn'}".to_string();
    let arg = ScanArg {
      inline_rules: Some(inline_rules),
      ..default_scan_arg()
    };
    assert!(run_with_config(arg, Err(anyhow::anyhow!("not found"))).is_ok());
  }

  // baseline test for coverage
  #[test]
  fn test_scan_with_inline_rules_error() {
    let inline_rules = "nonsense".to_string();
    let arg = ScanArg {
      inline_rules: Some(inline_rules),
      ..default_scan_arg()
    };
    let err = run_with_config(arg, Err(anyhow::anyhow!("not found"))).expect_err("should error");
    assert!(err.is::<EC>());
    assert_eq!(err.to_string(), "Cannot parse rule INLINE_RULES");
  }
}
