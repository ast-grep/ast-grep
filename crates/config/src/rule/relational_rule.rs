use super::deserialize_env::DeserializeEnv;
use super::stop_by::{SerializableStopBy, StopBy};
use crate::DenyUnknownKeys;
use crate::rule::{Rule, RuleSerializeError, SerializableRule};
use ast_grep_core::language::Language;
use ast_grep_core::meta_var::MetaVarEnv;
use ast_grep_core::{Doc, Matcher, Node};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashSet;

#[derive(Serialize, Deserialize, Clone, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(
  deny_unknown_fields,
  description = "A relational rule object, which is a Rule object with two additional fields stopBy and field."
)]
pub struct Relation {
  #[serde(flatten)]
  pub rule: SerializableRule,
  #[serde(default)]
  pub stop_by: SerializableStopBy,
  pub field: Option<String>,
  // Must be the last flattened field so the rule consumes its keys first.
  #[serde(flatten, deserialize_with = "deny_unknown_relation_keys")]
  #[schemars(skip)]
  pub(crate) unknown_keys: DenyUnknownKeys,
}

fn deny_unknown_relation_keys<'de, D: serde::Deserializer<'de>>(
  deserializer: D,
) -> Result<DenyUnknownKeys, D::Error> {
  const FIELDS: &[&str] = &[
    "pattern", "kind", "regex", "nthChild", "range", "inside", "has", "precedes", "follows", "all",
    "any", "not", "matches", "stopBy", "field",
  ];
  DenyUnknownKeys::with_fields(deserializer, FIELDS)
}

fn field_name_to_id<L: Language>(
  field: Option<String>,
  stop_by: &SerializableStopBy,
  env: &DeserializeEnv<L>,
) -> Result<Option<u16>, RuleSerializeError> {
  let Some(field) = field else {
    return Ok(None);
  };
  if !matches!(stop_by, SerializableStopBy::Neighbor) {
    return Err(RuleSerializeError::InvalidFieldStopBy);
  }
  match env.lang.field_to_id(&field) {
    Some(id) => Ok(Some(id)),
    None => Err(RuleSerializeError::InvalidField(field)),
  }
}

pub struct Inside {
  outer: Rule,
  field: Option<u16>,
  stop_by: StopBy,
}
impl Inside {
  pub(crate) fn rule(rule: Rule) -> Self {
    Self {
      outer: rule,
      field: None,
      stop_by: StopBy::Neighbor,
    }
  }
  pub(crate) fn rule_descent(rule: Rule) -> Self {
    Self {
      outer: rule,
      field: None,
      stop_by: StopBy::End,
    }
  }
  pub fn try_new<L: Language>(
    relation: Relation,
    env: &DeserializeEnv<L>,
  ) -> Result<Self, RuleSerializeError> {
    Ok(Self {
      field: field_name_to_id(relation.field, &relation.stop_by, env)?,
      stop_by: StopBy::try_from(relation.stop_by, env)?,
      outer: env.deserialize_rule(relation.rule)?, // TODO
    })
  }

  pub fn defined_vars(&self) -> HashSet<&str> {
    self
      .outer
      .defined_vars()
      .union(&self.stop_by.defined_vars())
      .copied()
      .collect()
  }

  pub fn verify_util(&self) -> Result<(), RuleSerializeError> {
    self.outer.verify_util()?;
    self.stop_by.verify_util()
  }
}

impl Matcher for Inside {
  fn match_node_with_env<'tree, D: Doc>(
    &self,
    node: Node<'tree, D>,
    env: &mut Cow<MetaVarEnv<'tree, D>>,
  ) -> Option<Node<'tree, D>> {
    if let Some(field) = self.field {
      let parent = node.parent()?;
      if !parent
        .children_by_field_id(field)
        .any(|n| n.node_id() == node.node_id())
      {
        return None;
      }
      return self.outer.match_node_with_env(parent, env);
    }
    self.stop_by.find(
      || node.parent(),
      || node.ancestors(),
      |n| self.outer.match_node_with_env(n, env),
    )
  }
}

