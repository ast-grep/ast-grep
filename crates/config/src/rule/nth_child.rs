use super::{DeserializeEnv, Rule, RuleSerializeError, SerializableRule};

use ast_grep_core::language::Language;
use ast_grep_core::meta_var::MetaVarEnv;
use ast_grep_core::{Doc, Matcher, Node};

use std::borrow::Cow;
use std::collections::HashSet;

use bit_set::BitSet;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum NthChildError {
  #[error("Illegal character {0} encountered")]
  IllegalCharacter(char),
  #[error("Invalid syntax")]
  InvalidSyntax,
  #[error("Number is too large")]
  NumberTooLarge,
  #[error("Invalid ofRule")]
  InvalidRule(#[from] Box<RuleSerializeError>),
}

/// A string or number describing the indices of matching nodes in a list of siblings.
#[derive(Serialize, Deserialize, Clone, JsonSchema)]
#[serde(untagged)]
pub enum NthChildSimple {
  /// A number indicating the precise element index
  Numeric(usize),
  /// Functional notation like CSS's An + B
  Functional(String),
}

enum ParseState {
  Initial,
  N,
  Sign(bool), // bool flag: has met n before?
  Num(bool),  // bool flag: has met n before
}

/// the largest magnitude that fits in i32 once the sign is applied, i.e. `-i32::MIN`
const MAX_MAGNITUDE: i64 = 1 << 31;

/// applies the sign to the magnitude, the signed value must fit in i32
fn signed(sign: i64, magnitude: i64) -> Result<i32, NthChildError> {
  i32::try_from(sign * magnitude).map_err(|_| NthChildError::NumberTooLarge)
}

fn parse_an_b(input: &str) -> Result<FunctionalPosition, NthChildError> {
  use ParseState::*;
  let mut step_size = 0;
  let mut sign: i64 = 1;
  // magnitude of the number being read, the sign is applied by `signed`
  let mut num: i64 = 0;
  let mut state = Initial;
  for c in input.chars() {
    // ignore all white spaces
    if c.is_whitespace() {
      continue;
    }
    match state {
      Initial => match c {
        '+' | '-' => {
          state = Sign(false);
          sign = if c == '+' { 1 } else { -1 };
        }
        '0'..='9' => {
          state = Num(false);
          num = (c as u8 - b'0') as i64;
        }
        'n' | 'N' => {
          state = N;
          step_size = sign as i32;
        }
        c => return Err(NthChildError::IllegalCharacter(c)),
      },
      Sign(has_n) => match c {
        '+' | '-' => return Err(NthChildError::InvalidSyntax),
        '0'..='9' => {
          state = Num(has_n);
          num = (c as u8 - b'0') as i64;
        }
        'n' | 'N' => {
          if has_n {
            return Err(NthChildError::InvalidSyntax);
          }
          state = N;
          step_size = sign as i32;
        }
        c => return Err(NthChildError::IllegalCharacter(c)),
      },
      Num(has_n) => match c {
        '+' | '-' => return Err(NthChildError::InvalidSyntax),
        '0'..='9' => {
          num = num * 10 + (c as u8 - b'0') as i64;
          // magnitude never exceeds 2^31 (i32::MIN), so this cannot overflow
          if num > MAX_MAGNITUDE {
            return Err(NthChildError::NumberTooLarge);
          }
        }
        'n' | 'N' => {
          if has_n {
            return Err(NthChildError::InvalidSyntax);
          }
          state = N;
          step_size = signed(sign, num)?;
          num = 0;
        }
        c => return Err(NthChildError::IllegalCharacter(c)),
      },
      N => match c {
        '+' | '-' => {
          state = Sign(true);
          sign = if c == '+' { 1 } else { -1 };
          num = 0;
        }
        '0'..='9' => return Err(NthChildError::InvalidSyntax),
        'n' | 'N' => return Err(NthChildError::InvalidSyntax),
        c => return Err(NthChildError::IllegalCharacter(c)),
      },
    }
  }
  if matches!(state, Sign(_) | Initial) {
    Err(NthChildError::InvalidSyntax)
  } else {
    Ok(FunctionalPosition {
      step_size,
      offset: signed(sign, num)?,
    })
  }
}

impl NthChildSimple {
  fn try_parse(&self) -> Result<FunctionalPosition, NthChildError> {
    match self {
      NthChildSimple::Numeric(n) => Ok(FunctionalPosition {
        step_size: 0,
        offset: i32::try_from(*n).map_err(|_| NthChildError::NumberTooLarge)?,
      }),
      NthChildSimple::Functional(s) => parse_an_b(s),
    }
  }
}

/// `nthChild` accepts either a number, a string or an object.
#[derive(Serialize, Deserialize, Clone, JsonSchema)]
#[serde(untagged, rename_all = "camelCase", deny_unknown_fields)]
pub enum SerializableNthChild {
  /// Simple syntax
  Simple(NthChildSimple),
  /// Object style syntax
  #[serde(rename_all = "camelCase")]
  Complex {
    /// nth-child syntax
    position: NthChildSimple,
    /// select the nth node that matches the rule, like CSS's of syntax
    of_rule: Option<Box<SerializableRule>>,
    /// matches from the end instead like CSS's nth-last-child
    #[serde(default)]
    reverse: bool,
  },
}

/// Corresponds to the CSS syntax An+B
/// See https://developer.mozilla.org/en-US/docs/Web/CSS/:nth-child#functional_notation
struct FunctionalPosition {
  step_size: i32,
  offset: i32,
}

impl FunctionalPosition {
  /// index is 0-based, but output is 1-based
  fn is_matched(&self, index: usize) -> bool {
    // use i64 so that `index - offset` cannot overflow
    let index = index as i64 + 1; // Convert 0-based index to 1-based
    let FunctionalPosition { step_size, offset } = self;
    let (step_size, offset) = (*step_size as i64, *offset as i64);
    if step_size == 0 {
      index == offset
    } else {
      let n = index - offset;
      n / step_size >= 0 && n % step_size == 0
    }
  }
}

pub struct NthChild {
  position: FunctionalPosition,
  of_rule: Option<Box<Rule>>,
  reverse: bool,
}

impl NthChild {
  pub(crate) fn try_parse(text: &str, reverse: bool) -> Result<Self, NthChildError> {
    let simple = NthChildSimple::Functional(text.to_string());
    Ok(NthChild {
      position: simple.try_parse()?,
      of_rule: None,
      reverse,
    })
  }
  pub(crate) fn of_rule(mut self, rule: Rule) -> Self {
    self.of_rule = Some(Box::new(rule));
    self
  }
  pub fn try_new<L: Language>(
    rule: SerializableNthChild,
    env: &DeserializeEnv<L>,
  ) -> Result<Self, NthChildError> {
    match rule {
      SerializableNthChild::Simple(position) => Ok(NthChild {
        position: position.try_parse()?,
        of_rule: None,
        reverse: false,
      }),
      SerializableNthChild::Complex {
        position,
        of_rule,
        reverse,
      } => Ok(NthChild {
        position: position.try_parse()?,
        of_rule: of_rule
          .map(|r| env.deserialize_rule(*r))
          .transpose()
          .map_err(Box::new)?
          .map(Box::new),
        reverse,
      }),
    }
  }

  fn find_index<'t, D: Doc>(&self, node: &Node<'t, D>, env: &MetaVarEnv<'t, D>) -> Option<usize> {
    let parent = node.parent()?;
    let mut children = parent.named_children().filter(|child| {
      let Some(rule) = &self.of_rule else {
        return true;
      };
      // Keep sibling bindings isolated. A relational rule can match a different
      // node, but we count the child itself.
      let mut probe = Cow::Borrowed(env);
      rule
        .match_node_with_env(child.clone(), &mut probe)
        .is_some()
    });
    let is_target = |child: Node<'t, D>| child.node_id() == node.node_id();
    // For a fixed position, no child beyond that position can match.
    let limit = if self.position.step_size == 0 {
      self.position.offset.max(0) as usize
    } else {
      usize::MAX
    };
    if self.reverse {
      // The reverse index counts matching siblings after the target.
      children.position(is_target)?;
      let index = children.take(limit).count();
      (index < limit).then_some(index)
    } else {
      children.take(limit).position(is_target)
    }
  }
  pub fn defined_vars(&self) -> HashSet<&str> {
    if let Some(rule) = &self.of_rule {
      rule.defined_vars()
    } else {
      HashSet::new()
    }
  }

  pub(crate) fn check_cyclic(&self, id: &str) -> bool {
    self.of_rule.as_ref().is_some_and(|r| r.check_cyclic(id))
  }

  pub fn verify_util(&self) -> Result<(), RuleSerializeError> {
    if let Some(rule) = &self.of_rule {
      rule.verify_util()
    } else {
      Ok(())
    }
  }
}

