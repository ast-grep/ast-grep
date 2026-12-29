//! Combined outline extraction.
//!
//! Items and members share a cursor unless a rule specifies a separate scope. At file scope,
//! active item rules take priority. Filtered rules still identify scope boundaries
//! so nested declarations do not appear as top-level items. A declaration can
//! wrap a different symbol directly, such as a C variable declaring a struct.
//!
//! Item rules are indexed by node kind. Member rules are grouped by parent
//! item rule id, then indexed by child node kind within each group.

use ast_grep_config::{GlobalRules, Rule, RuleConfig};
use ast_grep_core::{
  Language, Matcher, Node, NodeMatch,
  tree_sitter::{
    LanguageExt, StrDoc,
    traversal::{Prune, PruneSubtree},
  },
};
use std::collections::HashMap;

use crate::extractor::{
  ItemExtractor, MemberExtractor, OutlineRuleError, SerializableOutlineRule, compile_nested_items,
};
use crate::model::{OutlineItem, OutlineMember, SymbolType};
use crate::options::OutlineExtractorOptions;

const POTENTIAL_KINDS_INVARIANT: &str =
  "compiled outline rules must have potential kinds because RuleConfig rejects unconstrained rules";

/// Runtime outline extractors organized for a shared item traversal.
pub struct CombinedExtractors<L: Language> {
  /// Top-level item extractors matched during the file-wide AST traversal.
  item_extractors: Vec<ItemExtractor<L>>,
  /// Dense node-kind index into `item_extractors`; shared across the whole file.
  item_kind_index: Vec<Vec<usize>>,
  /// Filtered items still delimit scopes, but need no templates or member extraction.
  scopes: Vec<(SymbolType, RuleConfig<L>, Option<Rule>)>,
  scope_kind_index: Vec<Vec<usize>>,
  /// Member extractors parsed once and referenced by parent-scoped groups below.
  member_extractors: Vec<MemberExtractor<L>>,
  /// Parent item extractor id to member extractors that may run inside it.
  member_index_by_parent: HashMap<String, MemberExtractorIndex>,
  /// Runtime filters and detail level requested by the caller.
  options: OutlineExtractorOptions,
}

struct ScopedMemberExtractors<'a, L: Language> {
  /// Shared member extractor storage owned by `CombinedExtractors`.
  extractors: &'a [MemberExtractor<L>],
  /// Parent-scoped index that selects members relevant to one matched item rule.
  index: &'a MemberExtractorIndex,
}

#[derive(Default)]
struct MemberExtractorIndex {
  /// Sparse node-kind index into `member_extractors` for scoped member traversal.
  kind_mapping: HashMap<u16, Vec<usize>>,
}

impl<L: Language> CombinedExtractors<L> {
  pub fn try_from(
    extractors: Vec<SerializableOutlineRule<L>>,
    globals: &GlobalRules,
  ) -> Result<Self, OutlineRuleError> {
    Self::try_from_rules(extractors, OutlineExtractorOptions::default(), globals)
  }

  pub fn try_from_rules(
    extractors: Vec<SerializableOutlineRule<L>>,
    options: OutlineExtractorOptions,
    globals: &GlobalRules,
  ) -> Result<Self, OutlineRuleError> {
    validate_parent_rule_ids(&extractors)?;
    let mut item_extractors = Vec::with_capacity(extractors.len());
    let mut scopes = Vec::new();
    let mut member_extractors = Vec::with_capacity(extractors.len());
    // NB: if member option is None, we won't pass any member extractors
    // so this is safe to fallback to default as we won't use it
    let member_options = options.members.clone().unwrap_or_default();
    for extractor in extractors {
      if !options.retain_rule(&extractor) {
        if let SerializableOutlineRule::Item(item) = extractor {
          let kind = item.common.symbol_type;
          let rule = RuleConfig::try_from(item.common.into_rule_config(), globals)?;
          let nested = compile_nested_items(&rule, item.nested_items)?;
          scopes.push((kind, rule, nested));
        }
        continue;
      }
      match extractor {
        SerializableOutlineRule::Item(item) => {
          item_extractors.push(ItemExtractor::try_from(item, globals, options.detail)?);
        }
        SerializableOutlineRule::Member(member) => {
          member_extractors.push(MemberExtractor::try_from(
            member,
            globals,
            member_options.detail,
          )?);
        }
      }
    }
    Ok(Self {
      item_kind_index: item_kind_index(item_extractors.iter().map(|item| &item.common.rule)),
      scope_kind_index: item_kind_index(scopes.iter().map(|(_, rule, _)| rule)),
      member_index_by_parent: member_index_by_parent(&member_extractors),
      item_extractors,
      scopes,
      member_extractors,
      options,
    })
  }