pub struct Has {
  inner: Rule,
  stop_by: StopBy,
  field: Option<u16>,
}
impl Has {
  pub(crate) fn rule(rule: Rule) -> Self {
    Self {
      inner: rule,
      field: None,
      stop_by: StopBy::Neighbor,
    }
  }
  pub(crate) fn rule_descent(rule: Rule) -> Self {
    Self {
      inner: rule,
      field: None,
      stop_by: StopBy::End,
    }
  }
  pub fn try_new<L: Language>(
    relation: Relation,
    env: &DeserializeEnv<L>,
  ) -> Result<Self, RuleSerializeError> {
    Ok(Self {
      field: field_name_to_id(relation.field, &relation.stop_by, env)?,
      stop_by: StopBy::try_from(relation.stop_by, env)?,
      inner: env.deserialize_rule(relation.rule)?,
    })
  }

  pub fn defined_vars(&self) -> HashSet<&str> {
    self
      .inner
      .defined_vars()
      .union(&self.stop_by.defined_vars())
      .copied()
      .collect()
  }

  pub fn verify_util(&self) -> Result<(), RuleSerializeError> {
    self.inner.verify_util()?;
    self.stop_by.verify_util()
  }
}

impl Matcher for Has {
  fn match_node_with_env<'tree, D: Doc>(
    &self,
    node: Node<'tree, D>,
    env: &mut Cow<MetaVarEnv<'tree, D>>,
  ) -> Option<Node<'tree, D>> {
    if let Some(field) = self.field {
      // a repeated field has several children, check all of them
      return node
        .children_by_field_id(field)
        .find_map(|nd| self.inner.match_node_with_env(nd, env));
    }
    match &self.stop_by {
      StopBy::Neighbor => node
        .children()
        .find_map(|n| self.inner.match_node_with_env(n, env)),
      StopBy::End => node
        .dfs()
        .skip(1)
        .find_map(|n| self.inner.match_node_with_env(n, env)),
      StopBy::Rule(matcher) => {
        // TODO: use Pre traversal to reduce stack allocation
        node.children().find_map(|n| {
          self.inner.match_node_with_env(n.clone(), env).or_else(|| {
            if n.is_leaf() || n.matches(matcher) {
              None
            } else {
              self.match_node_with_env(n, env)
            }
          })
        })
      }
    }
  }
}

pub struct Precedes {
  later: Rule,
  stop_by: StopBy,
}
impl Precedes {
  pub fn try_new<L: Language>(
    relation: Relation,
    env: &DeserializeEnv<L>,
  ) -> Result<Self, RuleSerializeError> {
    if relation.field.is_some() {
      return Err(RuleSerializeError::FieldNotSupported);
    }
    Ok(Self {
      stop_by: StopBy::try_from(relation.stop_by, env)?,
      later: env.deserialize_rule(relation.rule)?,
    })
  }

  pub fn defined_vars(&self) -> HashSet<&str> {
    self
      .later
      .defined_vars()
      .union(&self.stop_by.defined_vars())
      .copied()
      .collect()
  }

  pub fn verify_util(&self) -> Result<(), RuleSerializeError> {
    self.later.verify_util()?;
    self.stop_by.verify_util()
  }
}
impl Matcher for Precedes {
  fn match_node_with_env<'tree, D: Doc>(
    &self,
    node: Node<'tree, D>,
    env: &mut Cow<MetaVarEnv<'tree, D>>,
  ) -> Option<Node<'tree, D>> {
    let next = || node.next();
    let next_all = || node.next_all();
    let finder = |n| self.later.match_node_with_env(n, env);
    self.stop_by.find(next, next_all, finder)
  }
}

pub struct Follows {
  former: Rule,
  stop_by: StopBy,
}
impl Follows {
  pub(crate) fn rule(rule: Rule) -> Self {
    Self {
      former: rule,
      stop_by: StopBy::Neighbor,
    }
  }
  pub(crate) fn rule_descent(rule: Rule) -> Self {
    Self {
      former: rule,
      stop_by: StopBy::End,
    }
  }
  pub fn try_new<L: Language>(
    relation: Relation,
    env: &DeserializeEnv<L>,
  ) -> Result<Self, RuleSerializeError> {
    if relation.field.is_some() {
      return Err(RuleSerializeError::FieldNotSupported);
    }
    Ok(Self {
      stop_by: StopBy::try_from(relation.stop_by, env)?,
      former: env.deserialize_rule(relation.rule)?,
    })
  }
  pub fn defined_vars(&self) -> HashSet<&str> {
    self
      .former
      .defined_vars()
      .union(&self.stop_by.defined_vars())
      .copied()
      .collect()
  }

