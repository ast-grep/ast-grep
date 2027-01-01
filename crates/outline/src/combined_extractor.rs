//! Combined outline extraction.
//!
//! A single cursor visits file-level items and their members. At file scope,
//! active item rules take priority. Filtered rules still identify scope boundaries
//! so nested declarations do not appear as top-level items. A declaration can
//! wrap a different symbol directly, such as a C variable declaring a struct.
//!
//! Item rules are indexed by node kind. Member rules are grouped by parent
//! item rule id, then indexed by child node kind within each group.

use ast_grep_config::{GlobalRules, RuleConfig};
use ast_grep_core::{
  Language, Matcher, Node, NodeMatch,
  tree_sitter::{
    LanguageExt, StrDoc,
    traversal::{Prune, PruneSubtree},
  },
};
use std::collections::HashMap;

use crate::extractor::{
  ItemExtractor, MemberExtractor, OutlineRuleError, OutlineStopBy, SerializableOutlineRule,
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
  /// True when every retained item rule is `stopBy: immediate`, so unmatched
  /// direct children of the root can prune their subtrees.
  items_immediate_only: bool,
  /// Filtered items still delimit scopes, but need no templates or member extraction.
  scopes: Vec<(SymbolType, OutlineStopBy, RuleConfig<L>)>,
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

struct MemberExtractorIndex {
  /// Sparse node-kind index into `member_extractors` for scoped member traversal.
  kind_mapping: HashMap<u16, Vec<usize>>,
  /// True when every member rule for this parent is `stopBy: immediate`.
  immediate_only: bool,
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
          let stop_by = item.common.stop_by;
          let rule = RuleConfig::try_from(item.common.into_rule_config(), globals)?;
          scopes.push((kind, stop_by, rule));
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
    let items_immediate_only = item_extractors
      .iter()
      .all(|item| item.common.stop_by == OutlineStopBy::Immediate);
    Ok(Self {
      item_kind_index: item_kind_index(item_extractors.iter().map(|item| &item.common.rule)),
      items_immediate_only,
      scope_kind_index: item_kind_index(scopes.iter().map(|(_, _, rule)| rule)),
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

  fn matching_scope_types<'a, 'tree>(
    &'a self,
    node: &'a Node<'tree, StrDoc<L>>,
    is_direct_child: bool,
  ) -> impl Iterator<Item = SymbolType> + 'a
  where
    L: LanguageExt,
  {
    self
      .scope_kind_index
      .get(node.kind_id() as usize)
      .into_iter()
      .flatten()
      .filter_map(move |&idx| {
        let (symbol, stop_by, rule) = &self.scopes[idx];
        if *stop_by == OutlineStopBy::Immediate && !is_direct_child {
          return None;
        }
        node.matches(&rule.matcher).then_some(*symbol)
      })
  }

  pub fn extract<'a, 'tree>(
    &'a self,
    root: Node<'tree, StrDoc<L>>,
  ) -> impl Iterator<Item = OutlineItem<'tree>> + use<'a, 'tree, L>
  where
    L: LanguageExt,
  {
    self.iter_items(root)
  }

  #[cfg(test)]
  pub(crate) fn is_items_immediate_only(&self) -> bool {
    self.items_immediate_only
  }

  #[cfg(test)]
  pub(crate) fn visited_node_count(&self, root: Node<'_, StrDoc<L>>) -> usize
  where
    L: LanguageExt,
  {
    let mut iter = self.iter_items(root);
    iter.by_ref().for_each(drop);
    iter.visited_nodes
  }

  fn iter_items<'a, 'tree>(&'a self, root: Node<'tree, StrDoc<L>>) -> OutlineItemIter<'a, 'tree, L>
  where
    L: LanguageExt,
  {
    let traversal = Prune::new(&root);
    let root_subtree = traversal.current_subtree();
    OutlineItemIter {
      combined: self,
      traversal,
      root_subtree,
      filtered_parent: None,
      hidden_types: Vec::new(),
      #[cfg(test)]
      visited_nodes: 0,
    }
  }

  fn match_item<'tree>(
    &self,
    node: &Node<'tree, StrDoc<L>>,
    hidden_types: &[SymbolType],
    is_direct_child: bool,
  ) -> Option<(&ItemExtractor<L>, NodeMatch<'tree, StrDoc<L>>)>
  where
    L: LanguageExt,
  {
    for extractor in self.item_extractors_for_kind(node.kind_id()) {
      if extractor.common.stop_by == OutlineStopBy::Immediate && !is_direct_child {
        continue;
      }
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

  fn is_immediate_only(&self) -> bool {
    self.index.immediate_only
  }

  fn extract_member<'tree>(
    &self,
    node: &Node<'tree, StrDoc<L>>,
    is_direct_child: bool,
  ) -> Option<OutlineMember<'tree>>
  where
    L: LanguageExt,
  {
    for extractor in self.extractors_for_kind(node.kind_id()) {
      if extractor.common.stop_by == OutlineStopBy::Immediate && !is_direct_child {
        continue;
      }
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
  root_subtree: PruneSubtree<'tree>,
  filtered_parent: Option<PruneSubtree<'tree>>,
  hidden_types: Vec<SymbolType>,
  #[cfg(test)]
  visited_nodes: usize,
}

impl<'a, 'tree, L: LanguageExt> Iterator for OutlineItemIter<'a, 'tree, L> {
  type Item = OutlineItem<'tree>;

  fn next(&mut self) -> Option<Self::Item> {
    if self.combined.item_extractors.is_empty() {
      return None;
    }
    loop {
      let node = self.traversal.current_node()?;
      #[cfg(test)]
      {
        self.visited_nodes += 1;
      }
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
    let is_direct_child = self.traversal.is_direct_child_of(self.root_subtree);
    if self
      .filtered_parent
      .is_some_and(|parent| self.traversal.has_left_subtree(parent))
    {
      self.filtered_parent = None;
      self.hidden_types.clear();
    }
    let Some((extractor, node_match)) =
      combined.match_item(&node, &self.hidden_types, is_direct_child)
    else {
      if self.filtered_parent.is_some() || (is_direct_child && combined.items_immediate_only) {
        self.traversal.skip_subtree();
        return None;
      }
      // A filtered declaration can wrap another top-level item (e.g. a C struct).
      // Only consider direct children, and never re-emit the same symbol as private.
      self
        .hidden_types
        .extend(combined.matching_scope_types(&node, is_direct_child));
      if !self.hidden_types.is_empty() {
        self.filtered_parent = Some(item_subtree);
      }
      self.traversal.descend();
      return None;
    };
    let members = self.collect_members_for_item(&extractor.common.rule.id, item_subtree);
    let item = extractor.extract(&node_match, members);
    combined.options.keep_item(&item).then_some(item)
  }

  fn collect_members_for_item(
    &mut self,
    item_rule_id: &str,
    item_subtree: PruneSubtree<'tree>,
  ) -> Vec<OutlineMember<'tree>> {
    let Some(member_extractors) = self.combined.member_scope_for(item_rule_id) else {
      self.traversal.skip_subtree();
      return vec![];
    };
    self.traversal.descend();
    self.collect_scoped_members(member_extractors, item_subtree)
  }

  fn collect_scoped_members(
    &mut self,
    member_extractors: ScopedMemberExtractors<'a, L>,
    item_subtree: PruneSubtree<'tree>,
  ) -> Vec<OutlineMember<'tree>> {
    let options = &self.combined.options;
    let mut members = vec![];
    while let Some(node) = self.traversal.current_node() {
      if self.traversal.has_left_subtree(item_subtree) {
        break;
      }
      #[cfg(test)]
      {
        self.visited_nodes += 1;
      }
      let is_direct_child = self.traversal.is_direct_child_of(item_subtree);
      if let Some(member) = member_extractors.extract_member(&node, is_direct_child) {
        if options.keep_member(&member) {
          members.push(member);
        }
        self.traversal.skip_subtree();
      } else if member_extractors.is_immediate_only() {
        self.traversal.skip_subtree();
      } else {
        self.traversal.descend();
      }
    }
    members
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
    let is_immediate = extractor.common.stop_by == OutlineStopBy::Immediate;
    for parent_id in &extractor.parent_rule_ids {
      let index = mapping
        .entry(parent_id.clone())
        .or_insert_with(|| MemberExtractorIndex {
          kind_mapping: HashMap::new(),
          immediate_only: true,
        });
      index.immediate_only &= is_immediate;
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

  #[test]
  fn immediate_only_item_rules_skip_non_immediate_descendants_and_prune_traversal() {
    let extractors = parse_outline_rules::<SupportLang>(
      r#"
id: ts-export-fn
language: TypeScript
role: item
symbolType: function
stopBy: immediate
rule:
  kind: export_statement
  has:
    field: declaration
    kind: function_declaration
    has:
      field: name
      pattern: $NAME
name: $NAME
isExported: true
"#,
    )
    .expect("extractors should deserialize");
    let end_extractors = parse_outline_rules::<SupportLang>(
      r#"
id: ts-export-fn
language: TypeScript
role: item
symbolType: function
stopBy: end
rule:
  kind: export_statement
  has:
    field: declaration
    kind: function_declaration
    has:
      field: name
      pattern: $NAME
name: $NAME
isExported: true
"#,
    )
    .expect("extractors should deserialize");

    let body = (0..120)
      .map(|i| format!("  const x{i} = foo({i}) + bar({i});"))
      .collect::<Vec<_>>()
      .join("\n");
    let source = format!(
      "function local() {{\n{body}\n}}\nnamespace Wrap {{\n  export function nested() {{}}\n}}\nexport function top() {{}}\n"
    );
    let grep = SupportLang::TypeScript.ast_grep(&source);

    let immediate = CombinedExtractors::try_from(extractors, &Default::default())
      .expect("immediate rules should compile");
    let end = CombinedExtractors::try_from(end_extractors, &Default::default())
      .expect("end rules should compile");

    let mut imm_iter = immediate.iter_items(grep.root());
    let imm_names = imm_iter
      .by_ref()
      .map(|item| item.entry.name.into_owned())
      .collect::<Vec<_>>();
    let mut end_iter = end.iter_items(grep.root());
    let end_names = end_iter
      .by_ref()
      .map(|item| item.entry.name.into_owned())
      .collect::<Vec<_>>();

    assert!(immediate.items_immediate_only);
    assert!(!end.items_immediate_only);
    assert_eq!(imm_names, vec!["top"]);
    assert_eq!(end_names, vec!["nested", "top"]);
    // Root plus its three direct children (`local`, `Wrap`, `top`), never descending into `local`'s body.
    assert_eq!(imm_iter.visited_nodes, 4);
    assert!(
      imm_iter.visited_nodes * 20 < end_iter.visited_nodes,
      "immediate-only traversal should prune unmatched subtrees (imm={}, end={})",
      imm_iter.visited_nodes,
      end_iter.visited_nodes
    );
  }

  #[test]
  fn mixed_immediate_and_end_item_rules_preserve_precedence_and_deep_matching() {
    let extractors = parse_outline_rules::<SupportLang>(
      r#"
id: ts-top-fn-immediate
language: TypeScript
role: item
symbolType: function
stopBy: immediate
rule:
  kind: function_declaration
  has:
    field: name
    pattern: $NAME
name: top:$NAME
---
id: ts-any-fn-end
language: TypeScript
role: item
symbolType: function
stopBy: end
rule:
  kind: function_declaration
  has:
    field: name
    pattern: $NAME
name: any:$NAME
"#,
    )
    .expect("extractors should deserialize");

    let combined = CombinedExtractors::try_from(extractors, &Default::default())
      .expect("mixed rules should compile");
    let grep = SupportLang::TypeScript.ast_grep(
      r#"
function outer() {}
namespace Boxed {
  function inner() {}
}
"#,
    );

    let names = combined
      .extract(grep.root())
      .map(|item| item.entry.name.into_owned())
      .collect::<Vec<_>>();

    assert!(!combined.items_immediate_only);
    // At root direct child, the earlier immediate rule keeps precedence; inside namespace,
    // only the end rule participates.
    assert_eq!(names, vec!["top:outer", "any:inner"]);
  }

  #[test]
  fn option_filtering_activates_immediate_only_item_pruning() {
    let extractors = parse_outline_rules::<SupportLang>(
      r#"
id: ts-export-fn
language: TypeScript
role: item
symbolType: function
stopBy: immediate
rule:
  kind: export_statement
  has:
    field: declaration
    kind: function_declaration
    has:
      field: name
      pattern: $NAME
name: $NAME
isExported: true
---
id: ts-local-fn
language: TypeScript
role: item
symbolType: function
stopBy: end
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

    let all = CombinedExtractors::try_from(extractors.clone(), &Default::default())
      .expect("all rules should compile");
    let exports_only = CombinedExtractors::try_from_rules(
      extractors,
      OutlineExtractorOptions {
        exported: OutlineFlagFilter::Yes,
        ..Default::default()
      },
      &Default::default(),
    )
    .expect("exports rules should compile");

    assert!(!all.items_immediate_only);
    assert!(exports_only.items_immediate_only);

    let body = (0..100)
      .map(|i| format!("  const v{i} = {i} + 1;"))
      .collect::<Vec<_>>()
      .join("\n");
    let source = format!("setup(() => {{\n{body}\n}});\nexport function api() {{}}\n");
    let grep = SupportLang::TypeScript.ast_grep(&source);

    let mut iter = exports_only.iter_items(grep.root());
    let names = iter
      .by_ref()
      .map(|item| item.entry.name.into_owned())
      .collect::<Vec<_>>();
    assert_eq!(names, vec!["api"]);
    // Root + `setup(...)` + `api`; `setup(...)`'s 100-statement callback body is pruned.
    assert_eq!(iter.visited_nodes, 3);
    assert!(iter.visited_nodes * 20 < all.visited_node_count(grep.root()));
  }

  #[test]
  fn immediate_filtered_scope_blocks_direct_child_only() {
    let extractors = parse_outline_rules::<SupportLang>(
      r#"
id: ts-export-fn
language: TypeScript
role: item
symbolType: function
stopBy: immediate
rule:
  kind: export_statement
  has:
    field: declaration
    kind: function_declaration
    has:
      field: name
      pattern: $NAME
name: $NAME
isExported: true
---
id: ts-private-fn
language: TypeScript
role: item
symbolType: function
stopBy: end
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

    let combined = CombinedExtractors::try_from_rules(
      extractors,
      OutlineExtractorOptions {
        exported: OutlineFlagFilter::No,
        ..Default::default()
      },
      &Default::default(),
    )
    .expect("private rules should compile");
    let grep = SupportLang::TypeScript.ast_grep(
      r#"
export function topExported() {}
namespace Wrap {
  export function nestedExported() {}
}
"#,
    );

    let names = combined
      .extract(grep.root())
      .map(|item| item.entry.name.into_owned())
      .collect::<Vec<_>>();
    // Depth-1 `export_statement` is scoped out by immediate `ts-export-fn`; depth-3
    // `export_statement` inside `Wrap` is not scoped out because `ts-export-fn` is immediate.
    assert_eq!(names, vec!["nestedExported"]);
  }

  #[test]
  fn immediate_only_and_mixed_member_rules_scope_to_enclosing_item_and_prune() {
    let body = (0..100)
      .map(|i| format!("  fn nested_{i}() {{ let x = {i} + 1; }}"))
      .collect::<Vec<_>>()
      .join("\n");
    let source = format!("mod container {{\n{body}\n}}\n");
    let grep = SupportLang::Rust.ast_grep(&source);

    let immediate_rules = parse_outline_rules::<SupportLang>(
      r#"
id: rs-mod
language: Rust
role: item
symbolType: module
stopBy: immediate
rule:
  kind: mod_item
  has:
    field: name
    pattern: $NAME
name: $NAME
---
id: rs-mod-name-immediate
language: Rust
role: member
parentRuleIds: [rs-mod]
symbolType: field
stopBy: immediate
rule:
  kind: identifier
  pattern: $NAME
name: direct:$NAME
"#,
    )
    .expect("immediate member rules should deserialize");
    let mixed_rules = parse_outline_rules::<SupportLang>(
      r#"
id: rs-mod
language: Rust
role: item
symbolType: module
stopBy: immediate
rule:
  kind: mod_item
  has:
    field: name
    pattern: $NAME
name: $NAME
---
id: rs-mod-name-immediate
language: Rust
role: member
parentRuleIds: [rs-mod]
symbolType: field
stopBy: immediate
rule:
  kind: identifier
  pattern: $NAME
name: direct:$NAME
isPublic: true
---
id: rs-mod-fn-end
language: Rust
role: member
parentRuleIds: [rs-mod]
symbolType: function
stopBy: end
rule:
  kind: function_item
  has:
    field: name
    pattern: $NAME
name: deep:$NAME
isPublic: false
"#,
    )
    .expect("mixed member rules should deserialize");

    let imm_combined = CombinedExtractors::try_from(immediate_rules, &Default::default())
      .expect("immediate member rules should compile");
    let mixed_combined = CombinedExtractors::try_from(mixed_rules.clone(), &Default::default())
      .expect("mixed member rules should compile");
    let public_member_only = CombinedExtractors::try_from_rules(
      mixed_rules,
      OutlineExtractorOptions {
        members: Some(crate::options::OutlineMemberOptions {
          public: OutlineFlagFilter::Yes,
          ..Default::default()
        }),
        ..Default::default()
      },
      &Default::default(),
    )
    .expect("filtered member rules should compile");

    assert!(
      imm_combined
        .member_scope_for("rs-mod")
        .expect("rs-mod scope")
        .is_immediate_only()
    );
    assert!(
      !mixed_combined
        .member_scope_for("rs-mod")
        .expect("rs-mod scope")
        .is_immediate_only()
    );
    assert!(
      public_member_only
        .member_scope_for("rs-mod")
        .expect("rs-mod scope")
        .is_immediate_only()
    );

    let mut imm_iter = imm_combined.iter_items(grep.root());
    let imm_items = imm_iter.by_ref().collect::<Vec<_>>();
    let imm_members = imm_items[0]
      .members
      .iter()
      .map(|m| m.entry.name.as_ref())
      .collect::<Vec<_>>();
    assert_eq!(imm_members, vec!["direct:container"]);
    // Root + `mod_item` + direct children (`mod`, `identifier`, `declaration_list`), never descending into `declaration_list`.
    assert_eq!(imm_iter.visited_nodes, 5);

    let mut pub_iter = public_member_only.iter_items(grep.root());
    let pub_items = pub_iter.by_ref().collect::<Vec<_>>();
    assert_eq!(pub_items[0].members.len(), 1);
    assert_eq!(
      pub_items[0].members[0].entry.name.as_ref(),
      "direct:container"
    );
    assert_eq!(pub_iter.visited_nodes, 5);

    let mut mixed_iter = mixed_combined.iter_items(grep.root());
    let mixed_items = mixed_iter.by_ref().collect::<Vec<_>>();
    assert_eq!(mixed_items[0].members.len(), 101);
    assert_eq!(
      mixed_items[0].members[0].entry.name.as_ref(),
      "direct:container"
    );
    assert_eq!(
      mixed_items[0].members[1].entry.name.as_ref(),
      "deep:nested_0"
    );
    // Immediate identifier rule must not match identifiers inside declaration_list.
    assert!(
      !mixed_items[0]
        .members
        .iter()
        .skip(1)
        .any(|m| m.entry.name.starts_with("direct:"))
    );
    assert!(imm_iter.visited_nodes * 20 < mixed_iter.visited_nodes);

    // Leaf matched item (no children) with immediate-only member scope still advances to next sibling.
    let leaf_rules = parse_outline_rules::<SupportLang>(
      r#"
id: ts-semi
language: TypeScript
role: item
symbolType: constant
stopBy: immediate
rule:
  kind: empty_statement
name: semi
---
id: ts-semi-member
language: TypeScript
role: member
parentRuleIds: [ts-semi]
symbolType: field
stopBy: immediate
rule:
  kind: identifier
name: id
"#,
    )
    .expect("leaf rules should deserialize");
    let leaf_combined =
      CombinedExtractors::try_from(leaf_rules, &Default::default()).expect("leaf rules compile");
    let leaf_grep = SupportLang::TypeScript.ast_grep(";;");
    let leaf_items = leaf_combined.extract(leaf_grep.root()).collect::<Vec<_>>();
    assert_eq!(leaf_items.len(), 2);
    assert!(leaf_items.iter().all(|item| item.members.is_empty()));
  }
}