  fn member_scope_for(&self, parent_id: &str) -> Option<ScopedMemberExtractors<'_, L>> {
    self
      .member_index_by_parent
      .get(parent_id)
      .map(|index| ScopedMemberExtractors {
        extractors: &self.member_extractors,
        index,
      })
  }

  fn item_extractors_for_kind(&self, kind: u16) -> impl Iterator<Item = &ItemExtractor<L>> {
    self
      .item_kind_index
      .get(kind as usize)
      .map(Vec::as_slice)
      .unwrap_or(&[])
      .iter()
      .map(|&idx| &self.item_extractors[idx])
  }

  fn matching_scopes<'a, 'tree>(
    &'a self,
    node: &Node<'tree, StrDoc<L>>,
  ) -> impl Iterator<Item = (SymbolType, Option<&'a Rule>)>
  where
    L: LanguageExt,
  {
    self
      .scope_kind_index
      .get(node.kind_id() as usize)
      .into_iter()
      .flatten()
      .filter_map(|&idx| {
        let (symbol, rule, nested) = &self.scopes[idx];
        node
          .matches(&rule.matcher)
          .then_some((*symbol, nested.as_ref()))
      })
  }

  pub fn extract<'a, 'tree>(
    &'a self,
    root: Node<'tree, StrDoc<L>>,
  ) -> impl Iterator<Item = OutlineItem<'tree>> + use<'a, 'tree, L>
  where
    L: LanguageExt,
  {
    OutlineItemIter {
      combined: self,
      traversal: Prune::new(&root),
      nested_scopes: Vec::new(),
      filtered_parent: None,
      hidden_types: Vec::new(),
    }
  }

  fn match_item<'tree>(
    &self,
    node: &Node<'tree, StrDoc<L>>,
    hidden_types: &[SymbolType],
  ) -> Option<(&ItemExtractor<L>, NodeMatch<'tree, StrDoc<L>>)>
  where
    L: LanguageExt,
  {
    for extractor in self.item_extractors_for_kind(node.kind_id()) {
      if hidden_types.contains(&extractor.common.symbol_type) {
        continue;
      }
      if let Some(matched) = extractor.match_node(node) {
        return Some((extractor, matched));
      }
    }
    None
  }
}

impl<'a, L: Language> ScopedMemberExtractors<'a, L> {
  fn extractors_for_kind(&self, kind: u16) -> impl Iterator<Item = &MemberExtractor<L>> {
    self
      .index
      .kind_mapping
      .get(&kind)
      .map(Vec::as_slice)
      .unwrap_or(&[])
      .iter()
      .map(|&idx| &self.extractors[idx])
  }

  fn extract_member<'tree>(&self, node: &Node<'tree, StrDoc<L>>) -> Option<OutlineMember<'tree>>
  where
    L: LanguageExt,
  {
    for extractor in self.extractors_for_kind(node.kind_id()) {
      if let Some(matched) = extractor.match_node(node) {
        return Some(extractor.extract(&matched));
      }
    }
    None
  }
}

