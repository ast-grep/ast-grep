mod match_node;
mod strictness;

use match_node::match_root_node_impl;
use strictness::MatchOneNode;
pub use strictness::MatchStrictness;

use crate::meta_var::{MetaVarEnv, MetaVariable};
use crate::{Doc, Node, Pattern};

use std::borrow::Cow;

// To find the end of an ellipsis like $$$A, probe the next pattern node
// against each candidate sibling. Each probe can read existing bindings,
// but its own captures must stay local to that probe.
// See https://github.com/ast-grep/ast-grep/pull/2670
trait Aggregator<'t, D: Doc> {
  type Probe<'a>: Aggregator<'t, D>
  where
    Self: 'a;

  fn probe(&self) -> Self::Probe<'_>;
  fn match_terminal(&mut self, node: &Node<'t, D>) -> Option<()>;
  fn match_meta_var(&mut self, var: &MetaVariable, node: &Node<'t, D>) -> Option<()>;
  fn match_ellipsis(
    &mut self,
    var: Option<&str>,
    nodes: Vec<Node<'t, D>>,
    skipped_anonymous: usize,
  ) -> Option<()>;
}

#[derive(Copy, Clone)]
struct ComputeEnd(usize);

impl<'t, D: Doc> Aggregator<'t, D> for ComputeEnd {
  type Probe<'a> = Self;

  fn probe(&self) -> Self::Probe<'_> {
    *self
  }
  fn match_terminal(&mut self, node: &Node<'t, D>) -> Option<()> {
    self.0 = node.range().end;
    Some(())
  }
  fn match_meta_var(&mut self, _: &MetaVariable, node: &Node<'t, D>) -> Option<()> {
    self.0 = node.range().end;
    Some(())
  }
  fn match_ellipsis(
    &mut self,
    _var: Option<&str>,
    nodes: Vec<Node<'t, D>>,
    _skipped: usize,
  ) -> Option<()> {
    let n = nodes.last()?;
    self.0 = n.range().end;
    Some(())
  }
}

pub fn match_end_non_recursive(goal: &Pattern, candidate: Node<impl Doc>) -> Option<usize> {
  let mut end = ComputeEnd(0);
  match match_root_node_impl(&goal.node, &candidate, &mut end, &goal.strictness) {
    MatchOneNode::MatchedBoth => Some(end.0),
    _ => None,
  }
}

fn match_leaf_meta_var<'tree, D: Doc>(
  mv: &MetaVariable,
  candidate: &Node<'tree, D>,
  env: &mut Cow<MetaVarEnv<'tree, D>>,
) -> Option<()> {
  use MetaVariable as MV;
  match mv {
    MV::Capture(name, named) => {
      if *named && !candidate.is_named() {
        None
      } else {
        MetaVarEnv::insert_in_cow(env, name, candidate)
      }
    }
    MV::Dropped(named) => {
      if *named && !candidate.is_named() {
        None
      } else {
        Some(())
      }
    }
    // Ellipsis will be matched in parent level
    MV::Multiple => {
      debug_assert!(false, "Ellipsis should be matched in parent level");
      Some(())
    }
    MV::MultiCapture(name) => MetaVarEnv::insert_single_as_multi_in_cow(env, name, candidate),
  }
}

impl<'t, D: Doc> Aggregator<'t, D> for Cow<'_, MetaVarEnv<'t, D>> {
  type Probe<'a>
    = Cow<'a, MetaVarEnv<'t, D>>
  where
    Self: 'a;

  fn probe(&self) -> Self::Probe<'_> {
    Cow::Borrowed(self.as_ref())
  }
  fn match_terminal(&mut self, _: &Node<'t, D>) -> Option<()> {
    Some(())
  }
  fn match_meta_var(&mut self, var: &MetaVariable, node: &Node<'t, D>) -> Option<()> {
    match_leaf_meta_var(var, node, self)
  }
  fn match_ellipsis(
    &mut self,
    var: Option<&str>,
    nodes: Vec<Node<'t, D>>,
    skipped_anonymous: usize,
  ) -> Option<()> {
    if let Some(var) = var {
      let mut matched = nodes;
      let skipped = matched.len().saturating_sub(skipped_anonymous);
      drop(matched.drain(skipped..));
      MetaVarEnv::insert_multi_in_cow(self, var, matched)?;
    }
    Some(())
  }
}