  pub fn verify_util(&self) -> Result<(), RuleSerializeError> {
    self.former.verify_util()?;
    self.stop_by.verify_util()
  }
}
impl Matcher for Follows {
  fn match_node_with_env<'tree, D: Doc>(
    &self,
    node: Node<'tree, D>,
    env: &mut Cow<MetaVarEnv<'tree, D>>,
  ) -> Option<Node<'tree, D>> {
    let prev = || node.prev();
    let prev_all = || node.prev_all();
    let finder = |n| self.former.match_node_with_env(n, env);
    self.stop_by.find(prev, prev_all, finder)
  }
}

#[cfg(test)]
mod test {
  use super::*;
  use crate::test::TypeScript as TS;
  use ast_grep_core::Pattern;
  use ast_grep_core::matcher::{KindMatcher, RegexMatcher};
  use ast_grep_core::ops as o;
  use ast_grep_core::{Language, tree_sitter::LanguageExt};

  fn find_rule<M: Matcher>(src: &str, matcher: M) -> Option<String> {
    let grep = TS::Tsx.ast_grep(src);
    grep.root().find(matcher).map(|s| s.text().to_string())
  }

  fn test_found<M: Matcher>(found_list: &[&str], matcher: M) {
    for found in found_list {
      assert!(find_rule(found, &matcher).is_some());
    }
  }

  fn test_not_found<M: Matcher>(not_found_list: &[&str], matcher: M) {
    for found in not_found_list {
      assert!(find_rule(found, &matcher).is_none());
    }
  }

  fn make_rule(target: &str, relation: Rule) -> impl Matcher {
    o::All::new(vec![Rule::Pattern(Pattern::new(target, TS::Tsx)), relation])
  }

  // A `not` sub-rule must never export a metavariable binding. When the negated
  // inner matches some candidate (making the negation fail) the relational
  // `find_map` keeps probing later candidates with the SAME env; without
  // rollback in `Not`, the inner's stray binding survives into the eventual
  // successful match. Here the nearest preceding sibling is a `return $A`
  // (negated inner matches, would bind A=foo), while a farther sibling lets the
  // negation succeed, so the match should bind nothing.
  #[test]
  fn test_not_in_relation_does_not_leak_env() {
    use ast_grep_core::ops as o;
    let follows = Follows {
      former: Rule::Not(Box::new(o::Not::new(Rule::Pattern(Pattern::new(
        "return $A",
        TS::Tsx,
      ))))),
      stop_by: StopBy::End,
    };
    let grep = TS::Tsx.ast_grep("function f() { bar(); return foo; target; }");
    let root = grep.root();
    let target = root
      .dfs()
      .find(|n| n.text() == "target;")
      .expect("find target stmt");
    let mut env = Cow::Owned(MetaVarEnv::new());
    let matched = follows.match_node_with_env(target, &mut env);
    assert!(matched.is_some(), "target follows a non-return statement");
    let leaked = env.get_match("A").map(|n| n.text().to_string());
    assert!(
      leaked.is_none(),
      "`not` must not leak a binding for $A, got {leaked:?}"
    );
  }

  #[test]
  fn test_precedes_operator() {
    let precedes = Precedes {
      later: Rule::Pattern(Pattern::new("var a = 1", TS::Tsx)),
      stop_by: StopBy::End,
    };
    let rule = make_rule("var b = 2", Rule::Precedes(Box::new(precedes)));
    test_found(
      &[
        "var b = 2; var a = 1;",
        "var b = 2; alert(b); var a = 1;",
        "var b = 2; var a = 1",
        "var b = 2\n var a = 1",
      ],
      &rule,
    );
    test_not_found(
      &[
        "var a = 1",
        "var b = 2; var a = 2;",
        "var a = 1; var b = 2;",
        "{ var a = 1 }",
        "var b = 2; { var a = 1 }",
      ],
      &rule,
    );
  }