struct OutlineItemIter<'a, 'tree, L: LanguageExt> {
  combined: &'a CombinedExtractors<L>,
  traversal: Prune<'tree, L>,
  nested_scopes: Vec<(PruneSubtree<'tree>, &'a Rule)>,
  filtered_parent: Option<PruneSubtree<'tree>>,
  hidden_types: Vec<SymbolType>,
}

impl<'a, 'tree, L: LanguageExt> Iterator for OutlineItemIter<'a, 'tree, L> {
  type Item = OutlineItem<'tree>;

  fn next(&mut self) -> Option<Self::Item> {
    loop {
      let node = self.traversal.current_node()?;
      if let Some(item) = self.visit_current_node(node) {
        return Some(item);
      }
    }
  }
}

impl<'a, 'tree, L: LanguageExt> OutlineItemIter<'a, 'tree, L> {
  fn visit_current_node(&mut self, node: Node<'tree, StrDoc<L>>) -> Option<OutlineItem<'tree>> {
    let combined = self.combined;
    let item_subtree = self.traversal.current_subtree();
    if self
      .filtered_parent
      .is_some_and(|parent| self.traversal.has_left_subtree(parent))
    {
      self.filtered_parent = None;
      self.hidden_types.clear();
    }
    while self
      .nested_scopes
      .last()
      .is_some_and(|(parent, _)| self.traversal.has_left_subtree(*parent))
    {
      self.nested_scopes.pop();
    }
    if let Some(&(_, nested)) = self.nested_scopes.last()
      && !node.matches(nested)
    {
      self.traversal.descend();
      return None;
    }
    let Some((extractor, node_match)) = combined.match_item(&node, &self.hidden_types) else {
      if !self.nested_scopes.is_empty() {
        self.traversal.descend();
        return None;
      }
      if self.filtered_parent.is_some() {
        self.traversal.skip_subtree();
        return None;
      }
      // A filtered declaration can wrap another top-level item (e.g. a C struct).
      // By default only direct children are eligible. An explicit nested rule can look deeper.
      for (symbol, nested) in combined.matching_scopes(&node) {
        self.hidden_types.push(symbol);
        if let Some(rule) = nested {
          self.nested_scopes.push((item_subtree, rule));
        }
      }
      if !self.hidden_types.is_empty() {
        self.filtered_parent = Some(item_subtree);
      }
      self.traversal.descend();
      return None;
    };
    let members = self.collect_members(extractor, node, item_subtree);
    let item = extractor.extract(&node_match, members);
    combined.options.keep_item(&item).then_some(item)
  }

  fn collect_members(
    &mut self,
    extractor: &'a ItemExtractor<L>,
    node: Node<'tree, StrDoc<L>>,
    item_subtree: PruneSubtree<'tree>,
  ) -> Vec<OutlineMember<'tree>> {
    let id = &extractor.common.rule.id;
    if let Some(nested) = &extractor.nested_items {
      // Member extraction prunes whole fields. Keep the item cursor independent
      // so a declaration inside a field can still become an item.
      self.nested_scopes.push((item_subtree, nested));
      self.traversal.descend();
    } else if extractor.member_field.is_some() {
      self.traversal.skip_subtree();
    } else {
      return self
        .combined
        .collect_members_for_item(&mut self.traversal, id);
    }
    let root = match &extractor.member_field {
      Some(field) => node.field(field),
      None => Some(node),
    };
    let Some(root) = root else { return vec![] };
    self
      .combined
      .collect_members_for_item(&mut Prune::new(&root), id)
  }
}

impl<L: LanguageExt> CombinedExtractors<L> {
  fn collect_members_for_item<'tree>(
    &self,
    traversal: &mut Prune<'tree, L>,
    item_rule_id: &str,
  ) -> Vec<OutlineMember<'tree>> {
    let Some(member_extractors) = self.member_scope_for(item_rule_id) else {
      traversal.skip_subtree();
      return vec![];
    };
    let item_subtree = traversal.current_subtree();
    traversal.descend();
    collect_scoped_members(traversal, member_extractors, &self.options, item_subtree)
  }
}

