use super::Matcher;
use crate::Doc;
use crate::Node;
use crate::meta_var::MetaVarEnv;

use bit_set::BitSet;
use regex::{Error as RegexError, Regex};
use regex_syntax::hir::literal::{Extractor, Literal};
use thiserror::Error;

use std::borrow::Cow;
use std::sync::OnceLock;

#[derive(Debug, Error)]
pub enum RegexMatcherError {
  #[error("Parsing text matcher fails.")]
  Regex(#[from] RegexError),
}

#[derive(Clone)]
pub struct RegexMatcher {
  regex: Regex,
  /// found on first use, see `find_prefixes`
  prefixes: OnceLock<Option<Vec<String>>>,
}

impl RegexMatcher {
  pub fn try_new(text: &str) -> Result<Self, RegexMatcherError> {
    Ok(RegexMatcher {
      regex: Regex::new(text)?,
      prefixes: OnceLock::new(),
    })
  }

  /// Returns false if the source lacks a text that every match has.
  pub fn may_match(&self, source: &str) -> bool {
    let prefixes = self
      .prefixes
      .get_or_init(|| find_prefixes(self.regex.as_str()));
    match prefixes {
      Some(prefixes) => prefixes.iter().any(|text| source.contains(text)),
      None => true,
    }
  }
}

/// Every match starts with one of the returned texts.
fn find_prefixes(regex: &str) -> Option<Vec<String>> {
  let hir = regex_syntax::parse(regex).ok()?;
  // every text is one more search, so `(?i)` and long alternations are not worth it
  let prefixes = Extractor::new()
    .limit_class(1)
    .limit_total(10)
    .extract(&hir);
  let to_string = |text: &Literal| String::from_utf8(text.as_bytes().to_vec()).ok();
  prefixes.literals()?.iter().map(to_string).collect()
}

impl Matcher for RegexMatcher {
  fn match_node_with_env<'tree, D: Doc>(
    &self,
    node: Node<'tree, D>,
    _env: &mut Cow<MetaVarEnv<'tree, D>>,
  ) -> Option<Node<'tree, D>> {
    self.regex.is_match(&node.text()).then_some(node)
  }

  fn potential_kinds(&self) -> Option<BitSet> {
    None
  }
}
