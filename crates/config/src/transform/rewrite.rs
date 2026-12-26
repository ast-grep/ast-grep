use super::Ctx;
use super::{TransformError, trans::parse_meta_var};
use crate::rewriter::Rewriter;

use ast_grep_core::meta_var::MetaVariable;
use ast_grep_core::source::{Content, Edit};
use ast_grep_core::{Doc, Language, Node, NodeMatch};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Serialize, Deserialize, Clone, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rewrite<T> {
  pub source: T,
  pub rewriters: Vec<String>,
  // do we need this?
  // sort_by: Option<String>,
  pub join_by: Option<String>,
}

fn get_nodes_from_env<'b, D: Doc>(var: &MetaVariable, ctx: &Ctx<'_, 'b, D>) -> Vec<Node<'b, D>> {
  match var {
    MetaVariable::MultiCapture(n) => ctx.env.get_multiple_matches(n),
    MetaVariable::Capture(m, _) => {
      if let Some(n) = ctx.env.get_match(m) {
        vec![n.clone()]
      } else {
        vec![]
      }
    }
    _ => vec![],
  }
}
impl Rewrite<String> {
  pub fn parse<L: Language>(&self, lang: &L) -> Result<Rewrite<MetaVariable>, TransformError> {
    let source = parse_meta_var(&self.source, lang)?;
    Ok(Rewrite {
      source,
      rewriters: self.rewriters.clone(),
      join_by: self.join_by.clone(),
    })
  }
}

impl Rewrite<MetaVariable> {
  pub(super) fn compute<D: Doc>(&self, ctx: &mut Ctx<'_, '_, D>) -> Option<String> {
    let var = &self.source;
    let nodes = get_nodes_from_env(var, ctx);
    let first = nodes.first()?;
    let source = first.get_doc().get_source();
    let start = first.range().start;
    let end = nodes.last()?.range().end;
    let rewriters = ctx.rewriters;
    let rules: Vec<_> = self
      .rewriters
      .iter()
      .filter_map(|id| rewriters.get(id)) // NOTE: rewriter must be defined
      .collect();
    let mut edits = find_and_make_edits(nodes, &rules, ctx);
    // a rewriter can match or expand to siblings outside of the source
    edits.retain(|e| {
      let edit_end = e.position + e.deleted_length;
      // an empty node, e.g. an empty file, is inside when it touches the source
      let touches = e.position <= end && edit_end >= start;
      touches && (e.deleted_length == 0 || (e.position < end && edit_end > start))
    });
    for edit in &mut edits {
      let edit_end = (edit.position + edit.deleted_length).clamp(start, end);
      edit.position = edit.position.clamp(start, end);
      edit.deleted_length = edit_end - edit.position;
    }
    let rewritten = if let Some(joiner) = &self.join_by {
      let mut ret = vec![];
      let mut edits = edits.into_iter();
      if let Some(first) = edits.next() {
        let mut pos = first.position - start + first.deleted_length;
        ret.extend(first.inserted_text);
        let joiner = D::Source::decode_str(joiner);
        for edit in edits {
          let p = edit.position - start;
          // skip overlapping edits
          if pos > p {
            continue;
          }
          ret.extend_from_slice(&joiner);
          ret.extend(edit.inserted_text);
          pos = p + edit.deleted_length;
        }
        ret
      } else {
        ret
      }
    } else {
      make_edit(source, edits, start..end)
    };
    Some(D::Source::encode_bytes(&rewritten).to_string())
  }
}

fn find_and_make_edits<'n, D: Doc>(
  nodes: Vec<Node<'n, D>>,
  rules: &[&Rewriter],
  ctx: &Ctx<'_, 'n, D>,
) -> Vec<Edit<D::Source>> {
  nodes
    .into_iter()
    .flat_map(|n| replace_one(n, rules, ctx))
    .collect()
}

