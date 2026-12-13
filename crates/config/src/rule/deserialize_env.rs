use super::parameterized_util::{validate_utility_arguments, validate_utility_id};
use super::referent_rule::{GlobalRules, ReferentRuleError, RuleRegistration};
use crate::check_var::CheckHint;
use crate::maybe::Maybe;
use crate::rule::{
  self, Rule, RuleSerializeError, SerializableMatches, SerializableNthChild, SerializableRule,
};
use crate::rule_core::{RuleCoreError, SerializableRuleCore};
use crate::transform::Trans;
use ast_grep_core::meta_var::MetaVariable;

use ast_grep_core::language::Language;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Serialize, Deserialize, Clone, JsonSchema)]
pub struct SerializableGlobalRule<L: Language> {
  #[serde(flatten)]
  pub core: SerializableRuleCore,
  /// Unique, descriptive identifier, e.g., no-unused-variable
  pub id: String,
  /// Optional parameter names for a parameterized global utility rule.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub arguments: Option<Vec<String>>,
  /// Specify the language to parse and the file extension to include in matching.
  pub language: L,
}

struct ParsedGlobalRule<L: Language> {
  lang: L,
  core: SerializableRuleCore,
  params: Vec<String>,
}

fn into_map<L: Language>(
  rules: Vec<SerializableGlobalRule<L>>,
) -> Result<HashMap<String, ParsedGlobalRule<L>>, RuleSerializeError> {
  let mut parsed = HashMap::new();
  for rule in rules {
    validate_utility_id(&rule.id)?;
    let params = rule.arguments.unwrap_or_default();
    validate_utility_arguments(&rule.id, &params)?;
    if parsed.contains_key(&rule.id) {
      return Err(RuleSerializeError::MatchesReference(
        ReferentRuleError::DuplicateRule(rule.id),
      ));
    }
    parsed.insert(
      rule.id,
      ParsedGlobalRule {
        lang: rule.language,
        core: rule.core,
        params,
      },
    );
  }
  Ok(parsed)
}

type OrderResult<T> = Result<T, String>;

/// A struct to store information to deserialize rules.
#[derive(Clone)]
pub struct DeserializeEnv<L: Language> {
  /// registration for global utility rules and local utility rules.
  pub(crate) registration: RuleRegistration,
  /// current rules' language
  pub(crate) lang: L,
}

trait DependentRule: Sized {
  fn visit_dependency<'a>(&'a self, sorter: &mut TopologicalSort<'a, Self>) -> OrderResult<()>;
}

impl DependentRule for SerializableRule {
  fn visit_dependency<'a>(&'a self, sorter: &mut TopologicalSort<'a, Self>) -> OrderResult<()> {
    visit_dependencies(self, sorter, DependencyScope::default())
  }
}

impl<L: Language> DependentRule for ParsedGlobalRule<L> {
  fn visit_dependency<'a>(&'a self, sorter: &mut TopologicalSort<'a, Self>) -> OrderResult<()> {
    let scope = DependencyScope {
      params: &self.params,
      locals: self.core.utils.as_ref(),
      in_of_rule: false,
    };
    visit_dependencies(&self.core.rule, sorter, scope)?;
    if let Some(constraints) = &self.core.constraints {
      for rule in constraints.values() {
        visit_dependencies(rule, sorter, scope)?;
      }
    }
    if let Some(utils) = &self.core.utils {
      for rule in utils.values() {
        visit_dependencies(rule, sorter, scope)?;
      }
    }
    Ok(())
  }
}

impl DependentRule for Trans<MetaVariable> {
  fn visit_dependency<'a>(&'a self, sorter: &mut TopologicalSort<'a, Self>) -> OrderResult<()> {
    let used_var = self.used_vars();
    sorter.visit(used_var)
  }
}

/// A struct to topological sort rules
/// it is used to report cyclic dependency errors in rules/transformation
struct TopologicalSort<'a, T: DependentRule> {
  maps: &'a HashMap<String, T>,
  order: Vec<&'a str>,
  // bool stands for if the rule has completed visit
  seen: HashMap<&'a str, bool>,
}

impl<'a, T: DependentRule> TopologicalSort<'a, T> {
  fn get_order(maps: &HashMap<String, T>) -> OrderResult<Vec<&str>> {
    let mut top_sort = TopologicalSort::new(maps);
    for key in maps.keys() {
      top_sort.visit(key)?;
    }
    Ok(top_sort.order)
  }

