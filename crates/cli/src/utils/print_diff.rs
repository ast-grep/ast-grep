use crate::print::ColorArg;

use ansi_term::{Color, Style};
use anyhow::Result;
use similar::{ChangeTag, DiffOp, TextDiff};

use std::cell::LazyCell;
use std::collections::HashSet;
use std::fmt::Display;
use std::io::Write;
use std::ops::Range;

// TODO: use termcolor instead
/// Print diff styles for colored output
#[derive(Default, Clone)]
pub struct DiffStyles {
  pub line_num: Style,
  // diff insert style
  pub insert: Style,
  pub insert_emphasis: Style,
  // diff deletion style
  pub delete: Style,
  pub delete_emphasis: Style,
  pub hunk_header: Style,
  pub select_fix: Style,
}

impl DiffStyles {
  pub fn colored() -> Self {
    static THISTLE1: Color = Color::Fixed(225);
    static SEA_GREEN: Color = Color::Fixed(158);
    static RED: Color = Color::Fixed(161);
    static GREEN: Color = Color::Fixed(35);
    let insert = Style::new().fg(GREEN);
    let delete = Style::new().fg(RED);
    let hunk_header = Style::new().fg(Color::Blue);
    let select_fix = Style::new().underline().bold();
    Self {
      line_num: Style::new().dimmed(),
      insert,
      insert_emphasis: insert.on(SEA_GREEN).bold(),
      delete,
      delete_emphasis: delete.on(THISTLE1).bold(),
      hunk_header,
      select_fix,
    }
  }
  fn no_color() -> Self {
    Self::default()
  }

  pub fn print_diff(
    &self,
    old: &str,
    new: &str,
    writer: &mut impl Write,
    context: usize,
  ) -> Result<()> {
    print_diff(self, old, new, 0, writer, context)
  }

  /// Prints the diff of replacing `range`, which starts at `line`, in `source`.
  /// It compares only the lines around `range`, not the whole file.
  pub fn print_edit(
    &self,
    source: &str,
    range: Range<usize>,
    line: usize,
    replacement: &str,
    writer: &mut impl Write,
    context: usize,
  ) -> Result<()> {
    let start = source[..range.start]
      .rmatch_indices('\n')
      .nth(context)
      .map_or(0, |(i, _)| i + 1);
    let edit_end = source[range.end..]
      .find('\n')
      .map_or(source.len(), |i| range.end + i + 1);
    let before = &source[start..range.start];
    let mut new = format!("{before}{replacement}{}", &source[range.end..edit_end]);
    // The diff moves an edit down while the next line repeats it. Context starts after those lines.
    let edited = LazyCell::new(|| {
      let lines = source[start..edit_end].split_inclusive('\n');
      lines
        .chain(new.split_inclusive('\n'))
        .collect::<HashSet<_>>()
    });
    let rest = source[edit_end..].split_inclusive('\n');
    let repeated = rest.clone().take_while(|l| edited.contains(l)).count();
    let end = edit_end + rest.take(repeated + context).map(str::len).sum::<usize>();
    new.push_str(&source[edit_end..end]);
    let first_line = line - before.matches('\n').count();
    print_diff(self, &source[start..end], &new, first_line, writer, context)
  }
}

impl From<ColorArg> for DiffStyles {
  fn from(color: ColorArg) -> Self {
    if color.should_use_color() {
      Self::colored()
    } else {
      Self::no_color()
    }
  }
}

fn index_display(index: Option<usize>, style: Style, width: usize) -> impl Display {
  let index_str = match index {
    None => format!("{:width$}", ""),
    Some(idx) => format!("{:<width$}", idx + 1), // 0-based index -> 1-based line num
  };
  style.paint(index_str)
}

// TODO: currently diff print context is three lines before/after the match.
// This is suboptimal. We should use function/class as the enclosing scope to print relevant lines. See #155
fn compute_header(group: &[DiffOp], first_line: usize) -> String {
  let old_start = first_line + group[0].old_range().start;
  let new_start = first_line + group[0].new_range().start;
  let (old_len, new_len) = group.iter().fold((0, 0), |(o, n), op| {
    (o + op.old_range().len(), n + op.new_range().len())
  });
  format!("@@ -{old_start},{old_len} +{new_start},{new_len} @@")
}

fn print_diff(
  styles: &DiffStyles,
  old: &str,
  new: &str,
  first_line: usize,
  writer: &mut impl Write,
  context: usize,
) -> Result<()> {
  let diff = TextDiff::from_lines(old, new);
  let width = |end| usize::checked_ilog10(first_line + end).unwrap_or(0) as usize + 1;
  let in_file = |index: Option<usize>| index.map(|i| first_line + i);
  for group in diff.grouped_ops(context) {
    let op = group.last().unwrap();
    let old_width = width(op.old_range().end);
    let new_width = width(op.new_range().end);
    let header = compute_header(&group, first_line);
    writeln!(writer, "{}", styles.hunk_header.paint(header))?;
    for op in group {
      for change in diff.iter_inline_changes(&op) {
        let (sign, s, em, line_num) = match change.tag() {
          ChangeTag::Delete => ("-", styles.delete, styles.delete_emphasis, styles.delete),
          ChangeTag::Insert => ("+", styles.insert, styles.insert_emphasis, styles.insert),
          ChangeTag::Equal => (" ", Style::new(), Style::new(), styles.line_num),
        };
        write!(
          writer,
          "{} {}│{}",
          index_display(in_file(change.old_index()), line_num, old_width),
          index_display(in_file(change.new_index()), line_num, new_width),
          s.paint(sign),
        )?;
        for (emphasized, value) in change.iter_strings_lossy() {
          if emphasized {
            write!(writer, "{}", em.paint(value))?;
          } else {
            write!(writer, "{}", s.paint(value))?;
          }
        }
        if change.missing_newline() {
          writeln!(writer)?;
        }
      }
    }
  }
  Ok(())
}

#[cfg(test)]
mod test {
  use super::*;

  #[test]
  fn test_print_edit_same_as_whole_file_diff() {
    let numbered = (1..=12).map(|i| format!("line {i}\n")).collect::<String>();
    let crlf = numbered.replace('\n', "\r\n");
    let cases = [
      (numbered.as_str(), "line 1\n"),
      (&numbered, "line 9\nline 10"),
      (numbered.trim_end(), "line 12"),
      (&crlf, "line 9"),
      // the diff moves the edit past the empty lines
      ("a\nedit\n\n\n\n\n\nb\nc\nd\ne\n", "edit"),
      // or past copies of the removed lines
      ("a\nb\na\nb\na\nb\na\nb\na\nb\nc\nd\ne\n", "a\nb\n"),
    ];
    let styles = DiffStyles::no_color();
    for (source, old) in cases {
      let start = source.find(old).unwrap();
      let range = start..start + old.len();
      let line = source[..start].matches('\n').count();
      for replacement in ["", "new", "\n\nnew\n", &format!("{old}\n{old}")] {
        let new = source.replacen(old, replacement, 1);
        let (mut whole, mut edit) = (vec![], vec![]);
        styles.print_diff(source, &new, &mut whole, 3).unwrap();
        styles
          .print_edit(source, range.clone(), line, replacement, &mut edit, 3)
          .unwrap();
        let whole = String::from_utf8(whole).unwrap();
        assert_eq!(String::from_utf8(edit).unwrap(), whole);
      }
    }
  }
}