  #[test]
  fn test_precedes_immediate() {
    let precedes = Precedes {
      later: Rule::Pattern(Pattern::new("var a = 1", TS::Tsx)),
      stop_by: StopBy::Neighbor,
    };
    let rule = make_rule("var b = 2", Rule::Precedes(Box::new(precedes)));
    test_found(
      &[
        "var b = 2; var a = 1;",
        "var b = 2; var a = 1",
        "var b = 2\n var a = 1",
        "{ var b = 2; var a = 1 }",
        "function test() { var b = 2; var a = 1 }",
      ],
      &rule,
    );
    test_not_found(
      &[
        "var a = 1",
        "var b = 2; var a = 2;",
        "var a = 1; var b = 2;",
        "var b = 2; alert(b); var a = 1;",
        "{ var b = 2 } var a = 1;",
      ],
      &rule,
    );
  }

  #[test]
  fn test_follows_operator() {
    let follows = Follows {
      former: Rule::Pattern(Pattern::new("var b = 2", TS::Tsx)),
      stop_by: StopBy::End,
    };
    let rule = make_rule("var a = 1", Rule::Follows(Box::new(follows)));
    test_found(
      &[
        "var b = 2; var a = 1;",
        "var b = 2; var a = 1",
        "var b = 2; alert(b); var a = 1",
        "var b = 2\n var a = 1",
        "alert(b); var b = 2; var a = 1",
        "{var b = 2; var a = 1;}", // inside block
      ],
      &rule,
    );
    test_not_found(
      &[
        "var a = 1",
        "var b = 2",
        "var a = 1; var b = 2;",
        "var a = 1; alert(b) ;var b = 2;",
        "var a = 1\n var b = 2;",
        "{var b = 2;} var a = 1;", // inside block
      ],
      &rule,
    );
  }

  #[test]
  fn test_follows_immediate() {
    let follows = Follows {
      former: Rule::Pattern(Pattern::new("var b = 2", TS::Tsx)),
      stop_by: StopBy::Neighbor,
    };
    let rule = make_rule("var a = 1", Rule::Follows(Box::new(follows)));
    test_found(
      &[
        "var b = 2; var a = 1;",
        "var b = 2; var a = 1",
        "var b = 2\n var a = 1",
        "alert(b); var b = 2; var a = 1",
        "{var b = 2; var a = 1;}", // inside block
      ],
      &rule,
    );
    test_not_found(
      &[
        "var a = 1",
        "var b = 2",
        "var a = 1; var b = 2;",
        "var a = 1; alert(b) ;var b = 2;",
        "var a = 1\n var b = 2;",
        "var b = 2; alert(b); var a = 1", // not immediate
        "{var b = 2;} var a = 1;",        // inside block
      ],
      &rule,
    );
  }

  #[test]
  fn test_has_rule() {
    let has = Has {
      stop_by: StopBy::End,
      inner: Rule::Pattern(Pattern::new("var a = 1", TS::Tsx)),
      field: None,
    };
    let rule = make_rule("function test() { $$$ }", Rule::Has(Box::new(has)));
    test_found(
      &[
        "function test() { var a = 1 }",
        "function test() { var a = 1; var b = 2 }",
        "function test() { function nested() { var a = 1 } }",
        "function test() { if (nested) { var a = 1 } }",
      ],
      &rule,
    );
    test_not_found(
      &[
        "var test = function () { var a = 2 }",
        "function test() { var a = 2 }",
        "function test() { let a = 1; var b = 2 }",
        "if (test) {  { var a = 1 } }",
      ],
      &rule,
    );
  }

  #[test]
  fn test_has_until_should_not_abort_prematurely() {
    let has = Has {
      stop_by: StopBy::Rule(Rule::Kind(KindMatcher::new(
        "function_declaration",
        TS::Tsx,
      ))),
      inner: Rule::Pattern(Pattern::new("var a = 1", TS::Tsx)),
      field: None,
    };
    let rule = make_rule("function test() { $$$ }", Rule::Has(Box::new(has)));
    test_found(
      &[
        "function test() { var a = 1}",
        "function test() { function inner() { var a = 1 }; var a = 1}",
      ],
      &rule,
    );
    test_not_found(
      &[
        "function test() { var a = 2}",
        "function test() { function inner() { var a = 1 }}",
      ],
      &rule,
    );
  }