fn replace_one<'n, D: Doc>(
  node: Node<'n, D>,
  rewriters: &[&Rewriter],
  ctx: &Ctx<'_, 'n, D>,
) -> Vec<Edit<D::Source>> {
  let mut edits = vec![];
  for child in node.dfs() {
    for rewriter in rewriters {
      let mut env = std::borrow::Cow::Borrowed(ctx.enclosing_env);
      // NOTE: we inherit meta_var_env from enclosing rule
      // but match env will NOT inherited recursively!
      // e.g. $B is matched in parent linter and it is inherited.
      // $C is matched in rewriter but is NOT inherited in recursive rewriter
      // this is to enable recursive rewriter to match sub nodes
      // in future, we can use the explict `expose` to control env inheritance
      if let Some(n) = rewriter
        .matcher
        .do_match(child.clone(), &mut env, Some(ctx.enclosing_env))
      {
        let nm = NodeMatch::new(n, env.into_owned());
        edits.push(nm.make_edit(
          &rewriter.matcher,
          rewriter.fixer.first().expect("rewriter must have fix"),
        ));
        // stop at first fix, skip duplicate fix
        break;
      }
    }
  }
  edits
}

fn make_edit<C: Content>(
  source: &C,
  edits: Vec<Edit<C>>,
  range: Range<usize>,
) -> Vec<C::Underlying> {
  let mut new_content = vec![];
  // Keep absolute offsets so get_range can translate them to source units (e.g. UTF-16).
  let mut start = range.start;
  for edit in edits {
    // skip overlapping edits
    if start > edit.position {
      continue;
    }
    new_content.extend_from_slice(source.get_range(start..edit.position));
    new_content.extend(edit.inserted_text);
    start = edit.position + edit.deleted_length;
  }
  new_content.extend_from_slice(source.get_range(start..range.end));
  new_content
}

#[cfg(test)]
mod test {
  use super::*;
  use crate::rule::DeserializeEnv;
  use crate::rule::referent_rule::RuleRegistration;
  use crate::test::TypeScript;
  use crate::{SerializableRewriter, from_str};
  use std::collections::HashSet;

  fn apply_transformation(
    rewrite: Rewrite<String>,
    src: &str,
    pat: &str,
    rewriters: RuleRegistration,
  ) -> String {
    compute_rewritten(src, pat, rewrite, rewriters).expect("should have transforms")
  }

  macro_rules! str_vec {
    ( $($a: expr),* ) => { vec![ $($a.to_string()),* ] };
  }

  fn make_rewriters(pairs: &[&str]) -> RuleRegistration {
    make_rewriter_reg(pairs, Default::default())
  }

  fn make_rewriter_reg(rules: &[&str], vars: HashSet<&str>) -> RuleRegistration {
    let env = DeserializeEnv::new(TypeScript::Tsx);
    for rule in rules {
      let serialized: SerializableRewriter = from_str(rule).unwrap();
      let key = &serialized.id;
      let rewriter = serialized
        .try_parse_rewriter(&vars, &env)
        .expect("should parse");
      env.registration.insert_rewriter(key, rewriter);
    }
    env.registration
  }

  #[test]
  fn test_perform_one_rewrite() {
    let rewrite = Rewrite {
      source: "$A".into(),
      rewriters: str_vec!["rewrite"],
      join_by: None,
    };
    let rewriters = make_rewriters(&["{id: rewrite, rule: {kind: number}, fix: '810'}"]);
    let ret = apply_transformation(rewrite, "log(t(1, 2, 3))", "log($A)", rewriters);
    assert_eq!(ret, "t(810, 810, 810)");
  }

  #[test]
  fn test_perform_multiple_rewriters() {
    let rewrite = Rewrite {
      source: "$A".into(),
      rewriters: str_vec!["re1", "re2"],
      join_by: None,
    };
    let reg = make_rewriters(&[
      "{id: re1, rule: {regex: '^1$'}, fix: '810'}",
      "{id: re2, rule: {regex: '^2$'}, fix: '1919'}",
    ]);
    let ret = apply_transformation(rewrite, "log(t(1, 2, 3))", "log($A)", reg);
    assert_eq!(ret, "t(810, 1919, 3)");
  }