fn validate_parent_rule_ids<L>(
  extractors: &[SerializableOutlineRule<L>],
) -> Result<(), OutlineRuleError> {
  let mut rule_roles = HashMap::new();
  for extractor in extractors {
    rule_roles.insert(
      extractor.common().id.as_str(),
      matches!(extractor, SerializableOutlineRule::Item(_)),
    );
  }
  for extractor in extractors {
    let SerializableOutlineRule::Member(member) = extractor else {
      continue;
    };
    for parent_id in &member.parent_rule_ids {
      match rule_roles.get(parent_id.as_str()) {
        Some(true) => {}
        Some(false) => {
          return Err(OutlineRuleError::InvalidParentRuleRole {
            rule_id: member.common.id.clone(),
            parent_id: parent_id.clone(),
          });
        }
        None => {
          return Err(OutlineRuleError::UnknownParentRuleId {
            rule_id: member.common.id.clone(),
            parent_id: parent_id.clone(),
          });
        }
      }
    }
  }
  Ok(())
}

fn collect_scoped_members<'a, 'tree, L: LanguageExt>(
  traversal: &mut Prune<'tree, L>,
  member_extractors: ScopedMemberExtractors<'a, L>,
  options: &OutlineExtractorOptions,
  item_subtree: PruneSubtree<'tree>,
) -> Vec<OutlineMember<'tree>> {
  let mut members = vec![];
  while let Some(node) = traversal.current_node() {
    if traversal.has_left_subtree(item_subtree) {
      break;
    }
    if let Some(member) = member_extractors.extract_member(&node) {
      if options.keep_member(&member) {
        members.push(member);
      }
      traversal.skip_subtree();
    } else {
      traversal.descend();
    }
  }
  members
}

fn push_kind_mapping(mapping: &mut Vec<Vec<usize>>, kind: usize, idx: usize) {
  while mapping.len() <= kind {
    mapping.push(vec![]);
  }
  mapping[kind].push(idx);
}

fn item_kind_index<'a, L: Language + 'a>(
  rules: impl Iterator<Item = &'a RuleConfig<L>>,
) -> Vec<Vec<usize>> {
  let mut mapping = Vec::new();
  for (idx, rule) in rules.enumerate() {
    let kinds = rule
      .matcher
      .potential_kinds()
      .expect(POTENTIAL_KINDS_INVARIANT);
    for kind in &kinds {
      push_kind_mapping(&mut mapping, kind, idx);
    }
  }
  mapping
}