impl Matcher for NthChild {
  fn match_node_with_env<'tree, D: Doc>(
    &self,
    node: Node<'tree, D>,
    env: &mut Cow<MetaVarEnv<'tree, D>>,
  ) -> Option<Node<'tree, D>> {
    let index = self.find_index(&node, env.as_ref())?;
    if !self.position.is_matched(index) {
      return None;
    }
    // Commit the *target* node's own ofRule bindings to the real env only after
    // the position check passes. ofRule metavars are part of `defined_vars` and
    // may be referenced in fix / constraints; committing earlier would leak a
    // failed candidate's bindings into subsequent probes in relational rules.
    if let Some(rule) = &self.of_rule {
      rule.match_node_with_env(node.clone(), env)?;
    }
    Some(node)
  }
  fn potential_kinds(&self) -> Option<BitSet> {
    let rule = self.of_rule.as_ref()?;
    rule.potential_kinds()
  }
}

#[cfg(test)]
mod test {
  use super::*;
  use crate::from_str;
  use crate::test::TypeScript as TS;
  use ast_grep_core::matcher::RegexMatcher;
  use ast_grep_core::meta_var::MetaVarEnv;
  use ast_grep_core::tree_sitter::LanguageExt;

  #[test]
  fn test_positional() {
    let position = FunctionalPosition {
      step_size: 0,
      offset: 1,
    };
    assert!(position.is_matched(0));
    assert!(!position.is_matched(1));
    assert!(!position.is_matched(2));
  }

