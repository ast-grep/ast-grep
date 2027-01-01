mod match_node;
mod strictness;

use match_node::match_root_node_impl;
use strictness::MatchOneNode;
pub use strictness::MatchStrictness;

use crate::meta_var::{MetaVarEnv, MetaVariable};
use crate::{Doc, Node, Pattern};

use std::borrow::Cow;

// the Clone bound is for matching multi-metavar like $$$A
// since the next node in pattern determines how many nodes to bind to $$$A
// we need to clone the aggregator to test each node in candidate
// preferably, Aggregator should be cheap to clone, like Cow or a small struct
// See https://github.com/ast-grep/ast-grep/pull/2670
trait Aggregator<'t, D: Doc>: Clone {
  fn match_terminal(&mut self, node: &Node<'t, D>) -> Option<()>;
  fn match_meta_var(&mut self, var: &MetaVariable, node: &Node<'t, D>) -> Option<()>;
  fn match_ellipsis(
    &mut self,
    var: Option<&str>,
    nodes: Vec<Node<'t, D>>,
    skipped_anonymous: usize,
  ) -> Option<()>;
  fn skip_both(&mut self, _node: &Node<'t, D>) {}
}

#[derive(Clone)]
struct ComputeEnd<'t, D: Doc> {
  end: Option<usize>,
  env: Cow<'t, MetaVarEnv<'t, D>>,
}

impl<'t, D: Doc> Aggregator<'t, D> for ComputeEnd<'t, D> {
  fn match_terminal(&mut self, node: &Node<'t, D>) -> Option<()> {
    self.end = Some(node.range().end);
    Some(())
  }
  fn match_meta_var(&mut self, var: &MetaVariable, node: &Node<'t, D>) -> Option<()> {
    self.env.match_meta_var(var, node)?;
    self.end = Some(node.range().end);
    Some(())
  }
  fn match_ellipsis(
    &mut self,
    var: Option<&str>,
    nodes: Vec<Node<'t, D>>,
    skipped_anonymous: usize,
  ) -> Option<()> {
    let last_end = nodes.last().map(|n| n.range().end);
    self.env.match_ellipsis(var, nodes, skipped_anonymous)?;
    if let Some(end) = last_end {
      self.end = Some(end);
    }
    Some(())
  }
  fn skip_both(&mut self, node: &Node<'t, D>) {
    self.end = Some(node.range().end);
  }
}

pub fn match_end_non_recursive(goal: &Pattern, candidate: Node<impl Doc>) -> Option<usize> {
  let mut end = ComputeEnd {
    end: None,
    env: Cow::Owned(MetaVarEnv::new()),
  };
  match match_root_node_impl(&goal.node, &candidate, &mut end, &goal.strictness) {
    MatchOneNode::MatchedBoth => end.end,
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
        env.to_mut().insert(name, candidate.clone())?;
        Some(())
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
    MV::MultiCapture(name) => {
      env.to_mut().insert_multi(name, vec![candidate.clone()])?;
      Some(())
    }
  }
}

impl<'t, D: Doc> Aggregator<'t, D> for Cow<'_, MetaVarEnv<'t, D>> {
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
      self.to_mut().insert_multi(var, matched)?;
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
  fn test_ellipsis_end_before_trivia() {
    let source = "  return foo(b) /* keep */;";
    for pattern in ["return foo($$$A, b)", "return foo($$$A)"] {
      assert_eq!(test_end(pattern, source), Some("  return foo(b)".len()));

      let mut root = Root::str(source, Tsx);
      root.replace(pattern, "return bar()").unwrap();
      assert_eq!(root.generate(), "  return bar() /* keep */;");
    }
  }

  #[test]
  fn test_empty_ellipsis_with_skipped_tokens() {
    // AST matching pairs mismatched quote tokens via SkipBoth; end must still cover the matched string.
    for (pattern, source, end, expected) in [
      ("$$$A\n''", "  \"\"", 4, "  bar"),
      ("foo\n$$$A\n''", "  foo\n\"\"", 8, "  bar"),
      ("foo\n$$$A\n''", "  foo\n\"\";", 8, "  bar;"),
    ] {
      let goal = Pattern::contextual(pattern, "program", Tsx)
        .unwrap()
        .with_strictness(MatchStrictness::Ast);
      let mut root = Root::str(source, Tsx);
      assert_eq!(match_end_non_recursive(&goal, root.root()), Some(end));
      root.replace(goal, "bar").unwrap();
      assert_eq!(root.generate(), expected);
    }
  }

  #[test]
  fn test_ast_trailing_delimiter_after_skip_both() {
    for (pattern, source, expected) in [
      ("foo($$$A, b)", "foo(b,)", "bar()"),
      ("foo($$$A, b)", "foo(b,);", "bar();"),
      ("foo($A)", "foo(1,)", "bar()"),
      ("export { foo }", "export { foo, };", "bar();"),
    ] {
      let goal = Pattern::new(pattern, Tsx).with_strictness(MatchStrictness::Ast);
      let mut root = Root::str(source, Tsx);
      root.replace(goal, "bar()").unwrap();
      assert_eq!(root.generate(), expected);
    }

    // SkipGoal / SkipBoth before an ellipsis must return to ellipsis matching.
    let goal = Pattern::new("[a, , $$$B]", Tsx).with_strictness(MatchStrictness::Ast);
    let mut root = Root::str("[a, b, c]", Tsx);
    root.replace(goal, "[]").unwrap();
    assert_eq!(root.generate(), "[]");

    let goal =
      Pattern::new("type T = { a: number; $$$B }", Tsx).with_strictness(MatchStrictness::Ast);
    let mut root = Root::str("type T = { a: number, b: string, c: boolean }", Tsx);
    root.replace(goal, "type T = {}").unwrap();
    assert_eq!(root.generate(), "type T = {}");

    // Exhausted candidates with remaining ellipsis must still validate metavar bindings.
    let repeated = Pattern::new("print($$$A, b, $$$A)", Tsx).with_strictness(MatchStrictness::Ast);
    let root = Root::str("print(a, b)", Tsx);
    assert!(root.root().find(repeated).is_none());

    // ComputeEnd must validate repeated metavariable bindings across empty ellipses.
    let repeated_end = Pattern::contextual("let $X = 1;\n$$$PRE\nfoo($X)", "program", Tsx).unwrap();
    let mut root = Root::str("let p = 1;\nfoo(q);\nfoo(p);", Tsx);
    assert_eq!(
      match_end_non_recursive(&repeated_end, root.root()),
      Some(25)
    );
    root.replace(repeated_end, "bar()").unwrap();
    assert_eq!(root.generate(), "bar();");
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
}