  #[test]
  fn test_ignore_unused_rewriters() {
    let rewrite = Rewrite {
      source: "$A".into(),
      rewriters: str_vec!["re1"],
      join_by: None,
    };
    let reg = make_rewriters(&[
      "{id: ignored, rule: {regex: '^2$'}, fix: '1919'}",
      "{id: re1, rule: {kind: number}, fix: '810'}",
    ]);
    let ret = apply_transformation(rewrite, "log(t(1, 2, 3))", "log($A)", reg);
    assert_eq!(ret, "t(810, 810, 810)");
  }

  #[test]
  fn test_rewriters_order() {
    let rewrite = Rewrite {
      source: "$A".into(),
      rewriters: str_vec!["re2", "re1"],
      join_by: None,
    };
    // first match wins the rewrite
    let reg = make_rewriters(&[
      "{id: re2, rule: {regex: '^2$'}, fix: '1919'}",
      "{id: re1, rule: {kind: number}, fix: '810'}",
    ]);
    let ret = apply_transformation(rewrite, "log(t(1, 2, 3))", "log($A)", reg);
    assert_eq!(ret, "t(810, 1919, 810)");
  }

  #[test]
  fn test_rewriters_overlapping() {
    let rewrite = Rewrite {
      source: "$A".into(),
      rewriters: str_vec!["re1", "re2"],
      join_by: None,
    };
    // parent node wins fix, even if rule comes later
    let reg = make_rewriters(&[
      "{id: re1, rule: {kind: number}, fix: '810'}",
      "{id: re2, rule: {kind: array}, fix: '1919'}",
    ]);
    let ret = apply_transformation(rewrite, "[1, 2, 3]", "$A", reg);
    assert_eq!(ret, "1919");
  }

  #[test]
  fn test_rewriters_join_by() {
    let rewrite = Rewrite {
      source: "$A".into(),
      rewriters: str_vec!["re1"],
      join_by: Some(" + ".into()),
    };
    let reg = make_rewriters(&["{id: re1, rule: {kind: number}, fix: '810'}"]);
    let ret = apply_transformation(rewrite, "log(t(1, 2, 3))", "log($A)", reg);
    assert_eq!(ret, "810 + 810 + 810");
  }

  #[test]
  fn test_recursive_rewriters() {
    let rewrite = Rewrite {
      source: "$A".into(),
      rewriters: str_vec!["re1"],
      join_by: None,
    };
    let rule = r#"
id: re1
rule: {pattern: '[$$$C]'}
transform:
  D:
    rewrite:
      source: $$$C
      rewriters: [re1]
fix: $D
    "#;
    let reg = make_rewriters(&[rule]);
    let ret = apply_transformation(rewrite, "[1, [2, [3, [4]]]]", "$A", reg);
    assert_eq!(ret, "1, 2, 3, 4");
  }

  #[test]
  fn test_should_inherit_match_env() {
    let rewrite = Rewrite {
      source: "$A".into(),
      rewriters: str_vec!["re"],
      join_by: None,
    };
    let reg = make_rewriters(&["{id: re, rule: {pattern: $C}, fix: '123'}"]);
    let ret = apply_transformation(rewrite.clone(), "[1, 2]", "[$A, $B]", reg.clone());
    assert_eq!(ret, "123");
    let ret = apply_transformation(rewrite.clone(), "[1, 1]", "[$A, $C]", reg.clone());
    assert_eq!(ret, "123");
    // should not match $C so no rewrite
    let ret = apply_transformation(rewrite, "[1, 2]", "[$A, $C]", reg);
    assert_eq!(ret, "1");
  }

  #[test]
  fn test_node_not_found() {
    let rewrite = Rewrite {
      source: "$A".into(),
      rewriters: str_vec!["re"],
      join_by: None,
    };
    let rewriters = make_rewriters(&["{id: re, rule: {pattern: $B}, fix: '123'}"]);
    let ret = compute_rewritten("[1, 2]", "[$B, $C]", rewrite, rewriters);
    assert_eq!(ret, None);
  }