  #[test]
  fn test_positional_an_b() {
    let position = FunctionalPosition {
      step_size: 2,
      offset: -1,
    };
    assert!(position.is_matched(0));
    assert!(!position.is_matched(1));
    assert!(position.is_matched(2));
    assert!(!position.is_matched(3));
    assert!(position.is_matched(4));
  }

  fn find_index(rule: Option<Rule>, reverse: bool) -> Option<usize> {
    let rule = NthChild {
      position: FunctionalPosition {
        step_size: 2,
        offset: -1,
      },
      of_rule: rule.map(Box::new),
      reverse,
    };
    let env = MetaVarEnv::new();
    let grep = TS::Tsx.ast_grep("[1,2,3,4]");
    let node = grep.root().find("2").unwrap();
    rule.find_index(&*node, &env)
  }

  #[test]
  fn test_find_index_simple() {
    let i = find_index(None, false);
    assert_eq!(i, Some(1));
  }

  #[test]
  fn test_find_index_reverse() {
    let i = find_index(None, true);
    assert_eq!(i, Some(2));
  }

  #[test]
  fn test_fixed_position_limits_filtered_children() {
    let rule = NthChild {
      position: parse("2"),
      of_rule: Some(Box::new(deser("kind: number"))),
      reverse: false,
    };
    let env = MetaVarEnv::new();
    let grep = TS::Tsx.ast_grep("[1, 'skip', 2, 3]");
    let root = grep.root();
    let first = root.find("1").unwrap();
    let second = root.find("2").unwrap();
    let later = root.find("3").unwrap();
    assert_eq!(rule.find_index(&second, &env), Some(1));
    assert_eq!(rule.find_index(&later, &env), None);

    let reverse = NthChild {
      reverse: true,
      ..rule
    };
    assert_eq!(reverse.find_index(&first, &env), None);
    assert_eq!(reverse.find_index(&later, &env), Some(0));
    assert_eq!(reverse.find_index(&second, &env), Some(1));
  }

  #[test]
  fn test_find_of_rule() {
    let regex = RegexMatcher::try_new(r"2|3").unwrap();
    let i = find_index(Some(Rule::Regex(regex.clone())), false);
    assert_eq!(i, Some(0));
    let i = find_index(Some(Rule::Regex(regex)), true);
    assert_eq!(i, Some(1));
  }

  // A metavar-binding ofRule (e.g. `pattern: $S`) must not let bindings leak
  // from one sibling to the next while counting; otherwise only the first
  // sibling is counted and the position match silently fails.
  #[test]
  fn test_find_of_rule_with_metavar() {
    use ast_grep_core::Pattern;
    // every element matches `$S`, so all four siblings must be counted and the
    // index of node `2` (the 2nd element) must be 1, not lost to a binding leak.
    let i = find_index(Some(Rule::Pattern(Pattern::new("$S", TS::Tsx))), false);
    assert_eq!(i, Some(1));
  }

