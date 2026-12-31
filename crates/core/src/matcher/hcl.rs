use crate::Language;
use crate::meta_var::MetaVariable;
use crate::{Doc, Node};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
  Ident,
  String,
  Newline,
  Punct,
  Heredoc,
}

#[derive(Clone, Copy, Debug)]
struct Token<'a> {
  kind: Kind,
  start: usize,
  end: usize,
  text: &'a str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
  Root,
  Block,
  Other,
}

// Recognize the HCL grammar through forwarded Language methods so that CLI,
// bindings, and dynamically registered HCL parsers behave consistently.
pub(super) fn is_hcl(lang: &impl Language) -> bool {
  [
    "config_file",
    "block_start",
    "block_end",
    "object_start",
    "object_end",
    "quoted_template_start",
    "heredoc_template",
    "attribute",
    "body",
    "block",
  ]
  .iter()
  .all(|kind| lang.kind_to_id(kind) != 0)
}

fn is_word(c: char, expando: char) -> bool {
  c.is_alphanumeric() || c == '_' || c == expando || c == '$'
}

fn tokens(src: &str, expando: char) -> Vec<Token<'_>> {
  let mut out = Vec::new();
  let mut i = 0;
  while i < src.len() {
    let rest = &src[i..];
    let c = rest.chars().next().unwrap();
    let start = i;
    let mut kind = Kind::Punct;

    if c == '\n' || c == '\r' {
      i += c.len_utf8();
      kind = Kind::Newline;
    } else if c.is_whitespace() {
      i += c.len_utf8();
      continue;
    } else if rest.starts_with('#') || rest.starts_with("//") {
      i += rest.find('\n').unwrap_or(rest.len());
      continue;
    } else if let Some(comment) = rest.strip_prefix("/*") {
      let end = comment.find("*/").map_or(rest.len(), |n| n + 4);
      i += end;
      if rest[..end].contains('\n') {
        out.push(Token {
          kind: Kind::Newline,
          start,
          end: i,
          text: &src[start..i],
        });
      }
      continue;
    } else if c == '"' {
      kind = Kind::String;
      i += 1;
      while i < src.len() {
        let d = src[i..].chars().next().unwrap();
        i += d.len_utf8();
        if d == '\\' && i < src.len() {
          i += src[i..].chars().next().unwrap().len_utf8();
        } else if d == '"' {
          break;
        }
      }
    } else if let Some(len) = heredoc_len(rest) {
      kind = Kind::Heredoc;
      i += len;
    } else if is_word(c, expando) {
      kind = Kind::Ident;
      i += c.len_utf8();
      while i < src.len() {
        let d = src[i..].chars().next().unwrap();
        if is_word(d, expando) {
          i += d.len_utf8();
        } else if d == '-' || src[i..].starts_with("::") {
          // Hyphens and :: are part of HCL identifiers, unlike metavariables.
          if d == '-' {
            i += 1;
          } else {
            i += 2;
          }
        } else {
          break;
        }
      }
    } else {
      i += c.len_utf8();
    }
    out.push(Token {
      kind,
      start,
      end: i,
      text: &src[start..i],
    });
  }
  out
}

fn heredoc_len(rest: &str) -> Option<usize> {
  let after = rest.strip_prefix("<<")?;
  let after = after.strip_prefix('-').unwrap_or(after);
  let line_end = after.find('\n')?;
  let marker = after[..line_end].trim();
  if marker.is_empty()
    || !marker
      .chars()
      .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
  {
    return None;
  }
  let mut offset = rest.len() - after.len() + line_end + 1;
  while offset < rest.len() {
    let end = rest[offset..].find('\n').map_or(rest.len(), |n| offset + n);
    if rest[offset..end].trim() == marker {
      return Some(end);
    }
    offset = end + 1;
  }
  Some(rest.len())
}

fn is_multi<L: Language>(lang: &L, token: Token<'_>) -> bool {
  token.kind == Kind::Ident
    && matches!(
      lang.extract_meta_var(token.text),
      Some(MetaVariable::MultiCapture(_) | MetaVariable::Multiple)
    )
}