  fn new(maps: &'a HashMap<String, T>) -> Self {
    Self {
      maps,
      order: vec![],
      seen: HashMap::new(),
    }
  }

  fn visit(&mut self, key: &'a str) -> OrderResult<()> {
    if let Some(&completed) = self.seen.get(key) {
      // if the rule has been seen but not completed
      // it means we have a cyclic dependency and report an error here
      return if completed {
        Ok(())
      } else {
        Err(key.to_string())
      };
    }
    let Some(item) = self.maps.get(key) else {
      // key can be found elsewhere
      // e.g. if key is rule_id
      // if rule_id not found in global, it can be a local rule
      // if rule_id not found in local, it can be a global rule
      // TODO: add check here and return Err if rule not found
      return Ok(());
    };
    // mark the id as seen but not completed
    self.seen.insert(key, false);
    item.visit_dependency(self)?;
    // mark the id as seen and completed
    self.seen.insert(key, true);
    self.order.push(key);
    Ok(())
  }
}

#[derive(Clone, Copy, Default)]
struct DependencyScope<'a> {
  params: &'a [String],
  locals: Option<&'a HashMap<String, SerializableRule>>,
  in_of_rule: bool,
}

fn visit_dependencies<'a, T: DependentRule>(
  rule: &'a SerializableRule,
  sort: &mut TopologicalSort<'a, T>,
  scope: DependencyScope,
) -> OrderResult<()> {
  if let Maybe::Present(matches) = &rule.matches {
    match matches {
      SerializableMatches::Id(id) => {
        if !scope.params.contains(id) && !scope.locals.is_some_and(|utils| utils.contains_key(id)) {
          sort.visit(id)?;
        }
      }
      SerializableMatches::Call(call) => {
        for (callee, args) in call.iter() {
          sort.visit(callee)?;
          for arg in args.values() {
            visit_dependencies(arg, sort, scope)?;
          }
        }
      }
    }
  }
  if let Maybe::Present(all) = &rule.all {
    for sub in all {
      visit_dependencies(sub, sort, scope)?;
    }
  }
  if let Maybe::Present(any) = &rule.any {
    for sub in any {
      visit_dependencies(sub, sort, scope)?;
    }
  }
  if let Maybe::Present(not) = &rule.not {
    visit_dependencies(not, sort, scope)?;
  }
  if let Maybe::Present(SerializableNthChild::Complex {
    of_rule: Some(of_rule),
    ..
  }) = &rule.nth_child
  {
    visit_dependencies(
      of_rule,
      sort,
      DependencyScope {
        in_of_rule: true,
        ..scope
      },
    )?;
  }
  // ofRule rescans siblings, so moving to a sibling no longer guarantees progress.
  if scope.in_of_rule {
    for relation in [&rule.precedes, &rule.follows] {
      if let Maybe::Present(rel) = relation {
        visit_dependencies(&rel.rule, sort, scope)?;
        if let super::stop_by::SerializableStopBy::Rule(stop) = &rel.stop_by {
          visit_dependencies(stop, sort, scope)?;
        }
      }
    }
  }
  Ok(())
}

impl<L: Language> DeserializeEnv<L> {
  pub fn new(lang: L) -> Self {
    Self {
      registration: Default::default(),
      lang,
    }
  }

  pub(crate) fn from_registration(lang: L, registration: RuleRegistration) -> Self {
    Self { registration, lang }
  }

  /// register utils rule in the DeserializeEnv for later usage.
  /// N.B. This function will manage the util registration order
  /// by their dependency. `potential_kinds` need ordered insertion.
  pub fn with_utils(
    self,
    utils: &HashMap<String, SerializableRule>,
  ) -> Result<Self, RuleSerializeError> {
    validate_local_utils(utils)?;
    let order = TopologicalSort::get_order(utils)
      .map_err(ReferentRuleError::CyclicRule)
      .map_err(RuleSerializeError::MatchesReference)?;
    for id in order {
      let util = utils.get(id).expect("must exist");
      let rule = self.deserialize_rule(util.clone())?;
      self.registration.insert_local(id, rule)?;
    }
    Ok(self)
  }

