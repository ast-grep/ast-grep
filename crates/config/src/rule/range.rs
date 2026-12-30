use ast_grep_core::{Doc, Node, meta_var::MetaVarEnv};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Represents a zero-based character-wise position in a document
#[derive(Serialize, Deserialize, Clone, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SerializablePosition {
  /// 0-based line number in the source code
  pub line: usize,
  /// 0-based column number in the source code
  pub column: Option<usize>,
  /// Optional offset returned by SgNode.range(). Matching uses only line and column.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub index: Option<usize>,
}

/// Represents a position in source code using 0-based line and column numbers
#[derive(Serialize, Deserialize, Clone, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SerializableRange {
  /// start position in the source code
  pub start: SerializablePosition,
  /// end position in the source code
  pub end: SerializablePosition,
}

use std::borrow::Cow;

use bit_set::BitSet;
use thiserror::Error;

use super::Matcher;

/// Errors that can occur when creating or using a RangeMatcher
#[derive(Debug, Error)]
pub enum RangeMatcherError {
  /// Returned when the range is invalid. This can occur when:
  /// - start position is after end position
  /// - positions contain invalid line/column values
  #[error("The start position must be before the end position.")]
  InvalidRange,
}

pub struct RangeMatcher {
  start: SerializablePosition,
  end: SerializablePosition,
}

impl RangeMatcher {
  pub fn new(start_pos: SerializablePosition, end_pos: SerializablePosition) -> Self {
    Self {
      start: start_pos,
      end: end_pos,
    }
  }

  pub fn try_new(
    start_pos: SerializablePosition,
    end_pos: SerializablePosition,
  ) -> Result<RangeMatcher, RangeMatcherError> {
    // a missing column is not checked, so it cannot make the range invalid
    let columns_reversed = match (start_pos.column, end_pos.column) {
      (Some(start), Some(end)) => start > end,
      _ => false,
    };
    if start_pos.line > end_pos.line || (start_pos.line == end_pos.line && columns_reversed) {
      return Err(RangeMatcherError::InvalidRange);
    }

    let range = Self::new(start_pos, end_pos);
    Ok(range)
  }
}

impl Matcher for RangeMatcher {
  fn match_node_with_env<'tree, D: Doc>(
    &self,
    node: Node<'tree, D>,
    _env: &mut Cow<MetaVarEnv<'tree, D>>,
  ) -> Option<Node<'tree, D>> {
    let node_start_pos = node.start_pos();
    let node_end_pos = node.end_pos();

    // first check line since it is cheaper
    if self.start.line != node_start_pos.line() || self.end.line != node_end_pos.line() {
      return None;
    }
    // then check column, this can be expensive for utf-8 encoded files
    if let Some(start_col) = self.start.column
      && start_col != node_start_pos.column(&node)
    {
      return None;
    }
    if let Some(end_col) = self.end.column
      && end_col != node_end_pos.column(&node)
    {
      return None;
    }
    Some(node)
  }

  fn potential_kinds(&self) -> Option<BitSet> {
    None
  }
}

#[cfg(test)]
mod test {
  use super::*;
  use crate::test::TypeScript as TS;
  use ast_grep_core::matcher::MatcherExt;
  use ast_grep_core::tree_sitter::LanguageExt;

  #[test]
  fn test_invalid_range() {
    let range = RangeMatcher::try_new(
      SerializablePosition {
        line: 0,
        column: Some(10),
        index: None,
      },
      SerializablePosition {
        line: 0,
        column: Some(5),
        index: None,
      },
    );
    assert!(range.is_err());
  }

  #[test]
  fn test_range_rejects_unknown_keys() {
    use crate::from_str;
    assert!(from_str::<SerializableRange>("{start: {line: 0, column: 1}, end: {line: 0}}").is_ok());
    assert!(from_str::<SerializableRange>("{start: {line: 0}, end: {line: 0}, extra: 1}").is_err());
    assert!(from_str::<SerializableRange>("{start: {line: 0, col: 1}, end: {line: 0}}").is_err());
  }

  #[test]
  fn test_try_new_with_optional_columns() {
    let pos = |line, column| SerializablePosition {
      line,
      column,
      index: None,
    };
    // a missing column is not checked, so it cannot make the range invalid
    assert!(RangeMatcher::try_new(pos(0, Some(10)), pos(0, None)).is_ok());
    assert!(RangeMatcher::try_new(pos(0, None), pos(0, Some(5))).is_ok());
    assert!(RangeMatcher::try_new(pos(0, None), pos(0, None)).is_ok());
    assert!(RangeMatcher::try_new(pos(0, Some(5)), pos(0, Some(5))).is_ok());
    assert!(RangeMatcher::try_new(pos(0, Some(5)), pos(0, Some(10))).is_ok());
    assert!(RangeMatcher::try_new(pos(0, Some(10)), pos(0, Some(5))).is_err());
    assert!(RangeMatcher::try_new(pos(1, None), pos(0, None)).is_err());
  }