fn opens_block(ts: &[Token<'_>], index: usize, context: Context) -> bool {
  if context == Context::Other {
    return false;
  }
  let mut start = index;
  while start > 0 && matches!(ts[start - 1].kind, Kind::Ident | Kind::String) {
    start -= 1;
  }
  if start == index || ts[start].kind != Kind::Ident {
    return false;
  }
  start == 0 || ts[start - 1].kind == Kind::Newline || matches!(ts[start - 1].text, "{" | "}")
}

pub(super) struct Rewrite {
  pub source: String,
  pub marker: String,
}

pub(super) fn rewrite<L: Language>(lang: &L, src: &str) -> Option<Rewrite> {
  if !is_hcl(lang) {
    return None;
  }
  let expando = lang.expando_char();
  let ellipsis: String = std::iter::repeat_n(expando, 3).collect();
  if !src.contains(&ellipsis) {
    return None;
  }

  let ts = tokens(src, expando);
  let mut marker = String::from("astgrep_hcl_body_wildcard");
  while src.contains(&marker) {
    marker.push('_');
  }

  let mut stack = vec![Context::Root];
  let mut source = String::with_capacity(src.len());
  let mut copied = 0;
  for (i, &t) in ts.iter().enumerate() {
    let context = *stack.last().unwrap();
    if context == Context::Block && is_multi(lang, t) {
      let prev = ts[..i].iter().rev().find(|p| p.kind != Kind::Newline);
      let starts_element =
        prev.is_none_or(|p| p.kind != Kind::Punct || matches!(p.text, "{" | "}" | ")" | "]"));

      let mut next = i + 1;
      while next < ts.len() && matches!(ts[next].kind, Kind::Ident | Kind::String) {
        next += 1;
      }
      let explicit_block = next < ts.len() && ts[next].text == "{";
      let following = ts.get(i + 1);
      let ends_element = following.is_none_or(|n| {
        matches!(n.kind, Kind::Ident | Kind::Newline) || (n.kind == Kind::Punct && n.text == "}")
      });

      // A preceding multiline expression may end a statement with a heredoc
      // or a closing delimiter. Operators and separators remain expression
      // context and must not turn the following metavariable into a body item.
      if starts_element && ends_element && !explicit_block {
        source.push_str(&src[copied..t.start]);
        source.push('\n');
        source.push_str(t.text);
        source.push_str(" = ");
        source.push_str(&marker);
        source.push('\n');
        copied = t.end;
      }
    }

    if t.kind == Kind::Punct {
      match t.text {
        "{" => stack.push(if opens_block(&ts, i, context) {
          Context::Block
        } else {
          Context::Other
        }),
        "[" | "(" => stack.push(Context::Other),
        "}" | "]" | ")" if stack.len() > 1 => {
          stack.pop();
        }
        _ => {}
      }
    }
  }
  if copied == 0 {
    return None;
  }
  source.push_str(&src[copied..]);
  Some(Rewrite { source, marker })
}

pub(super) fn extract<D: Doc>(node: &Node<'_, D>, marker: Option<&str>) -> Option<MetaVariable> {
  let marker = marker?;
  if node.kind() != "attribute" {
    return None;
  }
  let children: Vec<_> = node.children().filter(|c| !c.is_extra()).collect();
  if children.len() != 3
    || children[0].kind() != "identifier"
    || children[1].text() != "="
    || children[2].text() != marker
  {
    return None;
  }
  let parent = node.parent()?;
  if parent.kind() != "body" || parent.parent()?.kind() != "block" {
    return None;
  }
  match node.lang().extract_meta_var(&children[0].text()) {
    Some(m @ (MetaVariable::MultiCapture(_) | MetaVariable::Multiple)) => Some(m),
    _ => None,
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::matcher::{Pattern, PatternBuilder, PatternError};

  #[derive(Clone)]
  struct TestHcl;

  impl Language for TestHcl {
    fn expando_char(&self) -> char {
      'µ'
    }
    fn kind_to_id(&self, _kind: &str) -> u16 {
      1
    }
    fn field_to_id(&self, _field: &str) -> Option<u16> {
      None
    }
    fn build_pattern(&self, _builder: &PatternBuilder) -> Result<Pattern, PatternError> {
      unreachable!()
    }
  }

  #[test]
  fn test_rewrite_only_hcl_block_body_wildcards() {
    let unchanged = [
      "x = { µµµA }",
      "x = [µµµA]",
      "a { x = \"{ µµµA }\" }",
      "a {\n # µµµA\n // µµµB\n /* µµµC */\n}",
      "a {\n x = <<-EOT\n µµµA\n }\n EOT\n}",
      "a { µµµA {} }",
      "a { µµµA = 1 }",
      "a { x = µµµA }",
    ];
    for src in unchanged {
      assert!(rewrite(&TestHcl, src).is_none(), "{src}");
    }
    let src = "a { µµµA\n x = astgrep_hcl_body_wildcard }";
    let rewritten = rewrite(&TestHcl, src).unwrap();
    assert_eq!(rewritten.marker, "astgrep_hcl_body_wildcard_");
    assert!(rewritten.source.contains("x = astgrep_hcl_body_wildcard }"));
  }
}