pub fn match_node_non_recursive<'tree, D: Doc>(
  goal: &Pattern,
  candidate: Node<'tree, D>,
  env: &mut Cow<MetaVarEnv<'tree, D>>,
) -> Option<Node<'tree, D>> {
  match match_root_node_impl(&goal.node, &candidate, env, &goal.strictness) {
    MatchOneNode::MatchedBoth => Some(candidate),
    _ => None,
  }
}

pub fn does_node_match_exactly<D: Doc>(goal: &Node<D>, candidate: &Node<D>) -> bool {
  // return true if goal and candidate are the same node
  if goal.node_id() == candidate.node_id() {
    return true;
  }
  // gh issue #1087, we make pattern matching a little bit more permissive
  // compare node text if at least one node is leaf
  if goal.is_named_leaf() || candidate.is_named_leaf() {
    return goal.text() == candidate.text();
  }
  if goal.kind_id() != candidate.kind_id() {
    return false;
  }
  let goal_children = goal.children();
  let cand_children = candidate.children();
  if goal_children.len() != cand_children.len() {
    return false;
  }
  goal_children
    .zip(cand_children)
    .all(|(g, c)| does_node_match_exactly(&g, &c))
}

#[cfg(test)]
mod test {
  use super::*;
  use crate::language::Tsx;
  use crate::matcher::KindMatcher;
  use crate::meta_var::MetaVarEnv;
  use crate::tree_sitter::StrDoc;
  use crate::{Node, Root};
  use std::collections::HashMap;

