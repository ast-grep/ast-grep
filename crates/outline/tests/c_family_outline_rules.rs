use ast_grep_language::SupportLang;

#[allow(dead_code)]
mod common;

#[test]
fn csharp_rules_parse_and_extract_dotnet_shapes() {
  const RULES: &str = include_str!("../src/default_rules/csharp.yml");
  common::assert_outline_snapshot(
    SupportLang::CSharp,
    RULES,
    r#"
using System;
namespace Demo.Core;
public interface IService { void Run(); }
public class Parser { private int count; public Parser(int count) { this.count = count; } public string Parse(string input) { return input; } }
public enum Mode { Fast, Slow }
"#,
    r#"
- Module import private System
- Interface item exported IService
  - Method public Run
- Class item exported Parser
  - Field private count
  - Constructor public Parser
  - Method public Parse
- Enum item exported Mode
  - EnumMember public Fast
  - EnumMember public Slow
"#,
  );
}

#[test]
fn csharp_rules_extract_multiline_member_signatures() {
  const RULES: &str = include_str!("../src/default_rules/csharp.yml");
  common::assert_outline_signature_snapshot(
    SupportLang::CSharp,
    RULES,
    r#"
public interface IDispatcher
{
    Task DispatchAsync(
        Command command,
        CancellationToken cancellationToken
    );
}

public class CommandDispatcher
{
    public CommandDispatcher(
        IService service
    )
    {
        this.service = service;
    }

    public async Task DispatchAsync(
        Command command,
        CancellationToken cancellationToken
    )
    {
        await Task.CompletedTask;
    }
}
"#,
    r#"
- Interface item exported IDispatcher | public interface IDispatcher
  - Method public DispatchAsync | Task DispatchAsync(Command command, CancellationToken cancellationToken)
- Class item exported CommandDispatcher | public class CommandDispatcher
  - Constructor public CommandDispatcher | public CommandDispatcher(IService service)
  - Method public DispatchAsync | public async Task DispatchAsync(Command command, CancellationToken cancellationToken)
"#,
  );
}

#[test]
fn c_rules_parse_and_extract_native_shapes() {
  const RULES: &str = include_str!("../src/default_rules/c.yml");
  common::assert_outline_snapshot(
    SupportLang::C,
    RULES,
    r#"
#include <stdio.h>
typedef struct Config { int value; int *ptr; int items[4]; } Config;
enum Mode { Fast, Slow };
int count;
int counter = 0;
int *base;
int table[10];
int helper(int value) { return value; }
"#,
    r#"
- Module import private <stdio.h>
- Struct item exported Config
  - Field public value
  - Field public ptr
  - Field public items
- Enum item exported Mode
  - EnumMember public Fast
  - EnumMember public Slow
- Variable item exported count
- Variable item exported counter
- Variable item exported base
- Variable item exported table
- Function item exported helper
"#,
  );
}

#[test]
fn c_rules_name_anonymous_types_by_their_typedef() {
  const RULES: &str = include_str!("../src/default_rules/c.yml");
  common::assert_outline_snapshot(
    SupportLang::C,
    RULES,
    r#"
typedef struct { int x; int y; } Point, *PointRef;
typedef struct { int *data; } *Handle;
typedef union { int i; float f; } Number;
typedef enum { Red, Green } Color;
typedef struct Node { struct Node *next; } NodeAlias;
typedef unsigned int uint;
"#,
    r#"
- Struct item exported Point
  - Field public x
  - Field public y
- Struct item exported Handle
  - Field public data
- Struct item exported Number
  - Field public i
  - Field public f
- Enum item exported Color
  - EnumMember public Red
  - EnumMember public Green
- Struct item exported Node
  - Field public next
"#,
  );
}

#[test]
fn c_typedef_members_exclude_declarator_types() {
  common::assert_outline_snapshot(
    SupportLang::C,
    include_str!("../src/default_rules/c.yml"),
    "typedef struct { int x; } Items[sizeof(struct { int y; })];
     typedef enum { A } Values[sizeof(enum { B })];",
    "- Struct item exported Items
  - Field public x
- Enum item exported Values
  - EnumMember public A",
  );
}

#[test]
fn c_typedef_signature_keeps_the_alias() {
  common::assert_outline_signature_snapshot(
    SupportLang::C,
    include_str!("../src/default_rules/c.yml"),
    "typedef struct { enum Mode mode; } Container;",
    "- Struct item exported Container | typedef struct { enum Mode mode; } Container;
  - Field public mode | enum Mode mode;",
  );
}