  #[test]
  fn test_has_until_should_be_inclusive() {
    let has = Has {
      stop_by: StopBy::Rule(Rule::Kind(KindMatcher::new(
        "function_declaration",
        TS::Tsx,
      ))),
      inner: Rule::Pattern(Pattern::new("function inner() {$$$}", TS::Tsx)),
      field: None,
    };
    let rule = make_rule("function test() { $$$ }", Rule::Has(Box::new(has)));
    test_found(
      &[
        "function test() { function inner() { var a = 1 };}",
        "function test() { var a = 1; function inner() { var a = 1 };}",
        "function test() { if (false) { function inner() { var a = 1 };} }",
      ],
      &rule,
    );
    test_not_found(
      &[
        "function test() { var a = 2}",
        "function test() { function bbb() { function inner() { var a = 1 } }}",
      ],
      &rule,
    );
  }

  #[test]
  fn test_has_checks_leaves_before_stopping() {
    let has = Has {
      stop_by: StopBy::Rule(Rule::Kind(KindMatcher::new("identifier", TS::Tsx))),
      inner: Rule::Pattern(Pattern::new("target", TS::Tsx)),
      field: None,
    };
    let rule = make_rule("foo($$$)", Rule::Has(Box::new(has)));
    test_found(&["foo(other, target)"], &rule);
    test_not_found(&["foo(other)"], &rule);
  }

  #[test]
  fn test_has_immediate() {
    let has = Has {
      stop_by: StopBy::Neighbor,
      inner: Rule::Pattern(Pattern::new("var a = 1", TS::Tsx)),
      field: None,
    };
    let rule = o::All::new(vec![
      Rule::Pattern(Pattern::new("{ $$$ }", TS::Tsx)),
      Rule::Inside(Box::new(Inside {
        outer: Rule::Pattern(Pattern::new("function test() { $$$ }", TS::Tsx)),
        stop_by: StopBy::Neighbor,
        field: None,
      })),
      Rule::Has(Box::new(has)),
    ]);
    test_found(
      &[
        "function test() { var a = 1 }",
        "function test() { var a = 1; var b = 2 }",
      ],
      &rule,
    );
    test_not_found(
      &[
        "var test = function () { var a = 2 }",
        "function test() { var a = 2 }",
        "function test() { let a = 1; var b = 2 }",
        "if (test) {  { var a = 1 } }",
        // nested
        "function test() { if (nested) { var a = 1 } }",
        "function test() { function nested() { var a = 1 } }",
      ],
      &rule,
    );
  }

  #[test]
  fn test_inside_rule() {
    let inside = Inside {
      stop_by: StopBy::End,
      outer: Rule::Pattern(Pattern::new("function test() { $$$ }", TS::Tsx)),
      field: None,
    };
    let rule = make_rule("var a = 1", Rule::Inside(Box::new(inside)));
    test_found(
      &[
        "function test() { var a = 1 }",
        "function test() { var a = 1; var b = 2 }",
        "function test() { function nested() { var a = 1 } }",
        "function test() { if (nested) { var a = 1 } }",
      ],
      &rule,
    );
    test_not_found(
      &[
        "var test = function () { var a = 2 }",
        "function test() { var a = 2 }",
        "function test() { let a = 1; var b = 2 }",
        "if (test) {  { var a = 1 } }",
      ],
      &rule,
    );
  }

  #[test]
  fn test_inside_inclusive() {
    let inside = Inside {
      stop_by: StopBy::Rule(Rule::Kind(KindMatcher::new(
        "function_declaration",
        TS::Tsx,
      ))),
      outer: Rule::Pattern(Pattern::new("function test() { $$$ }", TS::Tsx)),
      field: None,
    };
    let rule = make_rule("var a = 1", Rule::Inside(Box::new(inside)));
    test_found(
      &[
        "function test() { var a = 1 }",
        "function test() { var a = 1; var b = 2 }",
        "function test() { if (nested) { var a = 1 } }",
        "function test() { var b = function(nested) { var a = 1 } }",
      ],
      &rule,
    );
    test_not_found(
      &[
        "function test() { function nested() { var a = 1 } }",
        "var test = function () { var a = 2 }",
        "function test() { var a = 2 }",
        "function test() { let a = 1; var b = 2 }",
      ],
      &rule,
    );
  }

