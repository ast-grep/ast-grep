use super::Trans;
use super::rewrite::Rewrite;
use super::trans::{Convert, Replace, Substring};
use crate::from_str as yaml_from_str;
use regex::Regex;
use std::str::FromStr;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ParseTransError {
  #[error("`{0}` has syntax error.")]
  Syntax(String),
  #[error("`{0}` is not a valid transformation.")]
  InvalidTransform(String),
  #[error("`{0}` is not a valid argument.")]
  InvalidArg(String),
  #[error("Argument `{0}` is required.")]
  RequiredArg(&'static str),
  #[error("Invalid argument value.")]
  ArgValue(#[from] Box<serde_saphyr::Error>),
  #[error("Invalid regex.")]
  Regex(#[from] regex::Error),
}

impl From<serde_saphyr::Error> for ParseTransError {
  fn from(error: serde_saphyr::Error) -> Self {
    Self::ArgValue(Box::new(error))
  }
}

impl FromStr for Trans<String> {
  type Err = ParseTransError;

  fn from_str(s: &str) -> Result<Self, Self::Err> {
    let decomposed = decompose_str(s)?;
    let trans = match decomposed.func {
      "convert" => Trans::Convert(to_convert(decomposed)?),
      "replace" => Trans::Replace(to_replace(decomposed)?),
      "substring" => Trans::Substring(to_substring(decomposed)?),
      "rewrite" => Trans::Rewrite(to_rewrite(decomposed)?),
      invalid => return Err(ParseTransError::InvalidTransform(invalid.to_string())),
    };
    Ok(trans)
  }
}

struct DecomposedTransString<'a> {
  func: &'a str,
  source: &'a str,
  args: Vec<(&'a str, &'a str)>,
}

fn decompose_str(input: &str) -> Result<DecomposedTransString<'_>, ParseTransError> {
  let error = || ParseTransError::Syntax(input.to_string());
  let input = input.trim();
  let (func, rest) = input.split_once('(').ok_or_else(error)?;
  let func = func.trim();
  // only strip the closing paren of the call, an argument may end with `)` too
  let rest = rest.strip_suffix(')').unwrap_or(rest);
  let (source, rest) = rest.split_once(',').ok_or_else(error)?;
  let source = source.trim();
  let args = decompose_args(rest.trim()).ok_or_else(error)?;
  Ok(DecomposedTransString { func, source, args })
}

fn decompose_args(mut rest: &str) -> Option<Vec<(&str, &str)>> {
  let mut args = Vec::new();
  while !rest.is_empty() {
    let (key, next) = rest.split_once('=')?;
    let next = next.trim_start();
    let val_len = if next.starts_with(['\'', '"', '[']) {
      match next.as_bytes()[0] {
        b'[' => next[1..].find(']')? + 2,
        quote => closing_quote(next, quote)? + 1,
      }
    } else {
      // an unquoted value runs to the next comma; an empty one
      // (`by=)` or `by=, ...`) is a syntax error, not a panic
      let len = next.find(',').unwrap_or(next.len());
      if len == 0 {
        return None;
      }
      len
    };
    let (val, next) = next.split_at(val_len);
    // value should not be trimmed
    args.push((key.trim(), val));
    rest = next.trim_start().trim_start_matches(',').trim();
  }
  Some(args)
}

/// Index of the quote that closes `s`, skipping YAML escapes (`\x` in "...", `''` in '...').
fn closing_quote(s: &str, quote: u8) -> Option<usize> {
  let bytes = s.as_bytes();
  let mut i = 1;
  while i < bytes.len() {
    match bytes[i] {
      b'\\' if quote == b'"' => i += 2,
      b'\'' if quote == b'\'' && bytes.get(i + 1) == Some(&b'\'') => i += 2,
      b if b == quote => return Some(i),
      _ => i += 1,
    }
  }
  None
}

fn to_convert(decomposed: DecomposedTransString) -> Result<Convert<String>, ParseTransError> {
  debug_assert_eq!(decomposed.func, "convert");
  let mut to_case = None;
  let mut separated_by = None;
  for (key, value) in decomposed.args {
    match key {
      "toCase" => to_case = Some(value),
      "separatedBy" => separated_by = Some(value),
      _ => return Err(ParseTransError::InvalidArg(key.to_string())),
    }
  }
  let to_case = to_case.ok_or(ParseTransError::RequiredArg("to_case"))?;
  let to_case = yaml_from_str(to_case)?;
  let separated_by = separated_by.map(yaml_from_str).transpose()?;
  Ok(Convert {
    source: decomposed.source.to_string(),
    to_case,
    separated_by,
  })
}

fn to_replace(decomposed: DecomposedTransString) -> Result<Replace<String>, ParseTransError> {
  debug_assert_eq!(decomposed.func, "replace");
  let mut replace = None;
  let mut by = None;
  let mut first_only = false;
  for (key, value) in decomposed.args {
    match key {
      "replace" => replace = Some(value),
      "by" => by = Some(value),
      "firstOnly" => first_only = yaml_from_str(value)?,
      _ => return Err(ParseTransError::InvalidArg(key.to_string())),
    }
  }
  let replace = replace.ok_or(ParseTransError::RequiredArg("replace"))?;
  let by = by.ok_or(ParseTransError::RequiredArg("by"))?;
  let replace: String = yaml_from_str(replace)?;
  Ok(Replace {
    source: decomposed.source.to_string(),
    replace: Regex::new(&replace)?,
    by: yaml_from_str(by)?,
    first_only,
  })
}
fn to_substring(decomposed: DecomposedTransString) -> Result<Substring<String>, ParseTransError> {
  debug_assert_eq!(decomposed.func, "substring");
  let mut start_char = None;
  let mut end_char = None;
  for (key, value) in decomposed.args {
    match key {
      "startChar" => start_char = Some(value),
      "endChar" => end_char = Some(value),
      _ => return Err(ParseTransError::InvalidArg(key.to_string())),
    }
  }
  let start_char = start_char.map(yaml_from_str).transpose()?;
  let end_char = end_char.map(yaml_from_str).transpose()?;
  Ok(Substring {
    source: decomposed.source.to_string(),
    start_char,
    end_char,
  })
}
fn to_rewrite(decomposed: DecomposedTransString) -> Result<Rewrite<String>, ParseTransError> {
  debug_assert_eq!(decomposed.func, "rewrite");
  let mut rewriters = None;
  let mut join_by = None;
  for (key, value) in decomposed.args {
    match key {
      "rewriters" => rewriters = Some(value),
      "joinBy" => join_by = Some(value),
      _ => return Err(ParseTransError::InvalidArg(key.to_string())),
    }
  }
  let rewriters = rewriters.ok_or(ParseTransError::RequiredArg("rewriters"))?;
  let rewriters = yaml_from_str(rewriters)?;
  Ok(Rewrite {
    source: decomposed.source.to_string(),
    rewriters,
    join_by: join_by.map(yaml_from_str).transpose()?,
  })
}

#[cfg(test)]
mod test {
  use crate::transform::string_case::StringCase;

  use super::*;

  #[test]
  fn test_decompose_str() {
    let input = "substring($A, startChar=1, endChar=2)";
    let decomposed = decompose_str(input).expect("should parse");
    assert_eq!(decomposed.func, "substring");
    assert_eq!(decomposed.source, "$A");
    assert_eq!(decomposed.args.len(), 2);
    assert_eq!(decomposed.args[0], ("startChar", "1"));
    assert_eq!(decomposed.args[1], ("endChar", "2"));
  }
  const SUBSTRING_CASE: &str = "substring($A, startChar=1, endChar=2)";
  const REPLACE_CASE: &str = "replace($A, replace= ^.+, by=', ')";
  const CONVERT_CASE: &str = "convert($A, toCase=camelCase, separatedBy=[underscore, dash])";
  const REWRITE_CASE: &str = "rewrite($A, rewriters=[rule1, rule2], joinBy = ',,,,')";

  #[test]
  fn test_decompose_cases() {
    let cases = [SUBSTRING_CASE, REPLACE_CASE, CONVERT_CASE, REWRITE_CASE];
    for case in cases {
      let decomposed = decompose_str(case).expect("should parse");
      match decomposed.func {
        "convert" => assert_eq!(decomposed.args.len(), 2),
        "replace" => assert_eq!(decomposed.args.len(), 2),
        "substring" => assert_eq!(decomposed.args.len(), 2),
        "rewrite" => assert_eq!(decomposed.args.len(), 2),
        _ => panic!("Unexpected function: {}", decomposed.func),
      }
    }
  }

  #[test]
  fn test_valid_transform() {
    let cases = [
      "convert($A, toCase=camelCase, separatedBy=[])",
      "replace($A, replace= ^.+, by =  '[')",
      "substring(   $A, startChar=1)",
      "substring(  $A,)",
      "rewrite($A, rewriters=[rule1, rule2])",
    ];
    for case in cases {
      Trans::from_str(case).expect("should parse convert");
    }
  }

  #[test]
  fn test_string_form_rejects_unknown_args() {
    let trans = Trans::from_str("substring($A, endchar=-1)");
    assert!(matches!(trans, Err(ParseTransError::InvalidArg(_))));
  }

  #[test]
  fn test_parse_convert() {
    let convert = Trans::from_str(CONVERT_CASE).expect("should parse convert");
    let Trans::Convert(convert) = convert else {
      panic!("Expected Convert transformation");
    };
    assert_eq!(convert.source, "$A");
    assert_eq!(convert.separated_by.map(|v| v.len()), Some(2));
    assert!(matches!(convert.to_case, StringCase::CamelCase));
  }

  #[test]
  fn test_parse_replace() {
    let replace = Trans::from_str(REPLACE_CASE).expect("should parse replace");
    let Trans::Replace(replace) = replace else {
      panic!("Expected Replace transformation");
    };
    assert_eq!(replace.source, "$A");
    assert_eq!(replace.replace.as_str(), "^.+");
    assert_eq!(replace.by, ", ");
    assert!(!replace.first_only);
  }

  #[test]
  fn test_parse_replace_first_only() {
    let trans = Trans::from_str("replace($A, replace=x, by=y, firstOnly=true)").unwrap();
    let Trans::Replace(replace) = trans else {
      panic!("Expected Replace transformation");
    };
    assert!(replace.first_only);
  }

  #[test]
  fn test_parse_substring() {
    let substring = Trans::from_str(SUBSTRING_CASE).expect("should parse substring");
    let Trans::Substring(substring) = substring else {
      panic!("Expected Substring transformation");
    };
    assert_eq!(substring.source, "$A");
    assert_eq!(substring.start_char, Some(1));
    assert_eq!(substring.end_char, Some(2));
  }

  #[test]
  fn test_trailing_paren_in_last_arg() {
    let replace = |s: &str| match Trans::from_str(s).expect("should parse") {
      Trans::Replace(r) => (r.replace.as_str().to_string(), r.by),
      _ => panic!("Expected Replace transformation"),
    };
    let (_, by) = replace("replace($A, replace=.+, by=foo())");
    assert_eq!(by, "foo()");
    let (_, by) = replace("replace($A, replace=^(.*)$, by=wrap($1))");
    assert_eq!(by, "wrap($1)");
    let (regex, _) = replace("replace($A, by=x, replace=(\\w+))");
    assert_eq!(regex, "(\\w+)");
    // only one closing paren belongs to the call
    assert!(Trans::from_str("substring($A, startChar=1))").is_err());
  }

  fn replace_by(s: &str) -> String {
    match Trans::from_str(s).expect("should parse") {
      Trans::Replace(r) => r.by,
      _ => panic!("Expected Replace transformation"),
    }
  }

  #[test]
  fn test_escaped_double_quote_in_arg() {
    let by = replace_by(r#"replace($A, replace=x, by="say \"hi\"")"#);
    assert_eq!(by, r#"say "hi""#);
    assert_eq!(replace_by(r#"replace($A, by="a\\", replace=x)"#), r"a\");
  }

  #[test]
  fn test_escaped_single_quote_in_arg() {
    assert_eq!(replace_by("replace($A, by='it''s', replace=x)"), "it's");
    assert_eq!(replace_by(r"replace($A, by='a\', replace=x)"), r"a\");
  }

  #[test]
  fn test_other_quote_in_quoted_arg() {
    assert_eq!(replace_by(r#"replace($A, replace=x, by="it's")"#), "it's");
    let by = replace_by(r#"replace($A, replace=x, by='say "hi"')"#);
    assert_eq!(by, r#"say "hi""#);
  }

  #[test]
  fn test_empty_arg_value_is_syntax_error() {
    // An unquoted empty value used to underflow in `decompose_args`
    // and panic instead of reporting a syntax error.
    for case in [
      "replace($A, replace=x, by=)",
      "replace($A, replace=, by=y)",
      "replace($A, replace=x, by= )",
      "substring($A, startChar=)",
      "convert($A, toCase=camelCase, separatedBy=)",
      "rewrite($A, rewriters=[rule1], joinBy=)",
    ] {
      assert!(
        matches!(Trans::from_str(case), Err(ParseTransError::Syntax(_))),
        "{case}"
      );
    }
    // A quoted empty value is still a valid empty string.
    assert_eq!(replace_by("replace($A, replace=x, by='')"), "");
  }

  #[test]
  fn test_parse_rewrite() {
    let rewrite = Trans::from_str(REWRITE_CASE).expect("should parse rewrite");
    let Trans::Rewrite(rewrite) = rewrite else {
      panic!("Expected Rewrite transformation");
    };
    assert_eq!(rewrite.source, "$A");
    assert_eq!(
      rewrite.rewriters,
      vec!["rule1".to_owned(), "rule2".to_owned()]
    );
    assert_eq!(rewrite.join_by, Some(",,,,".into()));
  }
}
