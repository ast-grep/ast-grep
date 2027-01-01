use super::NodeMatch;
use ast_grep_core::tree_sitter::DisplayContext;

/// merging overlapping/adjacent matches
/// adjacent matches: matches that starts or ends on the same line
pub struct MatchMerger<'a> {
  pub last_start_line: usize,
  pub last_end_line: usize,
  pub last_trailing: &'a str,
  pub last_end_offset: usize,
  pub context: (u16, u16),
}

impl<'a> MatchMerger<'a> {
  /// `end` is the byte offset where the displayed match ends, see `Matcher::get_match_len`.
  pub fn new(nm: &NodeMatch<'a>, end: usize, (before, after): (u16, u16)) -> Self {
    let display = nm.display_context_until(end, before as usize, after as usize);
    let last_start_line = display.start_line + 1;
    let last_end_line = end_line(nm, end, &display) + 1;
    let last_trailing = display.trailing;
    Self {
      last_start_line,
      last_end_line,
      last_end_offset: end,
      last_trailing,
      context: (before, after),
    }
  }

  // merge non-overlapping matches but start/end on the same line
  // `display` must be `self.display(nm, end)`
  pub fn merge_adjacent(
    &mut self,
    nm: &NodeMatch<'a>,
    end: usize,
    display: &DisplayContext<'a>,
  ) -> Option<usize> {
    let start_line = display.start_line;
    if start_line <= self.last_end_line + self.context.1 as usize {
      let last_end_offset = self.last_end_offset;
      self.last_end_line = end_line(nm, end, display) + 1;
      self.last_end_offset = end;
      self.last_trailing = display.trailing;
      Some(last_end_offset)
    } else {
      None
    }
  }

  // `display` must be `self.display(nm, end)`
  pub fn conclude_match(&mut self, nm: &NodeMatch<'a>, end: usize, display: &DisplayContext<'a>) {
    self.last_start_line = display.start_line + 1;
    self.last_end_line = end_line(nm, end, display) + 1;
    self.last_trailing = display.trailing;
    self.last_end_offset = end;
  }

  #[inline]
  pub fn check_overlapping(&self, nm: &NodeMatch<'a>) -> bool {
    // merge overlapping matches.
    // N.B. range.start == last_end_offset does not mean overlapping
    // N.B. a nested match can end after last_end_offset if the last match
    // does not display its whole node, so we cannot assert range.end here.
    nm.range().start < self.last_end_offset
  }

  /// display `nm` with its matched content ending at byte offset `end`
  pub fn display(&self, nm: &NodeMatch<'a>, end: usize) -> DisplayContext<'a> {
    let (before, after) = self.context;
    nm.display_context_until(end, before as usize, after as usize)
  }
}

/// zero-based line of the byte offset `end` inside the node of `nm`
fn end_line(nm: &NodeMatch, end: usize, display: &DisplayContext) -> usize {
  if end == nm.range().end {
    return nm.end_pos().line();
  }
  nm.start_pos().line() + display.matched.matches('\n').count()
}