  /// register global utils rule discovered in the config.
  pub fn parse_global_utils(
    utils: Vec<SerializableGlobalRule<L>>,
  ) -> Result<GlobalRules, RuleCoreError> {
    let registration = GlobalRules::default();
    let utils = into_map(utils)?;
    let order = TopologicalSort::get_order(&utils)
      .map_err(ReferentRuleError::CyclicRule)
      .map_err(RuleSerializeError::from)?;
    for id in order {
      let parsed = utils.get(id).expect("must exist");
      let has_params = !parsed.params.is_empty();
      let params = has_params.then(|| parsed.params.iter().cloned().collect());
      let env_registration = RuleRegistration::from_globals(&registration, params);
      let env = DeserializeEnv::from_registration(parsed.lang.clone(), env_registration);
      let matcher = parsed.core.get_matcher_with_hint(env, CheckHint::Global)?;
      // SAFETY: this fresh registry is initialized serially in dependency order.
      // Deserialization has finished accessing its maps, and neither the registry
      // nor the rules referencing it are exposed to other threads before return.
      unsafe { registration.insert(id, matcher, has_params.then(|| parsed.params.clone())) }
        .map_err(RuleSerializeError::MatchesReference)?;
    }
    Ok(registration)
  }

  pub fn deserialize_rule(&self, serialized: SerializableRule) -> Result<Rule, RuleSerializeError> {
    rule::deserialize_rule(serialized, self)
  }

  pub(crate) fn get_transform_order<'a>(
    &self,
    trans: &'a HashMap<String, Trans<MetaVariable>>,
  ) -> Result<Vec<&'a str>, String> {
    TopologicalSort::get_order(trans)
  }

  pub fn with_globals(self, globals: &GlobalRules) -> Self {
    Self {
      registration: RuleRegistration::from_globals(globals, None),
      lang: self.lang,
    }
  }
}

fn validate_local_utils(
  utils: &HashMap<String, SerializableRule>,
) -> Result<(), RuleSerializeError> {
  for raw_id in utils.keys() {
    // Local utils currently only support plain ids. If signature-style local
    // declarations come back in the future, this is the choke point to relax.
    validate_utility_id(raw_id)?;
  }
  Ok(())
}

#[cfg(test)]
mod test {
  use super::*;
  use crate::test::TypeScript;
  use crate::{Rule, from_str};
  use ast_grep_core::Matcher;
  use ast_grep_core::tree_sitter::LanguageExt;

  type Result<T> = std::result::Result<T, RuleSerializeError>;

  fn get_dependent_utils() -> Result<(Rule, DeserializeEnv<TypeScript>)> {
    let utils = from_str(
      "
accessor-name:
  matches: member-name
  regex: whatever
member-name:
  kind: identifier
",
    )
    .expect("failed to parse utils");
    let env = DeserializeEnv::new(TypeScript::Tsx).with_utils(&utils)?;
    assert_eq!(utils.keys().count(), 2);
    let rule = from_str("matches: accessor-name").unwrap();
    Ok((
      env.deserialize_rule(rule).unwrap(),
      env, // env is required for weak ref
    ))
  }

  #[test]
  fn test_local_util_matches() -> Result<()> {
    let (rule, _env) = get_dependent_utils()?;
    let grep = TypeScript::Tsx.ast_grep("whatever");
    assert!(grep.root().find(rule).is_some());
    Ok(())
  }

  #[test]
  fn test_local_util_kinds() -> Result<()> {
    // run multiple times to avoid accidental working order due to HashMap randomness
    for _ in 0..10 {
      let (rule, _env) = get_dependent_utils()?;
      assert!(rule.potential_kinds().is_some());
    }
    Ok(())
  }

  #[test]
  fn test_using_global_rule_in_local() -> Result<()> {
    let utils = from_str(
      "
local-rule:
  matches: global-rule
",
    )
    .expect("failed to parse utils");
    // should not panic
    DeserializeEnv::new(TypeScript::Tsx).with_utils(&utils)?;
    Ok(())
  }

  #[test]
  fn test_using_cyclic_local() -> Result<()> {
    let utils = from_str(
      "
local-rule:
  matches: local-rule
",
    )
    .expect("failed to parse utils");
    let ret = DeserializeEnv::new(TypeScript::Tsx).with_utils(&utils);
    assert!(ret.is_err());
    Ok(())
  }

  #[test]
  fn test_using_transitive_cycle() -> Result<()> {
    let utils = from_str(
      "
local-rule-a:
  matches: local-rule-b
local-rule-b:
  all:
    - matches: local-rule-c
local-rule-c:
  any:
    - matches: local-rule-a
",
    )
    .expect("failed to parse utils");
    let ret = DeserializeEnv::new(TypeScript::Tsx).with_utils(&utils);
    assert!(ret.is_err());
    Ok(())
  }