fn member_index_by_parent<L: Language>(
  member_extractors: &[MemberExtractor<L>],
) -> HashMap<String, MemberExtractorIndex> {
  let mut mapping: HashMap<String, MemberExtractorIndex> = HashMap::new();
  for (idx, extractor) in member_extractors.iter().enumerate() {
    for parent_id in &extractor.parent_rule_ids {
      let index = mapping.entry(parent_id.clone()).or_default();
      let kinds = extractor
        .common
        .rule
        .matcher
        .potential_kinds()
        .expect(POTENTIAL_KINDS_INVARIANT);
      for kind in &kinds {
        index.kind_mapping.entry(kind as u16).or_default().push(idx);
      }
    }
  }
  mapping
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::extractor::parse_outline_rules;
  use crate::options::{OutlineEntryDetail, OutlineExtractorOptions, OutlineFlagFilter};
  use ast_grep_core::tree_sitter::LanguageExt;
  use ast_grep_language::SupportLang;

  #[test]
  fn combines_extractors_by_item_kind_and_parent_id() {
    let extractors = parse_outline_rules::<SupportLang>(
      r#"
id: ts-function
language: TypeScript
role: item
symbolType: function
rule:
  pattern: function $NAME() { $$$BODY }
name: $NAME
---
id: ts-member
language: TypeScript
role: member
parentRuleIds: [ts-function]
symbolType: field
rule:
  kind: identifier
name: member
---
id: ts-other-member
language: TypeScript
role: member
parentRuleIds: [ts-function]
symbolType: field
rule:
  kind: property_signature
name: other
"#,
    )
    .expect("extractors should deserialize");

    let combined = CombinedExtractors::try_from(extractors, &Default::default())
      .expect("extractors should parse");
    let function_kind = SupportLang::TypeScript.kind_to_id("function_declaration");
    let item_extractors = combined
      .item_extractors_for_kind(function_kind)
      .collect::<Vec<_>>();
    let member_extractors = combined
      .member_scope_for("ts-function")
      .expect("member extractors should exist");
    let identifier_kind = SupportLang::TypeScript.kind_to_id("identifier");
    let identifier_members = member_extractors
      .extractors_for_kind(identifier_kind)
      .collect::<Vec<_>>();

    assert!(combined.member_scope_for("missing").is_none());
    assert_eq!(item_extractors.len(), 1);
    assert_eq!(item_extractors[0].common.rule.id, "ts-function");
    assert_eq!(identifier_members.len(), 1);
    assert_eq!(identifier_members[0].common.rule.id, "ts-member");
  }

  #[test]
  fn rejects_unknown_member_parent_rule_id() {
    let extractors = parse_outline_rules::<SupportLang>(
      r#"
id: ts-member
language: TypeScript
role: member
parentRuleIds: [missing-parent]
symbolType: method
rule:
  kind: method_definition
name: member
"#,
    )
    .expect("extractors should deserialize");

    let Err(err) = CombinedExtractors::try_from(extractors, &Default::default()) else {
      panic!("unknown parent id should be rejected");
    };

    assert!(matches!(err, OutlineRuleError::UnknownParentRuleId { .. }));
    assert_eq!(
      err.to_string(),
      "Member rule `ts-member` references unknown parent rule `missing-parent`"
    );
  }

  #[test]
  fn rejects_member_parent_rule_id_that_points_to_member_rule() {
    let extractors = parse_outline_rules::<SupportLang>(
      r#"
id: ts-parent-member
language: TypeScript
role: member
parentRuleIds: [ts-class]
symbolType: method
rule:
  kind: method_definition
name: parent
---
id: ts-member
language: TypeScript
role: member
parentRuleIds: [ts-parent-member]
symbolType: method
rule:
  kind: method_definition
name: child
---
id: ts-class
language: TypeScript
role: item
symbolType: class
rule:
  pattern: class $NAME { $$$BODY }
name: $NAME
"#,
    )
    .expect("extractors should deserialize");

    let Err(err) = CombinedExtractors::try_from(extractors, &Default::default()) else {
      panic!("member parent ids should only reference item rules");
    };

    assert!(matches!(
      err,
      OutlineRuleError::InvalidParentRuleRole { .. }
    ));
    assert_eq!(
      err.to_string(),
      "Member rule `ts-member` cannot use member rule `ts-parent-member` as a parent"
    );
  }

  #[test]
  fn extracts_items_without_visiting_matched_item_descendants() {
    let extractors = parse_outline_rules::<SupportLang>(
      r#"
id: ts-function
language: TypeScript
role: item
symbolType: function
rule:
  pattern: function $NAME() { $$$BODY }
name: $NAME
"#,
    )
    .expect("extractors should deserialize");
    let combined = CombinedExtractors::try_from(extractors, &Default::default())
      .expect("extractors should parse");
    let grep = SupportLang::TypeScript.ast_grep(
      r#"
function outer() {
  function inner() {}
}
function after() {}
"#,
    );

    let items = combined.extract(grep.root()).collect::<Vec<_>>();
    let names = items
      .iter()
      .map(|item| item.entry.name.as_ref())
      .collect::<Vec<_>>();

    assert_eq!(names, vec!["outer", "after"]);
  }

  #[test]
  fn extracts_members_only_from_matched_parent_items() {
    let extractors = parse_outline_rules::<SupportLang>(
      r#"
id: ts-class
language: TypeScript
role: item
symbolType: class
rule:
  pattern: class $NAME { $$$BODY }
name: $NAME
signature: class $NAME
---
id: ts-method
language: TypeScript
role: member
parentRuleIds: [ts-class]
symbolType: method
rule:
  pattern:
    context: class A { $NAME() { $$$BODY } }
    selector: method_definition
name: $NAME
signature: $NAME()
"#,
    )
    .expect("extractors should deserialize");
    let combined = CombinedExtractors::try_from(extractors, &Default::default())
      .expect("extractors should parse");
    let grep = SupportLang::TypeScript.ast_grep(
      r#"
class Box {
  parse() {
    function local() {}
  }
}
function standalone() {}
"#,
    );

    let items = combined.extract(grep.root()).collect::<Vec<_>>();

    assert_eq!(items.len(), 1);
    assert_eq!(items[0].entry.name, "Box");
    assert_eq!(items[0].members.len(), 1);
    assert_eq!(items[0].members[0].entry.name, "parse");
    assert_eq!(items[0].members[0].entry.signature, "parse()");
  }

  #[test]
  fn resumes_item_matching_after_member_scope() {
    let extractors = parse_outline_rules::<SupportLang>(
      r#"
id: ts-class
language: TypeScript
role: item
symbolType: class
rule:
  pattern: class $NAME { $$$BODY }
name: $NAME
---
id: ts-function
language: TypeScript
role: item
symbolType: function
rule:
  pattern: function $NAME() { $$$BODY }
name: $NAME
---
id: ts-method
language: TypeScript
role: member
parentRuleIds: [ts-class]
symbolType: method
rule:
  pattern:
    context: class A { $NAME() { $$$BODY } }
    selector: method_definition
name: $NAME
"#,
    )
    .expect("extractors should deserialize");
    let combined = CombinedExtractors::try_from(extractors, &Default::default())
      .expect("extractors should parse");
    let grep = SupportLang::TypeScript.ast_grep(
      r#"
class Box {
  parse() {}
}
function after() {}
"#,
    );

    let items = combined.extract(grep.root()).collect::<Vec<_>>();

    let names = items
      .iter()
      .map(|item| item.entry.name.as_ref())
      .collect::<Vec<_>>();
    assert_eq!(names, vec!["Box", "after"]);
    assert_eq!(items[0].members.len(), 1);
    assert_eq!(items[0].members[0].entry.name, "parse");
    assert!(items[1].members.is_empty());
  }

  #[test]
  fn compile_options_disable_members_and_name_only_signatures() {
    let extractors = parse_outline_rules::<SupportLang>(
      r#"
id: ts-class
language: TypeScript
role: item
symbolType: class
rule:
  pattern: class $NAME { $$$BODY }
name: $NAME
signature: class $NAME
---
id: ts-method
language: TypeScript
role: member
parentRuleIds: [ts-class]
symbolType: method
rule:
  pattern:
    context: class A { $NAME() { $$$BODY } }
    selector: method_definition
name: $NAME
signature: $NAME()
"#,
    )
    .expect("extractors should deserialize");
    let options = OutlineExtractorOptions {
      members: None,
      detail: OutlineEntryDetail::Name,
      ..Default::default()
    };
    let combined = CombinedExtractors::try_from_rules(extractors, options, &Default::default())
      .expect("extractors should parse");
    let grep = SupportLang::TypeScript.ast_grep("class Box { parse() {} }");

    let items = combined.extract(grep.root()).collect::<Vec<_>>();

    assert!(combined.member_extractors.is_empty());
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].entry.name, "Box");
    assert!(items[0].entry.signature.is_empty());
    assert!(items[0].members.is_empty());
  }

  #[test]
  fn active_extractor_takes_precedence_over_filtered_rule() {
    let extractors = parse_outline_rules::<SupportLang>(
      r#"
id: ts-pruned-function
language: TypeScript
role: item
symbolType: function
rule:
  pattern: function $NAME() {}
name: $NAME
---
id: ts-retained-function
language: TypeScript
role: item
symbolType: method
rule:
  pattern: function $NAME() {}
name: $NAME
"#,
    )
    .expect("extractors should deserialize");
    let options = OutlineExtractorOptions {
      symbol_types: Some(vec![SymbolType::Method]),
      ..Default::default()
    };
    let combined = CombinedExtractors::try_from_rules(extractors, options, &Default::default())
      .expect("extractors should parse");
    let grep = SupportLang::TypeScript.ast_grep("function kept() {}");

    let items = combined.extract(grep.root()).collect::<Vec<_>>();

    assert_eq!(items.len(), 1);
    assert_eq!(items[0].entry.name, "kept");
  }

  #[test]
  fn filtered_parent_allows_direct_child_of_another_type() {
    let extractors = parse_outline_rules::<SupportLang>(
      r#"
id: ts-pruned-export
language: TypeScript
role: item
symbolType: function
rule:
  pattern: export function $NAME() {}
name: $NAME
---
id: ts-retained-declaration
language: TypeScript
role: item
symbolType: class
rule:
  kind: function_declaration
  has:
    field: name
    pattern: $NAME
name: $NAME
"#,
    )
    .expect("extractors should deserialize");
    let options = OutlineExtractorOptions {
      symbol_types: Some(vec![SymbolType::Class]),
      ..Default::default()
    };
    let combined = CombinedExtractors::try_from_rules(extractors, options, &Default::default())
      .expect("extractors should parse");
    let grep = SupportLang::TypeScript.ast_grep("export function kept() {}");

    let items = combined.extract(grep.root()).collect::<Vec<_>>();

    assert_eq!(items.len(), 1);
    assert_eq!(items[0].entry.name.as_ref(), "kept");
  }

  #[test]
  fn filtered_parent_hides_direct_child_of_same_type() {
    let extractors = parse_outline_rules::<SupportLang>(
      r#"
id: ts-exported-function
language: TypeScript
role: item
symbolType: function
rule:
  pattern: export function $NAME() {}
name: $NAME
isExported: true
---
id: ts-private-function
language: TypeScript
role: item
symbolType: function
rule:
  kind: function_declaration
  has:
    field: name
    pattern: $NAME
name: $NAME
isExported: false
"#,
    )
    .expect("extractors should deserialize");
    let options = OutlineExtractorOptions {
      exported: OutlineFlagFilter::No,
      ..Default::default()
    };
    let combined = CombinedExtractors::try_from_rules(extractors, options, &Default::default())
      .expect("extractors should parse");
    let grep = SupportLang::TypeScript.ast_grep("export function hidden() {}");

    let items = combined.extract(grep.root()).collect::<Vec<_>>();

    assert!(items.is_empty());
  }

  #[test]
  fn compile_options_filter_rules_and_runtime_flags() {
    let extractors = parse_outline_rules::<SupportLang>(
      r#"
id: ts-import
language: TypeScript
role: item
symbolType: module
rule:
  kind: import_statement
name: import
isImport: true
isExported: false
---
id: ts-function
language: TypeScript
role: item
symbolType: function
rule:
  pattern: function $NAME() { $$$BODY }
name: $NAME
isImport: false
"#,
    )
    .expect("extractors should deserialize");
    let options = OutlineExtractorOptions {
      imports: OutlineFlagFilter::Yes,
      ..Default::default()
    };
    let combined = CombinedExtractors::try_from_rules(extractors, options, &Default::default())
      .expect("extractors should parse");
    let grep = SupportLang::TypeScript.ast_grep(
      r#"
import { readFile } from 'node:fs';
function local() {}
"#,
    );

    let items = combined.extract(grep.root()).collect::<Vec<_>>();

    assert_eq!(combined.item_extractors.len(), 1);
    assert_eq!(combined.item_extractors[0].common.rule.id, "ts-import");
    assert_eq!(items.len(), 1);
    assert!(items[0].is_import);
  }
}