  #[test]
  fn test_rewrite_use_enclosing_env() {
    let rewrite = Rewrite {
      source: "$A".into(),
      rewriters: str_vec!["re"],
      join_by: None,
    };
    let mut vars = HashSet::new();
    vars.insert("C");
    let reg = make_rewriter_reg(&["{id: re, rule: {pattern: $B}, fix: '$B == $C'}"], vars);
    let ret = apply_transformation(rewrite, "[1, 2]", "[$A, $C]", reg);
    assert_eq!(ret, "1 == 2");
  }

  #[test]
  fn test_rewrite_expand_start_outside_source() {
    let rewrite = Rewrite {
      source: "$B".into(),
      rewriters: str_vec!["drop"],
      join_by: None,
    };
    let reg = make_rewriters(&[
      "{id: drop, rule: {pattern: '$X'}, fix: {template: '', expandStart: {regex: '^,$', stopBy: neighbor}}}",
    ]);
    let ret = apply_transformation(rewrite, "foo(1, 2)", "foo($A, $B)", reg);
    assert_eq!(ret, "");
  }

  #[test]
  fn test_rewrite_expand_end_outside_source() {
    let rewrite = Rewrite {
      source: "$A".into(),
      rewriters: str_vec!["drop"],
      join_by: None,
    };
    let reg = make_rewriters(&[
      "{id: drop, rule: {pattern: '$X'}, fix: {template: '', expandEnd: {regex: '^,$', stopBy: neighbor}}}",
    ]);
    let ret = apply_transformation(rewrite, "foo(1, 2)", "foo($A, $B)", reg);
    assert_eq!(ret, "");
  }

  #[test]
  fn test_rewrite_expand_outside_source_with_join_by() {
    let rewrite = Rewrite {
      source: "$$$ARGS".into(),
      rewriters: str_vec!["drop"],
      join_by: Some(", ".into()),
    };
    let reg = make_rewriters(&[
      "{id: drop, rule: {pattern: '1'}, fix: {template: 'x', expandStart: {regex: '^\\($', stopBy: neighbor}}}",
    ]);
    let ret = apply_transformation(rewrite, "foo(1, 2)", "foo($$$ARGS)", reg);
    assert_eq!(ret, "x");
  }

  #[test]
  fn test_rewrite_match_after_source() {
    for (join_by, expected) in [(None, "1"), (Some(", ".into()), "")] {
      let rewrite = Rewrite {
        source: "$A".into(),
        rewriters: str_vec!["re"],
        join_by,
      };
      let reg =
        make_rewriters(&["{id: re, rule: {precedes: {kind: number, stopBy: end}}, fix: x}"]);
      let ret = apply_transformation(rewrite, "foo(1, 2)", "foo($A, $B)", reg);
      assert_eq!(ret, expected);
    }
  }

  #[test]
  fn test_rewrite_empty_source() {
    let rewrite = Rewrite {
      source: "$A".into(),
      rewriters: str_vec!["re"],
      join_by: None,
    };
    let reg = make_rewriters(&["{id: re, rule: {regex: '^$'}, fix: x}"]);
    let ret = apply_transformation(rewrite, "", "$A", reg);
    assert_eq!(ret, "x");
  }

  fn compute_rewritten(
    src: &str,
    pat: &str,
    rewrite: Rewrite<String>,
    reg: RuleRegistration,
  ) -> Option<String> {
    use ast_grep_core::tree_sitter::LanguageExt;
    let grep = TypeScript::Tsx.ast_grep(src);
    let root = grep.root();
    let mut nm = root.find(pat).expect("should find");
    let before_vars: Vec<_> = nm.get_env().get_matched_variables().collect();
    let env = nm.get_env_mut();
    let enclosing = env.clone();
    let rewriters = reg.get_rewriters();
    let mut ctx = Ctx {
      env,
      rewriters,
      enclosing_env: &enclosing,
    };
    let after_vars: Vec<_> = ctx.env.get_matched_variables().collect();
    assert_eq!(
      before_vars, after_vars,
      "rewrite should not write back to env"
    );
    rewrite.parse(&TypeScript::Tsx).ok()?.compute(&mut ctx)
  }
}