  // When a node matches `ofRule` but fails the `position` check, `nthChild`
  // must not leak `ofRule` bindings into `env`. Otherwise relational rules
  // (`has`, `inside`, `precedes`, `follows`) that probe candidates with a
  // shared `env` poison later candidates with the failed candidate's binding.
  #[test]
  fn test_nth_child_position_mismatch_does_not_leak_env() {
    let rule = deser("nthChild: { position: 2, ofRule: { pattern: '$A' } }");
    let grep = TS::Tsx.ast_grep("[1, 2]");
    let first = grep.root().find("1").expect("should find first element");
    let mut env = Cow::Owned(MetaVarEnv::new());
    assert!(
      rule
        .match_node_with_env(first.get_node().clone(), &mut env)
        .is_none()
    );
    assert!(
      env.get_match("A").is_none(),
      "failed nthChild must not leak $A into env"
    );
  }

  #[test]
  fn test_has_nth_child_of_rule_with_metavar() {
    let rule = deser(
      r"
kind: array
has:
  nthChild:
    position: 2
    ofRule:
      pattern: '$A'
",
    );
    let grep = TS::Tsx.ast_grep("[1, 2]");
    let matched = grep
      .root()
      .find(rule)
      .expect("array should match its 2nd child via has + nthChild.ofRule");
    assert_eq!(
      matched.get_env().get_match("A").map(|n| n.text()),
      Some(Cow::Borrowed("2"))
    );
  }

  #[test]
  fn test_of_rule_has_counts_the_parent() {
    let rule = deser("nthChild: { position: 2, ofRule: { has: { kind: number } } }");
    let grep = TS::Tsx.ast_grep("[[1], [2]]");
    let matched = grep.root().find(rule).expect("second array should match");
    assert_eq!(matched.text(), "[2]");
  }

  #[test]
  fn test_of_rule_precedes_counts_the_candidate() {
    let rule =
      deser("nthChild: { position: 1, ofRule: { precedes: { kind: number, stopBy: end } } }");
    let grep = TS::Tsx.ast_grep("[1, 2, 3]");
    let matched = grep.root().find(rule).expect("first number should match");
    assert_eq!(matched.text(), "1");
  }

  fn parse(s: &str) -> FunctionalPosition {
    parse_an_b(s).expect("should parse")
  }
  fn test_parse(s: &str, step: i32, offset: i32) {
    let pos = parse(s);
    assert_eq!(pos.step_size, step, "{s}: wrong step");
    assert_eq!(pos.offset, offset, "{s}: wrong offset");
  }

  #[test]
  fn test_parse_selector() {
    // https://www.w3.org/TR/css-syntax-3/#anb-microsyntax
    test_parse("12n + 2", 12, 2);
    test_parse("-12n + 21", -12, 21);
    test_parse("-12n - 21", -12, -21);
    test_parse("2n + 0", 2, 0);
    test_parse("-1n + 6", -1, 6);
    test_parse("-4n + 10", -4, 10);
    test_parse("0n + 5", 0, 5);
    test_parse("2", 0, 2);
    test_parse("-2", 0, -2);
    test_parse("n", 1, 0);
    test_parse("-n", -1, 0);
    test_parse("N", 1, 0);
    test_parse("-N", -1, 0);
    test_parse("123   n", 123, 0);
  }

  fn parse_error(s: &str, name: &str) {
    let Err(err) = parse_an_b(s) else {
      panic!("should parse error: {s}");
    };
    match err {
      NthChildError::InvalidSyntax => assert_eq!(name, "syntax"),
      NthChildError::NumberTooLarge => assert_eq!(name, "overflow"),
      NthChildError::IllegalCharacter(_) => assert_eq!(name, "character"),
      NthChildError::InvalidRule(_) => assert_eq!(name, "rule"),
    }
  }

  #[test]
  fn test_error() {
    parse_error("3a + b", "character");
    parse_error("3 - n", "syntax");
    parse_error("3 ++ n", "syntax");
    parse_error("n++", "syntax");
    parse_error("3 + 5", "syntax");
    parse_error("3n +", "syntax");
    parse_error("3n + n", "syntax");
    parse_error("n + 3n", "syntax");
    parse_error("+ n + n", "syntax");
    parse_error("+ n - n", "syntax");
    parse_error("nN", "syntax");
    parse_error("+", "syntax");
    parse_error("-", "syntax");
    parse_error("a", "character");
    parse_error("+a", "character");
    parse_error("na", "character");
  }

