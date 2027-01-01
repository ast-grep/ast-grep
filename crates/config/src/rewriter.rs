use ast_grep_core::language::Language;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use thiserror::Error;

use crate::check_var::check_rewriter_fix;
use crate::fixer::{Fixer, FixerError, SerializableFixer};
use crate::rule::DeserializeEnv;
use crate::{DenyUnknownKeys, RuleCore, RuleCoreError, SerializableRuleCore};

pub struct Rewriter {
  pub matcher: RuleCore,
  pub fixer: Vec<Fixer>,
}
#[derive(Debug, Error)]
#[error("Rewriter `{id}` has invalid configuration.")]
pub struct RewriterError {
  pub id: String,
  #[source]
  pub reason: RewriterErrorReason,
}

#[derive(Debug, Error)]
pub enum RewriterErrorReason {
  #[error(transparent)]
  Core(#[from] RuleCoreError),
  #[error("Rewriter rule must have `fix`.")]
  NoFixInRewriter,
  #[error("`fix` pattern is invalid.")]
  Fixer(#[from] FixerError),
}

#[derive(Serialize, Deserialize, Clone, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SerializableRewriter {
  /// Unique, descriptive identifier, e.g., no-unused-variable
  pub id: String,
  /// A pattern string or a FixConfig object to auto fix the issue.
  /// It can reference metavariables appeared in rule.
  /// See details in fix [object reference](https://ast-grep.github.io/reference/yaml/fix.html#fixconfig).
  pub fix: SerializableFixer,
  #[serde(flatten)]
  pub core: SerializableRuleCore,
  // Must be the last flattened field so the rule core consumes its keys first.
  #[serde(flatten, deserialize_with = "deny_unknown_rewriter_keys")]
  #[schemars(skip)]
  pub unknown_keys: DenyUnknownKeys,
}

fn deny_unknown_rewriter_keys<'de, D: serde::Deserializer<'de>>(
  deserializer: D,
) -> Result<DenyUnknownKeys, D::Error> {
  const FIELDS: &[&str] = &["id", "fix", "rule", "constraints", "utils", "transform"];
  DenyUnknownKeys::with_fields(deserializer, FIELDS)
}

impl SerializableRewriter {
  pub fn try_parse_rewriter<L: Language>(
    &self,
    upper_vars: &HashSet<&str>,
    env: &DeserializeEnv<L>,
  ) -> Result<Rewriter, RewriterError> {
    let attach_id = |e| RewriterError {
      id: self.id.clone(),
      reason: e,
    };
    let rewriter = self
      .core
      .get_matcher(env.clone())
      .map_err(|e| attach_id(e.into()))?;
    let fixer =
      Fixer::parse(&self.fix, env, &self.core.transform).map_err(|e| attach_id(e.into()))?;
    if fixer.is_empty() {
      return Err(attach_id(RewriterErrorReason::NoFixInRewriter));
    }
    check_rewriter_fix(&rewriter, &fixer, upper_vars).map_err(|e| attach_id(e.into()))?;
    Ok(Rewriter {
      matcher: rewriter,
      fixer,
    })
  }
}

#[cfg(test)]
mod test {
  use super::SerializableRewriter;
  use crate::from_str;

  #[test]
  fn test_rewriter_rejects_unknown_keys() {
    let src = "{ id: re, rule: { pattern: $A }, constraint: { A: { regex: ^x } }, fix: y }";
    let Err(err) = from_str::<SerializableRewriter>(src) else {
      panic!("unknown key `constraint` should be rejected");
    };
    let err = err.to_string();
    let expected = "unknown field `constraint`, expected one of `id`, `fix`, `rule`, `constraints`, `utils`, `transform`";
    assert!(err.contains(expected), "{err}");

    let src = r"
id: re
rule: { pattern: $A }
constraints: { A: { matches: startsWithX } }
utils: { startsWithX: { regex: ^x } }
transform: { B: { substring: { source: $A, startChar: 1 } } }
fix: $B
";
    from_str::<SerializableRewriter>(src).expect("should parse");
  }
}