  #[test]
  fn test_inside_immediate() {
    let inside = Inside {
      stop_by: StopBy::Neighbor,
      outer: Rule::All(o::All::new(vec![
        Rule::Pattern(Pattern::new("{ $$$ }", TS::Tsx)),
        Rule::Inside(Box::new(Inside {
          outer: Rule::Pattern(Pattern::new("function test() { $$$ }", TS::Tsx)),
          stop_by: StopBy::Neighbor,
          field: None,
        })),
      ])),
      field: None,
    };
    let rule = make_rule("var a = 1", Rule::Inside(Box::new(inside)));
    test_found(
      &[
        "function test() { var a = 1 }",
        "function test() { var a = 1; var b = 2 }",
      ],
      &rule,
    );
    test_not_found(
      &[
        "var test = function () { var a = 2 }",
        "function test() { var a = 2 }",
        "function test() { let a = 1; var b = 2 }",
        "if (test) {  { var a = 1 } }",
        // nested
        "function test() { function nested() { var a = 1 } }",
        "function test() { if (nested) { var a = 1 } }",
      ],
      &rule,
    );
  }

  #[test]
  fn test_inside_field() {
    let inside = Inside {
      stop_by: StopBy::Neighbor,
      outer: Rule::Kind(KindMatcher::new("for_statement", TS::Tsx)),
      field: TS::Tsx.field_to_id("condition"),
    };
    let rule = make_rule("a = 1", Rule::Inside(Box::new(inside)));
    test_found(&["for (;a = 1;) {}"], &rule);
    test_not_found(&["for (;; a = 1) {}"], &rule);
  }

  #[test]
  fn test_has_field() {
    let has = Has {
      stop_by: StopBy::Neighbor,
      inner: Rule::Pattern(Pattern::new("a = 1", TS::Tsx)),
      field: TS::Tsx.field_to_id("condition"),
    };
    let rule = o::All::new(vec![
      Rule::Kind(KindMatcher::new("for_statement", TS::Tsx)),
      Rule::Has(Box::new(has)),
    ]);
    test_found(&["for (;a = 1;) {}"], &rule);
    test_not_found(&["for (;; a = 1) {}", "for (;;) { a = 1}"], &rule);
  }

  #[test]
  fn test_relation_rejects_unknown_keys() {
    // a misspelled key under a relational rule must fail as it does at the rule level
    let src = "kind: identifier\ninside:\n  kind: program\n  stopby: end\n";
    let Err(err) = crate::from_str::<SerializableRule>(src) else {
      panic!("unknown key `stopby` should be rejected");
    };
    let err = err.to_string();
    assert!(err.contains("unknown field `stopby`"), "{err}");
    assert!(err.contains("stopBy"), "{err}");
    assert!(!err.contains("language"), "{err}");
    let src = "kind: call_expression\nhas:\n  kind: identifier\n  regx: ^foo$\n";
    assert!(crate::from_str::<SerializableRule>(src).is_err());
    let src = "follows: { precedes: { kind: identifier, stopby: end } }";
    assert!(crate::from_str::<SerializableRule>(src).is_err());
    let src = "template: ''\nexpandEnd:\n  kind: ','\n  stopby: end\n";
    assert!(crate::from_str::<crate::fixer::SerializableFixer>(src).is_err());
    let src = "kind: identifier\ninside:\n  kind: program\n  stopBy: neighbor\n  field: body\n";
    assert!(crate::from_str::<SerializableRule>(src).is_ok());
  }

  #[test]
  fn test_inside_repeated_field() {
    // `attribute` is a repeated field: every JSX attribute is in it, not only the first one
    let inside = Inside {
      stop_by: StopBy::Neighbor,
      outer: Rule::Kind(KindMatcher::new("jsx_self_closing_element", TS::Tsx)),
      field: TS::Tsx.field_to_id("attribute"),
    };
    let rule = o::All::new(vec![
      Rule::Kind(KindMatcher::new("jsx_attribute", TS::Tsx)),
      Rule::Regex(RegexMatcher::try_new("^b=").unwrap()),
      Rule::Inside(Box::new(inside)),
    ]);
    test_found(
      &[
        "<A b={2} />",
        "<A a={1} b={2} />",
        "<A a={1} c={3} b={2} />",
      ],
      &rule,
    );
    test_not_found(&["<A a={1} />", "<A a={1} c={3} />"], &rule);
  }