  #[test]
  fn test_number_too_large() {
    parse_error("99999999999999999999", "overflow");
    parse_error("2147483648", "overflow");
    parse_error("-2147483649", "overflow");
    parse_error("99999999999n + 1", "overflow");
    parse_error("2n + 99999999999", "overflow");
    // the largest value that fits is still accepted
    test_parse("2147483647", 0, 2147483647);
    test_parse("-2147483647", 0, -2147483647);
    test_parse("2147483647n", 2147483647, 0);
    // i32::MIN fits, so it is accepted for both the coefficient and the offset
    test_parse("-2147483648", 0, i32::MIN);
    test_parse("-2147483648n + 1", i32::MIN, 1);
    test_parse("2n - 2147483648", 2, i32::MIN);
    test_parse("-2147483648n - 2147483648", i32::MIN, i32::MIN);
    parse_error("-2147483649", "overflow");
    parse_error("-99999999999999999999n", "overflow");
    parse_error("2n - 2147483649", "overflow");
    parse_error("2147483648n", "overflow");
  }

  #[test]
  fn test_extreme_position_does_not_overflow() {
    let position = FunctionalPosition {
      step_size: 2,
      offset: i32::MIN,
    };
    assert!(!position.is_matched(0));
    assert!(position.is_matched(1));
    let position = FunctionalPosition {
      step_size: i32::MIN,
      offset: i32::MAX,
    };
    assert!(!position.is_matched(0));
    assert!(position.is_matched(i32::MAX as usize - 1));
    let position = FunctionalPosition {
      step_size: i32::MIN,
      offset: 1,
    };
    assert!(position.is_matched(0));
    assert!(!position.is_matched(1));
    let position = FunctionalPosition {
      step_size: i32::MIN,
      offset: i32::MIN,
    };
    assert!(!position.is_matched(0));
    assert!(!position.is_matched(i32::MAX as usize));
  }

  #[test]
  fn test_numeric_position_too_large() {
    // 4294967297 used to wrap around to 1 and match the first child
    let rule: SerializableRule = from_str("nthChild: 4294967297").expect("should parse");
    let env = DeserializeEnv::new(TS::Tsx);
    let Err(err) = env.deserialize_rule(rule) else {
      panic!("should be an error");
    };
    assert!(matches!(
      err,
      RuleSerializeError::NthChild(NthChildError::NumberTooLarge)
    ));
    let rule: SerializableRule =
      from_str("nthChild: { position: 4294967297 }").expect("should parse");
    assert!(env.deserialize_rule(rule).is_err());
  }

  fn deser(src: &str) -> Rule {
    let rule: SerializableRule = from_str(src).expect("cannot parse rule");
    let env = DeserializeEnv::new(TS::Tsx);
    env.deserialize_rule(rule).expect("should deserialize")
  }

  #[test]
  fn test_serialize() {
    let root = TS::Tsx.ast_grep("[1,2,3,4]");
    let root = root.root();
    let rule = deser(r"nthChild: 3");
    assert_eq!(root.find(rule).expect("should find").text(), "3");
    let rule = deser(r"nthChild: { position: 2n + 2 }");
    assert_eq!(root.find(rule).expect("should find").text(), "2");
    let rule = deser(r"nthChild: { position: 2n + 2, reverse: true }");
    assert_eq!(root.find(rule).expect("should find").text(), "1");
    let rule = deser(r"nthChild: { position: 2n + 2, ofRule: {regex: '2|3'} }");
    assert_eq!(root.find(rule).expect("should find").text(), "3");
  }

  #[test]
  fn test_object_form_rejects_unknown_keys() {
    let valid = "nthChild: { position: 1, reverse: true, ofRule: { kind: number } }";
    assert!(from_str::<SerializableRule>(valid).is_ok());
    for src in [
      "nthChild: { position: 1, ofrule: { kind: number } }",
      "nthChild: { position: 1, reversed: true }",
    ] {
      assert!(from_str::<SerializableRule>(src).is_err(), "{src}");
    }
  }

  #[test]
  fn test_defined_vars() {
    let rule = deser(r"nthChild: { position: 2, ofRule: {pattern: '$A'} }");
    assert_eq!(rule.defined_vars(), vec!["A"].into_iter().collect());
  }

  #[test]
  fn test_verify_util() {
    let rule = deser(r"nthChild: { position: 2, ofRule: {pattern: '$A'} }");
    assert!(rule.verify_util().is_ok());
  }
}