  fn find_node_recursive<'tree>(
    goal: &Pattern,
    node: Node<'tree, StrDoc<Tsx>>,
    env: &mut Cow<MetaVarEnv<'tree, StrDoc<Tsx>>>,
  ) -> Option<Node<'tree, StrDoc<Tsx>>> {
    match_node_non_recursive(goal, node.clone(), env).or_else(|| {
      node
        .children()
        .find_map(|sub| find_node_recursive(goal, sub, env))
    })
  }

  fn test_match(s1: &str, s2: &str) -> HashMap<String, String> {
    let goal = Pattern::new(s1, Tsx);
    let cand = Root::str(s2, Tsx);
    let cand = cand.root();
    let mut env = Cow::Owned(MetaVarEnv::new());
    let ret = find_node_recursive(&goal, cand.clone(), &mut env);
    assert!(
      ret.is_some(),
      "goal: {goal:?}, candidate: {}",
      cand.get_inner_node().to_sexp(),
    );
    HashMap::from(env.into_owned())
  }

  fn test_non_match(s1: &str, s2: &str) {
    let goal = Pattern::new(s1, Tsx);
    let cand = Root::str(s2, Tsx);
    let cand = cand.root();
    let mut env = Cow::Owned(MetaVarEnv::new());
    let ret = find_node_recursive(&goal, cand, &mut env);
    assert!(ret.is_none());
  }

  #[test]
  fn test_simple_match() {
    test_match("const a = 123", "const a=123");
    test_non_match("const a = 123", "var a = 123");
  }

  #[test]
  fn test_root_metavar_matches_comment() {
    let goal = Pattern::new("$COMMENT", Tsx);
    let cand = Root::str(
      "class MyClass { /** @memberof MyClass.prototype */ get myProp() { return 1; } }",
      Tsx,
    );
    let comment = cand
      .root()
      .find(KindMatcher::new("comment", Tsx))
      .expect("should find comment")
      .get_node()
      .clone();
    assert!(comment.is_extra(), "test requires an extra comment node");
    assert_eq!(
      match_end_non_recursive(&goal, comment.clone()),
      Some(comment.range().end)
    );

    let mut env = Cow::Owned(MetaVarEnv::new());
    let matched = match_node_non_recursive(&goal, comment.clone(), &mut env);
    assert!(matched.is_some(), "root metavariable should match comment");
    assert_eq!(
      env
        .get_match("COMMENT")
        .expect("should capture comment")
        .text(),
      "/** @memberof MyClass.prototype */"
    );

    let dropped = Pattern::new("$_", Tsx);
    let mut env = Cow::Owned(MetaVarEnv::new());
    assert!(match_node_non_recursive(&dropped, comment.clone(), &mut env).is_some());

    let relaxed = Pattern::new("$COMMENT", Tsx).with_strictness(MatchStrictness::Relaxed);
    let mut env = Cow::Owned(MetaVarEnv::new());
    assert!(match_node_non_recursive(&relaxed, comment, &mut env).is_none());
  }

  #[test]
  fn test_nested_smart_metavar_skips_comment() {
    let env = test_match("$A($B)", "foo(/* before */ bar /* after */)");
    assert_eq!(env["B"], "bar");
  }

  #[test]
  fn test_nested_match() {
    test_match("const a = 123", "function() {const a= 123;}");
    test_match("const a = 123", "class A { constructor() {const a= 123;}}");
    test_match(
      "const a = 123",
      "for (let a of []) while (true) { const a = 123;}",
    );
  }

  #[test]
  fn test_should_exactly_match() {
    test_match(
      "function foo() { let a = 123; }",
      "function foo() { let a = 123; }",
    );
    test_non_match(
      "function foo() { let a = 123; }",
      "function bar() { let a = 123; }",
    );
  }

  #[test]
  fn test_match_inner() {
    test_match(
      "function bar() { let a = 123; }",
      "function foo() { function bar() {let a = 123; }}",
    );
    test_non_match(
      "function foo() { let a = 123; }",
      "function foo() { function bar() {let a = 123; }}",
    );
  }

  #[test]
  fn test_single_ellipsis() {
    test_match("foo($$$)", "foo(a, b, c)");
    test_match("foo($$$)", "foo()");
  }
  #[test]
  fn test_named_ellipsis() {
    test_match("foo($$$A, c)", "foo(a, b, c)");
    test_match("foo($$$A, b, c)", "foo(a, b, c)");
    test_match("foo($$$A, a, b, c)", "foo(a, b, c)");
    test_non_match("foo($$$A, a, b, c)", "foo(b, c)");
  }

  #[test]
  fn test_leading_ellipsis() {
    test_match("foo($$$, c)", "foo(a, b, c)");
    test_match("foo($$$, b, c)", "foo(a, b, c)");
    test_match("foo($$$, a, b, c)", "foo(a, b, c)");
    test_non_match("foo($$$, a, b, c)", "foo(b, c)");
  }
  #[test]
  fn test_trailing_ellipsis() {
    test_match("foo(a, $$$)", "foo(a, b, c)");
    test_match("foo(a, b, $$$)", "foo(a, b, c)");
    // test_match("foo(a, b, c, $$$)", "foo(a, b, c)");
    test_non_match("foo(a, b, c, $$$)", "foo(b, c)");
  }

  #[test]
  fn test_meta_var_named() {
    test_match("return $A", "return 123;");
    test_match("return $_", "return 123;");
    test_non_match("return $A", "return;");
    test_non_match("return $_", "return;");
    test_match("return $$A", "return;");
    test_match("return $$_A", "return;");
  }

  #[test]
  fn test_meta_var_multiple_occurrence() {
    test_match("$A($$$)", "test(123)");
    test_match("$A($B)", "test(123)");
    test_non_match("$A($A)", "test(aaa)");
    test_non_match("$A($A)", "test(123)");
    test_non_match("$A($A, $A)", "test(123, 456)");
    test_match("$A($A)", "test(test)");
    test_non_match("$A($A)", "foo(bar)");
  }

  #[test]
  fn test_string() {
    test_match("'a'", "'a'");
    test_match("'abcdefg'", "'abcdefg'");
    test_match("`abcdefg`", "`abcdefg`");
    test_non_match("'a'", "'b'");
    test_non_match("'abcdefg'", "'gggggg'");
  }

  #[test]
  fn test_skip_trivial_node() {
    test_match("foo($A, $B)", "foo(a, b,)");
    test_match("class A { b() {}}", "class A { get b() {}}");
  }

  #[test]
  fn test_trivia_in_pattern() {
    test_match("foo($A, $B,)", "foo(a, b,)");
    test_non_match("foo($A, $B,)", "foo(a, b)");
    test_match("class A { get b() {}}", "class A { get b() {}}");
    test_non_match("class A { get b() {}}", "class A { b() {}}");
  }

  fn find_end_recursive(goal: &Pattern, node: Node<StrDoc<Tsx>>) -> Option<usize> {
    match_end_non_recursive(goal, node.clone()).or_else(|| {
      node
        .children()
        .find_map(|sub| find_end_recursive(goal, sub))
    })
  }

  fn test_end(s1: &str, s2: &str) -> Option<usize> {
    let goal = Pattern::new(s1, Tsx);
    let cand = Root::str(s2, Tsx);
    let cand = cand.root();
    find_end_recursive(&goal, cand.clone())
  }

  #[test]
  fn test_match_end() {
    let end = test_end("return $A", "return 123 /* trivia */");
    assert_eq!(end.expect("should work"), 10);
    let end = test_end("return f($A)", "return f(1,) /* trivia */");
    assert_eq!(end.expect("should work"), 12);
  }

  // see https://github.com/ast-grep/ast-grep/issues/411
  #[test]
  fn test_ellipsis_end() {
    let end = test_end(
      "import {$$$A, B, $$$C} from 'a'",
      "import {A, B, C} from 'a'",
    );
    assert_eq!(end.expect("must match"), 25);
  }

  #[test]
  fn test_gh_1087() {
    test_match("($P) => $F($P)", "(x) => bar(x)");
  }

  // A leading `$$$` followed by a metavar-bearing anchored statement must not
  // leak partial bindings from the ellipsis-end lookahead probe. Here the probe
  // of `let $P = g()` against the leading `let a = 0` would bind `$P = a` and
  // then fail on the right-hand side, poisoning the real bind `$P = p`.
  #[test]
  fn test_leading_ellipsis_metavar_anchor() {
    // No trailing `;` after `$$$A`/`$$$B` so they parse as statement-list
    // ellipses (a bare `$$$A;` would be wrapped in an expression_statement).
    let env = test_match(
      "function _() {\n  $$$A\n  let $P = g()\n  let $Q = h()\n  $$$B\n}",
      "function _() { let a = 0; let p = g(); let q = h(); let b = 1; }",
    );
    assert_eq!(env["P"], "p");
    assert_eq!(env["Q"], "q");
    assert_eq!(env["A"], "[let a = 0;]");
    assert_eq!(env["B"], "[let b = 1;]");
  }

  #[test]
  fn test_ellipsis_probe_with_prior_bindings() {
    // Prior bindings (`$F`, `$$$ARGS`) promote the live env to `Cow::Owned`
    // before entering `$$$A`. Failed probes of `let $P = g()` must remain
    // isolated and must not leak `$P = a` into the live env.
    let env = test_match(
      "function $F($$$ARGS) {\n  $$$A\n  let $P = g()\n  let $Q = h()\n  $$$B\n}",
      "function run(x, y) { let a = 0; let p = g(); let q = h(); let b = 1; }",
    );
    assert_eq!(env["F"], "run");
    assert_eq!(env["ARGS"], "[x, ,, y]");
    assert_eq!(env["P"], "p");
    assert_eq!(env["Q"], "q");
    assert_eq!(env["A"], "[let a = 0;]");
    assert_eq!(env["B"], "[let b = 1;]");
  }

  #[test]
  fn test_ellipsis_probe_repeated_and_nested_metavars() {
    let env = test_match("$F($X, $$$A, $X)", "foo(a, b, c, a)");
    assert_eq!(env["F"], "foo");
    assert_eq!(env["X"], "a");
    assert_eq!(env["A"], "[b, ,, c]");
    test_non_match("$F($X, $$$A, $X)", "foo(a, b, c, d)");

    // The second $X must see the first capture from the same probe.
    let env = test_match("f($$$A, pair($X, $X))", "f(pair(a, b), pair(c, c))");
    assert_eq!(env["A"], "[pair(a, b)]");
    assert_eq!(env["X"], "c");

    let env = test_match(
      "function $F($$$A) {\n  $$$B\n  $F($$$C);\n  $$$D\n}",
      "function recur(x) { other(1); recur(2); tail(3); }",
    );
    assert_eq!(env["F"], "recur");
    assert_eq!(env["C"], "[2]");
    assert_eq!(env["B"], "[other(1);]");
    assert_eq!(env["D"], "[tail(3);]");

    let env = test_match(
      "function $F($$$A) {\n  $$$B\n  call($$$A);\n  $$$C\n}",
      "function foo(x, y) { call(a, b); call(x, y); done(); }",
    );
    assert_eq!(env["F"], "foo");
    assert_eq!(env["A"], "[x, ,, y]");
    assert_eq!(env["B"], "[call(a, b);]");
    assert_eq!(env["C"], "[done();]");
    test_non_match(
      "function $F($$$A) {\n  $$$B\n  call($$$A);\n  $$$C\n}",
      "function foo(x, y) { call(a, b); done(); }",
    );

    let env = test_match(
      "function $F($$$A) {\n  $$$B\n  let $R = helper($$$H, target);\n  $$$C\n}",
      "function f(x) { let a = helper(1, 2, miss); let b = helper(3, 4, target); return b; }",
    );
    assert_eq!(env["F"], "f");
    assert_eq!(env["R"], "b");
    assert_eq!(env["H"], "[3, ,, 4]");
  }

  #[test]
  fn test_cow_probe_and_mismatch_stay_borrowed() {
    let root = Root::str("foo(a, b, c)", Tsx);
    let call = root.root().child(0).unwrap().child(0).unwrap();
    let args = call.child(1).unwrap();
    let node_a = args.child(1).unwrap();
    let node_b = args.child(3).unwrap();
    let node_c = args.child(5).unwrap();

    let mut owned = MetaVarEnv::new();
    owned.insert("X", node_a.clone()).unwrap();
    owned.insert_multi("M", vec![node_a.clone()]).unwrap();

    // Probing an owned Cow aggregator must borrow rather than deep-clone.
    let agg: Cow<'_, MetaVarEnv<'_, StrDoc<Tsx>>> = Cow::Owned(owned.clone());
    let probe = agg.probe();
    assert!(matches!(probe, Cow::Borrowed(_)));
    assert_eq!(probe.get_match("X").unwrap().text(), "a");

    // Failed single-var, single-as-multi, and ellipsis-var checks on a borrowed
    // Cow must return None without promoting the Cow to Owned.
    let mut borrowed = Cow::Borrowed(&owned);
    assert!(
      match_leaf_meta_var(
        &MetaVariable::Capture("X".into(), true),
        &node_b,
        &mut borrowed
      )
      .is_none()
    );
    assert!(matches!(borrowed, Cow::Borrowed(_)));

    assert!(
      match_leaf_meta_var(
        &MetaVariable::MultiCapture("M".into()),
        &node_b,
        &mut borrowed
      )
      .is_none()
    );
    assert!(matches!(borrowed, Cow::Borrowed(_)));

    assert!(
      borrowed
        .match_ellipsis(Some("M"), vec![node_b.clone(), node_c.clone()], 0)
        .is_none()
    );
    assert!(matches!(borrowed, Cow::Borrowed(_)));

    // Consistent bindings still promote and succeed.
    assert!(
      match_leaf_meta_var(
        &MetaVariable::Capture("X".into(), true),
        &node_a,
        &mut borrowed
      )
      .is_some()
    );
    assert!(matches!(borrowed, Cow::Owned(_)));

    let mut borrowed_multi = Cow::Borrowed(&owned);
    assert!(
      match_leaf_meta_var(
        &MetaVariable::MultiCapture("M".into()),
        &node_a,
        &mut borrowed_multi
      )
      .is_some()
    );
    assert!(matches!(borrowed_multi, Cow::Owned(_)));

    let mut borrowed_ellipsis = Cow::Borrowed(&owned);
    assert!(
      borrowed_ellipsis
        .match_ellipsis(Some("M"), vec![node_a.clone()], 0)
        .is_some()
    );
    assert!(matches!(borrowed_ellipsis, Cow::Owned(_)));
  }

  #[test]
  fn test_compute_end_probe_isolation() {
    let src = "function foo(a, b) { let x = 1; return x; } /* trailing */";
    let end = test_end("function $F($$$A) {\n  $$$B\n  return $R;\n}", src);
    assert_eq!(end, Some(43));
  }
}
