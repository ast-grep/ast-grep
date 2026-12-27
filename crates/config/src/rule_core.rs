use crate::DeserializeEnv;
use crate::check_var::{CheckHint, check_rule_with_hint};
use crate::rule::Rule;
use crate::rule::referent_rule::RuleRegistration;
use crate::rule::{RuleSerializeError, SerializableRule};
use crate::transform::{Transform, TransformError, Transformation};

use ast_grep_core::language::Language;
use ast_grep_core::meta_var::MetaVarEnv;
use ast_grep_core::{Doc, Matcher, Node};
use serde::{Deserialize, Serialize};
use serde_saphyr::Error as YamlError;

use bit_set::BitSet;
use schemars::JsonSchema;
use thiserror::Error;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Deref;

#[derive(Debug, Error)]
pub enum RuleCoreError {
  #[error("Fail to parse yaml as RuleConfig")]
  Yaml(#[from] Box<YamlError>),
  #[error("`utils` is not configured correctly.")]
  Utils(#[source] RuleSerializeError),
  #[error("`rule` is not configured correctly.")]
  Rule(#[from] RuleSerializeError),
  #[error("`constraints` is not configured correctly.")]
  Constraints(#[source] RuleSerializeError),
  #[error("`transform` is not configured correctly.")]
  Transform(#[from] TransformError),
  #[error("Undefined meta var `{0}` used in `{1}`.")]
  UndefinedMetaVar(String, &'static str),
}

impl From<YamlError> for RuleCoreError {
  fn from(error: YamlError) -> Self {
    Self::Yaml(Box::new(error))
  }
}

type RResult<T> = std::result::Result<T, RuleCoreError>;

/// Used for global rules, rewriters, and pyo3/napi
#[derive(Serialize, Deserialize, Clone, JsonSchema)]
pub struct SerializableRuleCore {
  /// A rule object to find matching AST nodes
  pub rule: SerializableRule,
  /// Additional meta variables pattern to filter matching
  pub constraints: Option<HashMap<String, SerializableRule>>,
  /// Utility rules that can be used in `matches`
  pub utils: Option<HashMap<String, SerializableRule>>,
  /// A dictionary for metavariable manipulation. Dict key is the new variable name.
  /// Dict value is a [transformation] that specifies how meta var is processed.
  /// See [transformation doc](https://ast-grep.github.io/reference/yaml/transformation.html).
  pub transform: Option<HashMap<String, Transformation>>,
}

impl SerializableRuleCore {
  /// This function assumes env's local is empty.
  fn get_deserialize_env<L: Language>(&self, env: DeserializeEnv<L>) -> RResult<DeserializeEnv<L>> {
    if let Some(utils) = &self.utils {
      let env = env.with_utils(utils).map_err(RuleCoreError::Utils)?;
      Ok(env)
    } else {
      Ok(env)
    }
  }

  fn get_constraints<L: Language>(
    &self,
    env: &DeserializeEnv<L>,
  ) -> RResult<HashMap<String, Rule>> {
    let mut constraints = HashMap::new();
    let Some(serde_cons) = &self.constraints else {
      return Ok(constraints);
    };
    for (key, ser) in serde_cons {
      let constraint = env
        .deserialize_rule(ser.clone())
        .map_err(RuleCoreError::Constraints)?;
      constraints.insert(key.to_string(), constraint);
    }
    Ok(constraints)
  }

  fn get_matcher_from_env<L: Language>(&self, env: &DeserializeEnv<L>) -> RResult<RuleCore> {
    let rule = env.deserialize_rule(self.rule.clone())?;
    let constraints = self.get_constraints(env)?;
    let transform = self
      .transform
      .as_ref()
      .map(|t| Transform::deserialize(t, env))
      .transpose()?;
    Ok(
      RuleCore::new(rule)
        .with_matchers(constraints)
        .with_registration(env.registration.clone())
        .with_transform(transform),
    )
  }

  pub fn get_matcher<L: Language>(&self, env: DeserializeEnv<L>) -> RResult<RuleCore> {
    self.get_matcher_with_hint(env, CheckHint::Normal)
  }

  pub(crate) fn get_matcher_with_hint<L: Language>(
    &self,
    env: DeserializeEnv<L>,
    hint: CheckHint,
  ) -> RResult<RuleCore> {
    let env = self.get_deserialize_env(env)?;
    let ret = self.get_matcher_from_env(&env)?;
    check_rule_with_hint(&ret, hint)?;
    Ok(ret)
  }
}

pub struct RuleCore {
  pub(crate) rule: Rule,
  pub(crate) constraints: HashMap<String, Rule>,
  kinds: Option<BitSet>,
  pub(crate) transform: Option<Transform>,
  // this is required to hold util rule reference
  pub(crate) registration: RuleRegistration,
}

impl RuleCore {
  #[inline]
  pub fn new(rule: Rule) -> Self {
    let kinds = rule.potential_kinds();
    Self {
      rule,
      kinds,
      ..Default::default()
    }
  }

  #[inline]
  pub fn with_matchers(self, constraints: HashMap<String, Rule>) -> Self {
    Self {
      constraints,
      ..self
    }
  }

  #[inline]
  pub fn with_registration(self, registration: RuleRegistration) -> Self {
    Self {
      registration,
      ..self
    }
  }

  #[inline]
  pub fn with_transform(self, transform: Option<Transform>) -> Self {
    Self { transform, ..self }
  }

  pub fn get_env<L: Language>(&self, lang: L) -> DeserializeEnv<L> {
    DeserializeEnv::from_registration(lang, self.registration.clone())
  }

  /// Get the meta variables that have real ast node matches
  /// that is, meta vars defined in the rules and constraints
  pub(crate) fn defined_node_vars(&self) -> HashSet<&str> {
    let mut ret = self.rule.defined_vars();
    for v in self.registration.get_local_util_vars() {
      ret.insert(v);
    }
    for constraint in self.constraints.values() {
      for var in constraint.defined_vars() {
        ret.insert(var);
      }
    }
    ret
  }

  pub fn defined_vars(&self) -> HashSet<&str> {
    let mut ret = self.defined_node_vars();
    if let Some(trans) = &self.transform {
      for key in trans.keys() {
        ret.insert(key);
      }
    }
    ret
  }

  pub(crate) fn do_match<'tree, D: Doc>(
    &self,
    node: Node<'tree, D>,
    env: &mut Cow<MetaVarEnv<'tree, D>>,
    enclosing_env: Option<&MetaVarEnv<'tree, D>>,
  ) -> Option<Node<'tree, D>> {
    if let Some(kinds) = &self.kinds
      && !kinds.contains(node.kind_id().into())
    {
      return None;
    }
    let ret = self.rule.match_node_with_env(node, env)?;
    if !env.to_mut().match_constraints(&self.constraints) {
      return None;
    }
    if let Some(trans) = &self.transform {
      let rewriters = self.registration.get_rewriters();
      let env = env.to_mut();
      if let Some(enclosing) = enclosing_env {
        trans.apply_transform(env, rewriters, enclosing);
      } else {
        let enclosing = env.clone();
        trans.apply_transform(env, rewriters, &enclosing);
      };
    }
    Some(ret)
  }
}
impl Deref for RuleCore {
  type Target = Rule;
  fn deref(&self) -> &Self::Target {
    &self.rule
  }
}

impl Default for RuleCore {
  #[inline]
  fn default() -> Self {
    Self {
      rule: Rule::default(),
      constraints: HashMap::default(),
      kinds: None,
      transform: None,
      registration: RuleRegistration::default(),
    }
  }
}

impl Matcher for RuleCore {
  fn match_node_with_env<'tree, D: Doc>(
    &self,
    node: Node<'tree, D>,
    env: &mut Cow<MetaVarEnv<'tree, D>>,
  ) -> Option<Node<'tree, D>> {
    self.do_match(node, env, None)
  }

  fn potential_kinds(&self) -> Option<BitSet> {
    self.kinds.clone()
  }
}

#[cfg(test)]
mod test {
  use super::*;
  use crate::SerializableGlobalRule;
  use crate::from_str;
  use crate::rewriter::{Rewriter, SerializableRewriter};
  use crate::rule::referent_rule::{ReferentRule, ReferentRuleError};
  use crate::test::TypeScript;
  use ast_grep_core::matcher::{Pattern, RegexMatcher};
  use ast_grep_core::tree_sitter::LanguageExt;

  fn get_matcher(src: &str) -> RResult<RuleCore> {
    let env = DeserializeEnv::new(TypeScript::Tsx);
    let rule: SerializableRuleCore = from_str(src).expect("should word");
    rule.get_matcher(env)
  }

  fn get_matcher_with_globals(rule_src: &str, globals_src: &str) -> RResult<RuleCore> {
    let globals: Vec<SerializableGlobalRule<TypeScript>> =
      from_str(globals_src).expect("should parse globals");
    let globals = DeserializeEnv::parse_global_utils(globals).expect("should parse global rules");
    let env = DeserializeEnv::new(TypeScript::Tsx).with_globals(&globals);
    let rule: SerializableRuleCore = from_str(rule_src).expect("should parse rule");
    rule.get_matcher(env)
  }

  // A `not` sub-rule must not leak a metavariable binding into the match env,
  // even when reached through a relational rule. Regression for the env-leak
  // class: the `return $A` sibling makes the negated inner match (binding A),
  // but `not` succeeds on a different sibling, so $A must remain unbound.
  #[test]
  fn test_not_does_not_leak_env_via_yaml() {
    use ast_grep_core::tree_sitter::LanguageExt;
    let matcher = get_matcher(
      r"
rule:
  kind: expression_statement
  regex: '^target'
  follows:
    not:
      pattern: return $A
    stopBy: end
",
    )
    .expect("rule should compile");
    let grep = TypeScript::Tsx.ast_grep("function f() { bar(); return foo; target; }");
    let nm = grep.root().find(&matcher).expect("should match target;");
    assert!(
      nm.get_env().get_match("A").is_none(),
      "`not` must export no binding for $A"
    );
  }

  #[test]
  fn test_rule_error() {
    let ret = get_matcher(r"rule: {kind: bbb}");
    assert!(matches!(ret, Err(RuleCoreError::Rule(_))));
  }

  #[test]
  fn test_utils_error() {
    let ret = get_matcher(
      r"
rule: { kind: number }
utils: { testa: {kind: bbb} }
  ",
    );
    assert!(matches!(ret, Err(RuleCoreError::Utils(_))));
  }

  #[test]
  fn test_undefined_utils_error() {
    let ret = get_matcher(r"rule: { kind: number, matches: undefined-util }");
    match ret {
      Err(RuleCoreError::Rule(RuleSerializeError::MatchesReference(
        ReferentRuleError::UndefinedUtil(name),
      ))) => {
        assert_eq!(name, "undefined-util");
      }
      _ => panic!("wrong error"),
    }
  }

  #[test]
  fn test_cyclic_transform_error() {
    let ret = get_matcher(
      r"
rule: { kind: number }
transform:
  A: {substring: {source: $B}}
  B: {substring: {source: $A}}",
    );
    assert!(matches!(
      ret,
      Err(RuleCoreError::Transform(TransformError::Cyclic(_)))
    ));
  }

  #[test]
  fn test_rule_reg_with_utils() {
    let env = DeserializeEnv::new(TypeScript::Tsx);
    let ser_rule: SerializableRuleCore =
      from_str("{rule: {matches: test}, utils: {test: {kind: number}} }").expect("should deser");
    let rule = ReferentRule::try_new("test".into(), &env.registration).expect("should work");
    let not = ReferentRule::try_new("test2".into(), &env.registration).expect("should work");
    let matcher = ser_rule.get_matcher(env).expect("should parse");
    let grep = TypeScript::Tsx.ast_grep("a = 123");
    assert!(grep.root().find(&matcher).is_some());
    assert!(grep.root().find(&rule).is_some());
    assert!(grep.root().find(&not).is_none());
    let grep = TypeScript::Tsx.ast_grep("a = '123'");
    assert!(grep.root().find(&matcher).is_none());
    assert!(grep.root().find(&rule).is_none());
    assert!(grep.root().find(&not).is_none());
  }

  #[test]
  fn test_augmented_rule() {
    let matcher = get_matcher(
      r"
rule:
  pattern: console.log($A)
  inside:
    stopBy: end
    pattern: function test() { $$$ }
",
    )
    .expect("should parse");
    let grep = TypeScript::Tsx.ast_grep("console.log(1)");
    assert!(grep.root().find(&matcher).is_none());
    let grep = TypeScript::Tsx.ast_grep("function test() { console.log(1) }");
    assert!(grep.root().find(&matcher).is_some());
  }

  #[test]
  fn test_multiple_augment_rule() {
    let matcher = get_matcher(
      r"
rule:
  pattern: console.log($A)
  inside:
    stopBy: end
    pattern: function test() { $$$ }
  has:
    stopBy: end
    pattern: '123'
",
    )
    .expect("should parse");
    let grep = TypeScript::Tsx.ast_grep("function test() { console.log(1) }");
    assert!(grep.root().find(&matcher).is_none());
    let grep = TypeScript::Tsx.ast_grep("function test() { console.log(123) }");
    assert!(grep.root().find(&matcher).is_some());
  }

  #[test]
  fn test_rule_env() {
    let matcher = get_matcher(
      r"
rule:
  all:
    - pattern: console.log($A)
    - inside:
        stopBy: end
        pattern: function $B() {$$$}
",
    )
    .expect("should parse");
    let grep = TypeScript::Tsx.ast_grep("function test() { console.log(1) }");
    let node_match = grep.root().find(&matcher).expect("should found");
    let env = node_match.get_env();
    let a = env.get_match("A").expect("should exist").text();
    assert_eq!(a, "1");
    let b = env.get_match("B").expect("should exist").text();
    assert_eq!(b, "test");
  }

  #[test]
  fn test_utils_rule() {
    let matcher = get_matcher(
      r"
rule:
  matches: test-rule
utils:
  test-rule:
    pattern: some($A)
",
    )
    .expect("should parse");
    let grep = TypeScript::Tsx.ast_grep("some(123)");
    assert!(grep.root().find(&matcher).is_some());
    let grep = TypeScript::Tsx.ast_grep("some()");
    assert!(grep.root().find(&matcher).is_none());
  }

  #[test]
  fn test_local_util_metavar_does_affect_yaml_rule_matching() {
    let matcher = get_matcher(
      r"
rule:
  all:
    - pattern: $A
    - matches: local-rule
utils:
  local-rule:
    pattern: Some($A)
",
    )
    .expect("should parse");
    let grep = TypeScript::Tsx.ast_grep("Some(123)");
    assert!(grep.root().find(&matcher).is_none());
  }

  #[test]
  fn test_transform() {
    let matcher = get_matcher(
      r"
rule:
  pattern: console.log($A)
transform:
  B:
    substring:
      source: $A
      startChar: 1
      endChar: -1
",
    )
    .expect("should parse");
    let grep = TypeScript::Tsx.ast_grep("function test() { console.log(123) }");
    let node_match = grep.root().find(&matcher).expect("should found");
    let env = node_match.get_env();
    let a = env.get_match("A").expect("should exist").text();
    assert_eq!(a, "123");
    let b = env.get_transformed("B").expect("should exist");
    assert_eq!(b, b"2");
  }

  #[test]
  fn test_parameterized_global_rule_requires_all_args() {
    let ret = get_matcher_with_globals(
      r"
rule:
  matches:
    wrap: {}
",
      r"
- id: wrap
  arguments: [BODY]
  language: Tsx
  rule:
    matches: BODY
",
    );
    assert!(matches!(
      ret,
      Err(RuleCoreError::Rule(RuleSerializeError::InvalidUtils(
        crate::rule::ParameterizedUtilError::MissingUtilityArgument { callee, arg }
      ))) if callee == "wrap" && arg == "BODY"
    ));
  }

  #[test]
  fn test_parameterized_global_rule_rejects_unknown_args() {
    let ret = get_matcher_with_globals(
      r"
rule:
  matches:
    wrap:
      OTHER:
        kind: number
      BODY:
        kind: number
",
      r"
- id: wrap
  arguments: [BODY]
  language: Tsx
  rule:
    matches: BODY
",
    );
    assert!(matches!(
      ret,
      Err(RuleCoreError::Rule(RuleSerializeError::InvalidUtils(
        crate::rule::ParameterizedUtilError::UnknownUtilityArgument { callee, arg }
      ))) if callee == "wrap" && arg == "OTHER"
    ));
  }

  #[test]
  fn test_bare_parameterized_global_rule_without_args_is_rejected() {
    let ret = get_matcher_with_globals(
      r"
rule:
  matches: wrap
",
      r"
- id: wrap
  arguments: [BODY]
  language: Tsx
  rule:
    matches: BODY
",
    );
    assert!(matches!(
      ret,
      Err(RuleCoreError::Rule(RuleSerializeError::InvalidUtils(
        crate::rule::ParameterizedUtilError::MissingUtilityArguments(name)
      ))) if name == "wrap"
    ));
  }

  #[test]
  fn test_nth_child_stops_recursive_sibling_scans() {
    let grep = TypeScript::Tsx.ast_grep("[1, 2]");
    for utils in [
      "u: {nthChild: {position: 1, ofRule: {precedes: {matches: u}}}}",
      "u: {nthChild: {position: 1, ofRule: {matches: v}}}, v: {follows: {matches: u}}",
      "u: {precedes: {nthChild: {position: 1, ofRule: {matches: u}}}}",
    ] {
      let src = format!("rule: {{kind: number, matches: u}}\nutils: {{{utils}}}");
      let matcher = get_matcher(&src).unwrap();
      assert!(grep.root().find(matcher).is_none(), "{utils}");
    }
  }

  #[test]
  fn test_nth_child_allows_terminating_sibling_recursion() {
    let matcher = get_matcher(
      "
rule: {kind: number, nthChild: {position: 1, ofRule: {matches: u}}}
utils:
  u:
    any:
      - pattern: '3'
      - precedes: {matches: u}
",
    )
    .unwrap();
    let grep = TypeScript::Tsx.ast_grep("[1, 2, 3]");
    assert_eq!(grep.root().find(matcher).unwrap().text(), "1");
  }

  #[test]
  fn test_nth_child_recursion_can_scan_descendants() {
    let matcher = get_matcher(
      "
rule: {kind: array, matches: u}
utils:
  u:
    nthChild:
      position: 1
      ofRule:
        any:
          - kind: number
          - has: {matches: u}
",
    )
    .unwrap();
    let grep = TypeScript::Tsx.ast_grep("[[1]]");
    assert_eq!(grep.root().find(matcher).unwrap().text(), "[[1]]");
  }

  const WRAP_TEMPLATE: &str = "
- id: wrap
  arguments: [BODY]
  language: Tsx
  rule: {matches: BODY}
";

  #[test]
  fn test_nth_child_argument_distinguishes_local_references_from_calls() {
    let parse = |of_rule: &str| {
      get_matcher_with_globals(
        &format!(
          "
rule:
  kind: number
  matches:
    wrap:
      BODY:
        nthChild: {{position: 1, ofRule: {of_rule}}}
utils:
  wrap: {{kind: number}}
"
        ),
        WRAP_TEMPLATE,
      )
    };
    let matcher = parse("{matches: wrap}").unwrap();
    let grep = TypeScript::Tsx.ast_grep("[1, 2]");
    assert_eq!(grep.root().find(matcher).unwrap().text(), "1");

    let nested_call = parse("{matches: {wrap: {BODY: {kind: number}}}}");
    assert!(matches!(
      nested_call,
      Err(RuleCoreError::Rule(RuleSerializeError::MatchesReference(
        ReferentRuleError::CyclicRule(id)
      ))) if id == "wrap"
    ));
  }

  #[test]
  fn test_local_utility_can_call_same_named_global_template() {
    let matcher = get_matcher_with_globals(
      "
rule: {matches: wrap}
utils:
  wrap: {matches: {wrap: {BODY: {kind: number}}}}
",
      WRAP_TEMPLATE,
    )
    .unwrap();
    let grep = TypeScript::Tsx.ast_grep("1");
    assert!(grep.root().find(matcher).is_some());
  }

  #[test]
  fn test_parameterized_global_call_cycle_in_argument_rule() {
    let ret = get_matcher_with_globals(
      r"
rule:
  matches:
    RECUR:
      x:
        matches:
          RECUR:
            x:
              kind: number
",
      r"
- id: RECUR
  arguments: [x]
  language: Tsx
  rule:
    matches: x
",
    );
    assert!(matches!(
      ret,
      Err(RuleCoreError::Rule(RuleSerializeError::MatchesReference(
        ReferentRuleError::CyclicRule(rule)
      ))) if rule == "RECUR"
    ));
  }

  #[test]
  fn test_parameterized_global_call_cycle_in_argument_rule_with_param_reference() {
    let ret = get_matcher_with_globals(
      r"
rule:
  matches:
    RECUR:
      x:
        matches:
          RECUR:
            x:
              matches: x
",
      r"
- id: RECUR
  arguments: [x]
  language: Tsx
  rule:
    matches: x
",
    );
    assert!(matches!(
      ret,
      Err(RuleCoreError::Rule(RuleSerializeError::MatchesReference(
        ReferentRuleError::CyclicRule(rule)
      ))) if rule == "RECUR"
    ));
  }

  #[test]
  fn test_local_utils_in_parameterized_global_rule_can_match_param_rule() {
    let matcher = get_matcher_with_globals(
      r"
rule:
  matches:
    wrap:
      BODY:
        pattern: Some($INNER)
",
      r"
- id: wrap
  arguments: [BODY]
  language: Tsx
  rule:
    matches: helper
  utils:
    helper:
      matches: BODY
",
    )
    .expect("should parse");
    let grep = TypeScript::Tsx.ast_grep("Some(123)");
    assert!(grep.root().find(&matcher).is_some());
    let grep = TypeScript::Tsx.ast_grep("None");
    assert!(grep.root().find(&matcher).is_none());
  }

  const FORWARDING_UTILS: &str = r"
- id: outer
  arguments: [X]
  language: Tsx
  rule:
    matches:
      inner:
        Y:
          matches: X
- id: inner
  arguments: [Y]
  language: Tsx
  rule:
    matches: Y
";

  #[test]
  fn test_nested_parameterized_global_rule_can_use_outer_param_in_nested_call() {
    let matcher = get_matcher_with_globals(
      r"
rule:
  matches:
    outer:
      X:
        pattern: Some($INNER)
",
      FORWARDING_UTILS,
    )
    .expect("should parse");
    let grep = TypeScript::Tsx.ast_grep("Some(123)");
    assert!(grep.root().find(&matcher).is_some());
    let grep = TypeScript::Tsx.ast_grep("None");
    assert!(grep.root().find(&matcher).is_none());
  }

  const FORWARDING_RULE: &str = r"
rule:
  all:
    - matches:
        outer:
          X:
            pattern: f($A, $_)
    - pattern: f($_, $A)
";

  #[test]
  fn test_forwarded_param_exports_to_caller() {
    let matcher = get_matcher_with_globals(FORWARDING_RULE, FORWARDING_UTILS).unwrap();
    let grep = TypeScript::Tsx.ast_grep("f(1, 2)");
    assert!(grep.root().find(&matcher).is_none());
    let grep = TypeScript::Tsx.ast_grep("f(1, 1)");
    let found = grep.root().find(&matcher).unwrap();
    assert_eq!(found.get_env().get_match("A").unwrap().text(), "1");
  }

  #[test]
  fn test_failed_forwarding_discards_captures() {
    // The first branch captures A=1 before failing. The fallback must
    // leave A unbound so the caller can capture the second argument.
    for globals in [
      r"
- id: outer
  arguments: [X]
  language: Tsx
  rule:
    any:
      - matches:
          inner:
            Y:
              matches: X
      - kind: call_expression
- id: inner
  arguments: [Y]
  language: Tsx
  rule:
    all:
      - matches: Y
      - regex: '^g'
",
      r"
- id: outer
  arguments: [X]
  language: Tsx
  rule:
    matches:
      inner:
        Y:
          all:
            - matches: X
            - regex: '^g'
- id: inner
  arguments: [Y]
  language: Tsx
  rule:
    any:
      - matches: Y
      - kind: call_expression
",
    ] {
      let matcher = get_matcher_with_globals(FORWARDING_RULE, globals).unwrap();
      let grep = TypeScript::Tsx.ast_grep("f(1, 2)");
      let found = grep.root().find(&matcher).expect(globals);
      assert_eq!(found.get_env().get_match("A").unwrap().text(), "2");
    }
  }

  #[test]
  fn test_rule_with_constraints() {
    let mut constraints = HashMap::new();
    constraints.insert(
      "A".to_string(),
      Rule::Regex(RegexMatcher::try_new("a").unwrap()),
    );
    let rule =
      RuleCore::new(Rule::Pattern(Pattern::new("$A", TypeScript::Tsx))).with_matchers(constraints);
    let grep = TypeScript::Tsx.ast_grep("a");
    assert!(grep.root().find(&rule).is_some());
    let grep = TypeScript::Tsx.ast_grep("bbb");
    assert!(grep.root().find(&rule).is_none());
  }

  #[test]
  fn test_constraints_inheriting_env() {
    let env = DeserializeEnv::new(TypeScript::Tsx);
    let ser_rule: SerializableRuleCore =
      from_str("{rule: {pattern: $A = $B}, constraints: {A: {pattern: $B}} }")
        .expect("should deser");
    let matcher = ser_rule.get_matcher(env).expect("should parse");
    let grep = TypeScript::Tsx.ast_grep("a = a");
    assert!(grep.root().find(&matcher).is_some());
    let grep = TypeScript::Tsx.ast_grep("a = b");
    assert!(grep.root().find(&matcher).is_none());
  }

  #[test]
  fn test_constraints_writing_to_env() {
    let env = DeserializeEnv::new(TypeScript::Tsx);
    let ser_rule: SerializableRuleCore =
      from_str("{rule: {pattern: $A = $B}, constraints: {B: {pattern: $C + $D}} }")
        .expect("should deser");
    let matcher = ser_rule.get_matcher(env).expect("should parse");
    let grep = TypeScript::Tsx.ast_grep("a = a");
    assert!(grep.root().find(&matcher).is_none());
    let grep = TypeScript::Tsx.ast_grep("a = 1 + 2");
    let nm = grep.root().find(&matcher).expect("should match");
    let env = nm.get_env();
    let matched = env.get_match("C").expect("should match C").text();
    assert_eq!(matched, "1");
    let matched = env.get_match("D").expect("should match D").text();
    assert_eq!(matched, "2");
  }

  fn get_rewriters() -> (&'static str, Rewriter) {
    // NOTE: initialize a DeserializeEnv here is not 100% correct
    // it does not inherit global rules or local rules
    let env = DeserializeEnv::new(TypeScript::Tsx);
    let rewriter: SerializableRewriter =
      from_str("{id: xx, rule: {kind: number, pattern: $REWRITE}, fix: yjsnp}")
        .expect("should parse");
    let rewriter = rewriter
      .try_parse_rewriter(&Default::default(), &env)
      .expect("should work");
    ("re", rewriter)
  }

  #[test]
  fn test_rewriter_writing_to_env() {
    let (id, rewriter) = get_rewriters();
    let env = DeserializeEnv::new(TypeScript::Tsx);
    env.registration.insert_rewriter(id, rewriter);
    let ser_rule: SerializableRuleCore = from_str(
      r"
rule: {pattern: $A = $B}
transform:
  C:
    rewrite:
      source: $B
      rewriters: [re]",
    )
    .expect("should deser");
    let matcher = ser_rule.get_matcher(env).expect("should parse");
    let grep = TypeScript::Tsx.ast_grep("a = 1 + 2");
    let nm = grep.root().find(&matcher).expect("should match");
    let env = nm.get_env();
    let matched = env.get_match("B").expect("should match").text();
    assert_eq!(matched, "1 + 2");
    let matched = env.get_match("A").expect("should match").text();
    assert_eq!(matched, "a");
    let transformed = env.get_transformed("C").expect("should transform");
    assert_eq!(String::from_utf8_lossy(transformed), "yjsnp + yjsnp");
    assert!(env.get_match("REWRITE").is_none());

    let grep = TypeScript::Tsx.ast_grep("a = a");
    let nm = grep.root().find(&matcher).expect("should match");
    let env = nm.get_env();
    let matched = env.get_match("B").expect("should match").text();
    assert_eq!(matched, "a");
    let transformed = env.get_transformed("C").expect("should transform");
    assert_eq!(String::from_utf8_lossy(transformed), "a");
  }
}