#[test]
fn c_nested_enums_survive_struct_filtering() {
  use ast_grep_language::LanguageExt;
  use ast_grep_outline::{
    combined_extractor::CombinedExtractors, extractor::parse_outline_rules, model::SymbolType,
    options::OutlineExtractorOptions,
  };
  const RULES: &str = include_str!("../src/default_rules/c.yml");
  for source in [
    "typedef struct { enum Mode { A, B } mode; } Container;",
    "struct Container { enum Mode { A, B } mode; };",
    "typedef union { enum Mode { A, B } mode; } Container;",
  ] {
    common::assert_outline_snapshot(
      SupportLang::C,
      RULES,
      source,
      "- Struct item exported Container
  - Field public mode
- Enum item exported Mode
  - EnumMember public A
  - EnumMember public B",
    );
    let options = OutlineExtractorOptions {
      symbol_types: Some(vec![SymbolType::Enum]),
      ..Default::default()
    };
    let combined = CombinedExtractors::try_from_rules(
      parse_outline_rules::<SupportLang>(RULES).unwrap(),
      options,
      &Default::default(),
    )
    .unwrap();
    let grep = SupportLang::C.ast_grep(source);
    let items = combined.extract(grep.root()).collect::<Vec<_>>();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].entry.name, "Mode");
    let names: Vec<_> = items[0]
      .members
      .iter()
      .map(|m| m.entry.name.as_ref())
      .collect();
    assert_eq!(names, ["A", "B"]);
  }
}

#[test]
fn cpp_rules_parse_and_extract_native_shapes() {
  const RULES: &str = include_str!("../src/default_rules/cpp.yml");
  common::assert_outline_snapshot(
    SupportLang::Cpp,
    RULES,
    r#"
#include <vector>
namespace demo {
class Parser { public: Parser(); int parse(const char* input); private: int count; int *ptr; int items[4]; };
struct Config { int value; };
enum Mode { Fast, Slow };
int helper(int value) { return value; }
}
"#,
    r#"
- Module import private <vector>
- Class item exported Parser
  - Constructor private Parser
  - Method private parse
  - Field private count
  - Field private ptr
  - Field private items
- Struct item exported Config
  - Field private value
- Enum item exported Mode
  - EnumMember public Fast
  - EnumMember public Slow
- Function item exported helper
"#,
  );
}

#[test]
fn c_rules_extract_functions_returning_pointers() {
  const RULES: &str = include_str!("../src/default_rules/c.yml");
  common::assert_outline_snapshot(
    SupportLang::C,
    RULES,
    r#"
char *name(void) { char *local(void); return 0; }
char **names(int (*callback)(void)) { return 0; }
int (*handler(int id))(int) { return 0; }
int *((*factory(void)))(int) { return 0; }
int (max)(int a, int b) { return a; }
void *(*hook)(int);
"#,
    r#"
- Function item exported name
- Function item exported names
- Function item exported handler
- Function item exported factory
- Function item exported (max)
- Variable item exported hook
"#,
  );
}

#[test]
fn cpp_rules_extract_functions_returning_pointers_and_references() {
  const RULES: &str = include_str!("../src/default_rules/cpp.yml");
  common::assert_outline_snapshot(
    SupportLang::Cpp,
    RULES,
    r#"
int *pointer() { return 0; }
const int &Parser::reference() const { int *local(); return count; }
int *(&factory())(int) { return target; }
class Parser { int *next(); Parser &operator=(const Parser &); int *ptr; int &ref; int (*callback)(int); void *(*alloc)(int); };
int *((*nested()))(int) { return 0; }
struct Mixed { int *(&make())(int); void *(*hook)(int inner()); int *((*cb))(int); int (__stdcall *proc)(int); int *(((*deep())))(int); };
int *(X::*member())(int) { return &X::target; }
int (X::plain)(int a) { return a; }
struct Members { int *(X::*get())(int); int (X::*ptr)(int); };
struct Siblings { int *a, *f(); int *g(), *b; int *h(), *i(); int c, j(); };
int *(X<void()>::*templated())(int) { return nullptr; }
int (X /*::* */ ::commented)(int a) { return a; }
struct Nested { int *(X<void()>::*get())(int); int *arr[sizeof([] { int hidden(); return 1; }())]; int *(*table)[2]; int *(*rows())[2]; };
"#,
    r#"
- Function item exported pointer
- Function item exported Parser::reference
- Function item exported factory
- Class item exported Parser
  - Method private next
  - Method private operator=
  - Field private ptr
  - Field private ref
  - Field private callback
  - Field private alloc
- Function item exported nested
- Struct item exported Mixed
  - Method private make
  - Field private hook
  - Field private cb
  - Field private proc
  - Method private deep
- Function item exported member
- Function item exported (X::plain)
- Struct item exported Members
  - Method private get
  - Field private ptr
- Struct item exported Siblings
  - Field private a
  - Field private b
  - Method private h
  - Method private j
- Function item exported templated
- Function item exported (X /*::* */ ::commented)
- Struct item exported Nested
  - Method private get
  - Field private arr
  - Field private table
  - Method private rows
"#,
  );
}

#[test]
fn cpp_rules_extract_inline_method_definitions() {
  const RULES: &str = include_str!("../src/default_rules/cpp.yml");
  common::assert_outline_snapshot(
    SupportLang::Cpp,
    RULES,
    r#"
struct Node {
  Node() {}
  ~Node() {}
  Node *next() { return this; }
  const Node &self() const { return *this; }
  int (*callback())(int) { return nullptr; }
  friend Node *lookup(Node &n) { return &n; }
};
class Counter {
  int value() const { return 0; }
};
"#,
    r#"
- Struct item exported Node
  - Method private next
  - Method private self
  - Method private callback
- Class item exported Counter
  - Method private value
"#,
  );
}