  #[test]
  fn test_has_repeated_field() {
    let has = Has {
      stop_by: StopBy::Neighbor,
      inner: Rule::All(o::All::new(vec![
        Rule::Kind(KindMatcher::new("jsx_attribute", TS::Tsx)),
        Rule::Regex(RegexMatcher::try_new("^b=").unwrap()),
      ])),
      field: TS::Tsx.field_to_id("attribute"),
    };
    let rule = o::All::new(vec![
      Rule::Kind(KindMatcher::new("jsx_self_closing_element", TS::Tsx)),
      Rule::Has(Box::new(has)),
    ]);
    test_found(
      &[
        "<A b={2} />",
        "<A a={1} b={2} />",
        "<A a={1} c={3} b={2} />",
      ],
      &rule,
    );
    test_not_found(&["<A a={1} />", "<A a={1} c={3} />"], &rule);
  }

  #[test]
  fn test_has_repeated_field_with_nested_search() {
    let env = DeserializeEnv::new(TS::Tsx);
    let yaml = r#"
kind: jsx_self_closing_element
has:
  field: attribute
  has:
    stopBy: end
    pattern: '2'
"#;
    let rule = env
      .deserialize_rule(crate::from_str(yaml).unwrap())
      .unwrap();
    test_found(&["<A b={2} />", "<A a={1} b={2} />"], &rule);
    test_not_found(&["<A a={1} b={3} />"], &rule);
  }

  #[test]
  fn test_field_requires_neighbor() {
    let env = DeserializeEnv::new(TS::Tsx);
    for relation in ["has", "inside"] {
      let parse = |stop_by: &str| {
        let yaml = format!("{relation}: {{ field: value, pattern: test{stop_by} }}");
        env.deserialize_rule(crate::from_str(&yaml).unwrap())
      };
      assert!(parse("").is_ok());
      assert!(parse(", stopBy: neighbor").is_ok());
      for stop in ["end", "{ kind: arrow_function }"] {
        assert!(matches!(
          parse(&format!(", stopBy: {stop}")),
          Err(RuleSerializeError::InvalidFieldStopBy)
        ));
      }
    }
  }

  #[test]
  fn test_invalid_field() {
    let env = DeserializeEnv::new(TS::Tsx);
    let relation = Relation {
      rule: crate::from_str("pattern: test").unwrap(),
      stop_by: SerializableStopBy::Neighbor,
      field: Some("invalid_field".to_string()),
      unknown_keys: Default::default(),
    };
    let inside = Inside::try_new(relation, &env);
    assert!(inside.is_err());
    match inside {
      Err(RuleSerializeError::InvalidField(_)) => {}
      _ => panic!("expected InvalidField error"),
    }
  }

  #[test]
  fn test_defined_vars() {
    let precedes = Precedes {
      later: Rule::Pattern(Pattern::new("var a = $A", TS::Tsx)),
      stop_by: StopBy::Rule(Rule::Pattern(Pattern::new("var b = $B", TS::Tsx))),
    };
    assert_eq!(precedes.defined_vars(), ["A", "B"].into_iter().collect());
    let follows = Follows {
      former: Rule::Pattern(Pattern::new("var a = 123", TS::Tsx)),
      stop_by: StopBy::Rule(Rule::Pattern(Pattern::new("var b = $B", TS::Tsx))),
    };
    assert_eq!(follows.defined_vars(), ["B"].into_iter().collect());
    let inside = Inside {
      stop_by: StopBy::Rule(Rule::Pattern(Pattern::new("var $C", TS::Tsx))),
      outer: Rule::Pattern(Pattern::new("var a = $A", TS::Tsx)),
      field: None,
    };
    assert_eq!(inside.defined_vars(), ["A", "C"].into_iter().collect());
    let has = Has {
      stop_by: StopBy::Rule(Rule::Kind(KindMatcher::new("for_statement", TS::Tsx))),
      inner: Rule::Pattern(Pattern::new("var a = $A", TS::Tsx)),
      field: None,
    };
    assert_eq!(has.defined_vars(), ["A"].into_iter().collect());
  }
}
