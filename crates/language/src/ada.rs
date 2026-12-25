#![cfg(test)]

use super::*;

fn test_match(query: &str, source: &str) {
  use crate::test::test_match_lang;
  test_match_lang(query, source, Ada);
}

fn test_non_match(query: &str, source: &str) {
  use crate::test::test_non_match_lang;
  test_non_match_lang(query, source, Ada);
}

#[test]
fn test_ada_str() {
  test_match("Put_Line($A);", "Put_Line(Msg);");
  test_match("Put_Line(\"123\");", "Put_Line(\"123\");");
  test_non_match("Put_Line(\"123\");", "Put_Line(\"456\");");
  test_non_match("\"123\"", "\"456\"");
}

#[test]
fn test_ada_pattern() {
  // tree-sitter-ada 0.9.2 + expando 'µ'. '$' parses as a GNAT preprocessor
  // identifier, and '_' cannot start an Ada identifier.
  test_match("$A := 0;", "Count := 0;");
  test_match("$A := $B;", "Count := 2;");
  test_match("with $P;", "with Ada.Text_IO;");
  test_match("package $N is end $N;", "package P is end P;");
  test_non_match("$A := 0;", "Count := 1;");
}

#[test]
fn test_ada_multi_capture() {
  test_match("$F($$$ARGS);", "Put_Line(Msg);");
  test_match("if $C then $$$S end if;", "if X > 0 then Y := 1; end if;");
  test_match(
    "procedure $N is begin $$$S end $N;",
    "procedure P is begin X := 1; end P;",
  );
  test_match(
    "package $N is $$$D end $N;",
    "package P is procedure Q; end P;",
  );
  test_match("begin $$$S end;", "begin X := 1; Y := 2; end;");
  test_match(
    "for $I in $R loop $$$S end loop;",
    "for I in 1 .. 10 loop X := I; end loop;",
  );
  test_match(
    "case $A is $$$W end case;",
    "case X is when 1 => null; when others => null; end case;",
  );
}

#[test]
fn test_ada_subprogram() {
  test_match(
    "procedure $N is begin null; end $N;",
    "procedure P is begin null; end P;",
  );
  test_match(
    "function $N return $T is begin return $V; end $N;",
    "function F return Integer is begin return 1; end F;",
  );
}

fn test_replace(src: &str, pattern: &str, replacer: &str) -> String {
  use crate::test::test_replace_lang;
  test_replace_lang(src, pattern, replacer, Ada)
}

#[test]
fn test_ada_replace() {
  let ret = test_replace("Count := 1;", "$A := 1;", "$A := 2;");
  assert_eq!(ret, "Count := 2;");

  let ret = test_replace(
    "procedure P is begin X := 1; end P;",
    "procedure $N is begin $$$S end $N;",
    "procedure $N is begin null; end $N;",
  );
  assert_eq!(ret, "procedure P is begin null; end P;");
}