  #[test]
  fn test_cyclic_not() -> Result<()> {
    let utils = from_str(
      "
local-rule-a:
  not: {matches: local-rule-b}
local-rule-b:
  matches: local-rule-a",
    )
    .expect("failed to parse utils");
    let ret = DeserializeEnv::new(TypeScript::Tsx).with_utils(&utils);
    assert!(matches!(
      ret,
      Err(RuleSerializeError::MatchesReference(
        ReferentRuleError::CyclicRule(_)
      ))
    ));
    Ok(())
  }

  #[test]
  fn test_cyclic_nth_child_of_rule() {
    let utils = from_str(
      "
local-rule-a:
  nthChild: {position: 1, ofRule: {matches: local-rule-b}}
local-rule-b:
  matches: local-rule-a",
    )
    .expect("failed to parse utils");
    let ret = DeserializeEnv::new(TypeScript::Tsx).with_utils(&utils);
    assert!(matches!(
      ret,
      Err(RuleSerializeError::MatchesReference(
        ReferentRuleError::CyclicRule(_)
      ))
    ));
  }

  #[test]
  fn test_global_cyclic_nth_child_of_rule() {
    let globals: Vec<SerializableGlobalRule<TypeScript>> = from_str(
      r"
- id: self-ref
  language: Tsx
  rule:
    kind: number
    nthChild: {position: 1, ofRule: {matches: self-ref}}
",
    )
    .expect("failed to parse globals");
    let ret = DeserializeEnv::parse_global_utils(globals);
    assert!(matches!(
      ret,
      Err(RuleCoreError::Rule(RuleSerializeError::MatchesReference(
        ReferentRuleError::CyclicRule(_)
      )))
    ));
  }

  #[test]
  fn test_nth_child_sibling_cycles() {
    for relation in ["precedes", "follows"] {
      let env = DeserializeEnv::new(TypeScript::Tsx);
      for body in ["matches: u", "kind: number, stopBy: {matches: u}"] {
        let yaml = format!(
          "nthChild:
  position: 1
  ofRule:
    {relation}: {{{body}}}"
        );
        let rule: SerializableRule = from_str(&yaml).unwrap();
        let utils = HashMap::from([("u".to_string(), rule.clone())]);
        assert_eq!(TopologicalSort::get_order(&utils), Err("u".into()));
        assert!(env.deserialize_rule(rule).unwrap().check_cyclic("u"));
      }

      let ordinary = from_str(&format!("u: {{{relation}: {{matches: u}}}}")).unwrap();
      env
        .with_utils(&ordinary)
        .expect("sibling traversal makes progress");
    }
  }

  #[test]
  fn test_global_nth_child_local_shadowing() {
    let parse = |reference: &str, local: &str| {
      let yaml = format!(
        "
- id: A
  language: Tsx
  rule:
    nthChild: {{position: 1, ofRule: {{matches: {reference}}}}}
  utils:
    {local}: {{kind: number}}
- id: B
  language: Tsx
  rule: {{matches: A}}"
      );
      DeserializeEnv::<TypeScript>::parse_global_utils(from_str(&yaml).unwrap())
    };
    parse("B", "B").expect("local B shadows global B");
    parse("A", "A").expect("local A shadows its enclosing global");
    assert!(matches!(
      parse("B", "C"),
      Err(RuleCoreError::Rule(RuleSerializeError::MatchesReference(
        ReferentRuleError::CyclicRule(_)
      )))
    ));
  }

  #[test]
  fn test_local_utils_reject_reserved_id_chars() {
    let utils = from_str(
      r"
wrap(BODY):
  kind: number
",
    )
    .expect("failed to parse utils");
    let ret = DeserializeEnv::new(TypeScript::Tsx).with_utils(&utils);
    assert!(matches!(
      ret,
      Err(RuleSerializeError::InvalidUtils(
        rule::ParameterizedUtilError::InvalidUtilityId(signature)
      )) if signature == "wrap(BODY)"
    ));
  }

  #[test]
  fn test_invalid_global_utility_id() {
    let globals: Vec<SerializableGlobalRule<TypeScript>> = from_str(
      r"
- id: wrap()
  language: Tsx
  rule:
    kind: number
",
    )
    .expect("failed to parse globals");
    let ret = DeserializeEnv::parse_global_utils(globals);
    assert!(matches!(
      ret,
      Err(RuleCoreError::Rule(RuleSerializeError::InvalidUtils(
        rule::ParameterizedUtilError::InvalidUtilityId(signature)
      ))) if signature == "wrap()"
    ));
  }
}