  #[test]
  fn test_range_match() {
    let cand = TS::Tsx.ast_grep("class A { a = 123 }");
    let cand = cand.root();
    let pattern = RangeMatcher::new(
      SerializablePosition {
        line: 0,
        column: Some(10),
        index: None,
      },
      SerializablePosition {
        line: 0,
        column: Some(17),
        index: None,
      },
    );
    assert!(pattern.find_node(cand).is_some());
  }

  #[test]
  fn test_range_non_match() {
    let cand = TS::Tsx.ast_grep("class A { a = 123 }");
    let cand = cand.root();
    let pattern = RangeMatcher::new(
      SerializablePosition {
        line: 0,
        column: Some(10),
        index: None,
      },
      SerializablePosition {
        line: 0,
        column: Some(15),
        index: None,
      },
    );
    assert!(pattern.find_node(cand).is_none(),);
  }

  #[test]
  fn test_multiline_range() {
    let cand = TS::Tsx
      .ast_grep("class A { \n b = () => { \n const c = 1 \n const d = 3 \n return c + d \n } }");
    let cand = cand.root();
    let pattern = RangeMatcher::new(
      SerializablePosition {
        line: 1,
        column: Some(1),
        index: None,
      },
      SerializablePosition {
        line: 5,
        column: Some(2),
        index: None,
      },
    );
    assert!(pattern.find_node(cand).is_some());
  }

  #[test]
  fn test_unicode_range() {
    let cand = TS::Tsx.ast_grep("let a = '🦄'");
    let cand = cand.root();
    let pattern = RangeMatcher::new(
      SerializablePosition {
        line: 0,
        column: Some(8),
        index: None,
      },
      SerializablePosition {
        line: 0,
        column: Some(11),
        index: None,
      },
    );
    let node = pattern.find_node(cand);
    assert!(node.is_some());
    assert_eq!(node.expect("should exist").text(), "'🦄'");
  }

  #[test]
  fn test_range_with_none_start_column() {
    let cand = TS::Tsx.ast_grep("class A { a = 123 }");
    let cand = cand.root();
    let pattern = RangeMatcher::new(
      SerializablePosition {
        line: 0,
        column: None,
        index: None,
      },
      SerializablePosition {
        line: 0,
        column: Some(17),
        index: None,
      },
    );
    // Should match because start column is not checked
    assert!(pattern.find_node(cand).is_some());
  }

  #[test]
  fn test_range_with_none_end_column() {
    let cand = TS::Tsx.ast_grep("class A { a = 123 }");
    let cand = cand.root();
    let pattern = RangeMatcher::new(
      SerializablePosition {
        line: 0,
        column: Some(10),
        index: None,
      },
      SerializablePosition {
        line: 0,
        column: None,
        index: None,
      },
    );
    // Should match because end column is not checked
    assert!(pattern.find_node(cand.clone()).is_some());

    let pattern = RangeMatcher::new(
      SerializablePosition {
        line: 0,
        column: None,
        index: None,
      },
      SerializablePosition {
        line: 0,
        column: None,
        index: None,
      },
    );
    // Should match only by line numbers
    assert!(pattern.find_node(cand).is_some());
  }

  #[test]
  fn test_range_with_none_columns_multiline() {
    let cand = TS::Tsx
      .ast_grep("class A { \n b = () => { \n const c = 1 \n const d = 3 \n return c + d \n } }");
    let cand = cand.root();
    let pattern = RangeMatcher::new(
      SerializablePosition {
        line: 1,
        column: None,
        index: None,
      },
      SerializablePosition {
        line: 5,
        column: None,
        index: None,
      },
    );
    // Should match by line numbers only
    assert!(pattern.find_node(cand).is_some());
  }

  #[test]
  fn test_try_new_invalid_range_with_none_columns() {
    // Even with None columns, invalid line range should fail
    let range = RangeMatcher::try_new(
      SerializablePosition {
        line: 5,
        column: None,
        index: None,
      },
      SerializablePosition {
        line: 3,
        column: None,
        index: None,
      },
    );
    assert!(range.is_err());
  }
}
