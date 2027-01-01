//! Bundled outline extractor rules.
//!
//! Built-ins use the same YAML schema as user-provided `--outline-rules`
//! files. Keeping them data-driven preserves the same loading and execution path
//! for built-in and custom languages.

pub const DEFAULT_OUTLINE_RULES: &str = concat!(
  include_str!("default_rules/rust.yml"),
  "\n---\n",
  include_str!("default_rules/typescript.yml"),
  "\n---\n",
  include_str!("default_rules/javascript.yml"),
  "\n---\n",
  include_str!("default_rules/python.yml"),
  "\n---\n",
  include_str!("default_rules/go.yml"),
  "\n---\n",
  include_str!("default_rules/kotlin.yml"),
  "\n---\n",
  include_str!("default_rules/java.yml"),
  "\n---\n",
  include_str!("default_rules/swift.yml"),
  "\n---\n",
  include_str!("default_rules/csharp.yml"),
  "\n---\n",
  include_str!("default_rules/cpp.yml"),
  "\n---\n",
  include_str!("default_rules/c.yml"),
  "\n---\n",
  include_str!("default_rules/ruby.yml"),
  "\n---\n",
  include_str!("default_rules/php.yml"),
  "\n---\n",
  include_str!("default_rules/markdown.yml"),
);

#[cfg(test)]
mod tests {
  use super::DEFAULT_OUTLINE_RULES;
  use crate::{
    combined_extractor::CombinedExtractors,
    extractor::parse_outline_rules,
    model::SymbolType,
    options::{OutlineExtractorOptions, OutlineFlagFilter},
  };
  use ast_grep_core::tree_sitter::LanguageExt;
  use ast_grep_language::SupportLang;

  fn rust_combined() -> CombinedExtractors<SupportLang> {
    rust_combined_with(Default::default())
  }

  fn rust_combined_with(options: OutlineExtractorOptions) -> CombinedExtractors<SupportLang> {
    combined_for_lang(SupportLang::Rust, options)
  }

  fn combined_for_lang(
    language: SupportLang,
    options: OutlineExtractorOptions,
  ) -> CombinedExtractors<SupportLang> {
    let rules = parse_outline_rules::<SupportLang>(DEFAULT_OUTLINE_RULES)
      .expect("builtin outline rules should deserialize")
      .into_iter()
      .filter(|rule| rule.common().language == language)
      .collect::<Vec<_>>();
    CombinedExtractors::try_from_rules(rules, options, &Default::default())
      .expect("rules should compile")
  }

  #[test]
  fn markdown_builtin_rules_extract_headings() {
    let rules = parse_outline_rules::<SupportLang>(DEFAULT_OUTLINE_RULES)
      .expect("builtin outline rules should deserialize")
      .into_iter()
      .filter(|rule| rule.common().language == SupportLang::Markdown)
      .collect::<Vec<_>>();
    let combined =
      CombinedExtractors::try_from(rules, &Default::default()).expect("rules should compile");
    let grep = SupportLang::Markdown.ast_grep("# First heading\n\nSecond heading\n---\n");
    let items = combined.extract(grep.root()).collect::<Vec<_>>();
    let names = items
      .iter()
      .map(|item| item.entry.name.as_ref())
      .collect::<Vec<_>>();
    assert_eq!(names, vec!["First heading", "Second heading"]);
  }

  #[test]
  fn rust_builtin_rules_extract_file_outline() {
    let combined = rust_combined();
    let grep = SupportLang::Rust.ast_grep(
      r#"
pub use crate::api::Parser;
use std::fmt;

pub struct Config {
  pub name: String,
  enabled: bool,
}

enum Mode {
  Fast,
  Slow,
  RuleConfig(#[from] RuleConfigError),
  Predicate(#[from] RuleSerializeError),
  Template(#[from] TemplateFixError),
  Complex {
    /// nth-child syntax
    position: NthChildSimple,
    /// select the nth node that matches the rule, like CSS's of syntax
    of_rule: Option<Box<SerializableRule>>,
    /// matches from the end instead like CSS's nth-last-child
    #[serde(default)]
    reverse: bool,
  },
}

impl Config {
  pub fn new(name: String) -> Self {
    Self { name, enabled: true }
  }

  fn enabled(&self) -> bool {
    self.enabled
  }
}

fn helper() {}

mod tests {
  fn nested_helper() {}

  #[test]
  fn parses_config() {}
}
"#,
    );

    let items = combined.extract(grep.root()).collect::<Vec<_>>();
    let names = items
      .iter()
      .map(|item| item.entry.name.as_ref())
      .collect::<Vec<_>>();

    assert_eq!(
      names,
      vec![
        "crate::api::Parser",
        "std::fmt",
        "Config",
        "Mode",
        "Config",
        "helper",
        "tests"
      ]
    );

    let config = items
      .iter()
      .find(|item| item.entry.name == "Config" && item.entry.symbol_type == SymbolType::Struct)
      .expect("Config struct should be extracted");
    let fields = config
      .members
      .iter()
      .map(|member| (member.entry.name.as_ref(), member.is_public))
      .collect::<Vec<_>>();
    assert_eq!(fields, vec![("name", true), ("enabled", false)]);

    let mode = items
      .iter()
      .find(|item| item.entry.name == "Mode")
      .expect("Mode enum should be extracted");
    let variants = mode
      .members
      .iter()
      .map(|member| (member.entry.name.as_ref(), member.entry.signature.as_ref()))
      .collect::<Vec<_>>();
    assert_eq!(
      variants,
      vec![
        ("Fast", "Fast"),
        ("Slow", "Slow"),
        ("RuleConfig", "RuleConfig"),
        ("Predicate", "Predicate"),
        ("Template", "Template"),
        ("Complex", "Complex")
      ]
    );

    let implementation = items
      .iter()
      .find(|item| item.entry.name == "Config" && item.entry.symbol_type == SymbolType::Object)
      .expect("Config impl should be extracted");
    let methods = implementation
      .members
      .iter()
      .map(|member| (member.entry.name.as_ref(), member.is_public))
      .collect::<Vec<_>>();
    assert_eq!(methods, vec![("new", true), ("enabled", false)]);

    let tests = items
      .iter()
      .find(|item| item.entry.name == "tests")
      .expect("inline test module should be extracted");
    let members = tests
      .members
      .iter()
      .map(|member| (member.entry.symbol_type, member.entry.name.as_ref()))
      .collect::<Vec<_>>();
    assert_eq!(
      members,
      vec![
        (SymbolType::Function, "nested_helper"),
        (SymbolType::Function, "parses_config")
      ]
    );
  }

  #[test]
  fn rust_builtin_rules_scope_inline_modules_and_impls() {
    let combined = rust_combined();
    let grep = SupportLang::Rust.ast_grep(
      r#"
mod tests {
  pub fn public_case() {}
  fn helper() -> bool { false }
  struct Fixture {}
  enum Mode { A }
}

trait Service {}

impl Service for Config {
  fn run(&self) {}
}

impl<T> Box<T> {
  pub fn value(&self) -> &T { todo!() }
}

impl Rewrite<String> {
  pub fn parse<L: Language>(&self, lang: &L) -> Result<Rewrite<MetaVariable>, TransformError> {
    todo!()
  }
}
"#,
    );

    let items = combined.extract(grep.root()).collect::<Vec<_>>();
    let names = items
      .iter()
      .map(|item| item.entry.name.as_ref())
      .collect::<Vec<_>>();

    assert_eq!(
      names,
      vec!["tests", "Service", "Config", "Box<T>", "Rewrite<String>"]
    );

    let tests = items
      .iter()
      .find(|item| item.entry.name == "tests")
      .expect("inline test module should be extracted");
    let module_members = tests
      .members
      .iter()
      .map(|member| (member.entry.symbol_type, member.entry.name.as_ref()))
      .collect::<Vec<_>>();
    assert_eq!(
      module_members,
      vec![
        (SymbolType::Function, "public_case"),
        (SymbolType::Function, "helper"),
        (SymbolType::Struct, "Fixture"),
        (SymbolType::Enum, "Mode")
      ]
    );

    let trait_impl = items
      .iter()
      .find(|item| item.entry.signature == "impl Service for Config")
      .expect("trait impl should be extracted");
    let trait_impl_methods = trait_impl
      .members
      .iter()
      .map(|member| member.entry.name.as_ref())
      .collect::<Vec<_>>();
    assert_eq!(trait_impl_methods, vec!["run"]);

    let generic_impl = items
      .iter()
      .find(|item| item.entry.signature == "impl<T> Box<T>")
      .expect("generic impl should be extracted");
    let generic_impl_methods = generic_impl
      .members
      .iter()
      .map(|member| member.entry.name.as_ref())
      .collect::<Vec<_>>();
    assert_eq!(generic_impl_methods, vec!["value"]);

    let rewrite_impl = items
      .iter()
      .find(|item| item.entry.signature == "impl Rewrite<String>")
      .expect("impl with type arguments should be extracted");
    let rewrite_methods = rewrite_impl
      .members
      .iter()
      .map(|member| {
        (
          member.entry.name.as_ref(),
          member.entry.signature.as_ref(),
          member.is_public,
        )
      })
      .collect::<Vec<_>>();
    assert_eq!(
      rewrite_methods,
      vec![(
        "parse",
        "pub fn parse<L: Language>(&self, lang: &L) -> Result<Rewrite<MetaVariable>, TransformError>",
        true
      )]
    );
  }

  #[test]
  fn rust_builtin_rules_extract_tokio_declaration_shapes() {
    let combined = rust_combined();
    let grep = SupportLang::Rust.ast_grep(
      r#"
pub(super) struct Cell<T: Future, S> {
  pub(super) header: Header,
  core: Core<T, S>,
}

pub(crate) struct Launch(Vec<Arc<Worker>>);

struct Local<T>(T);

pub(super) enum Scheduler<T> {
  CurrentThread(T),
  MultiThread,
}

enum Stage<T: Future> {
  Running(T),
  Finished,
}

pub fn spawn<F>(&self, future: F) -> JoinHandle<F::Output>
where
  F: Future + Send + 'static,
  F::Output: Send + 'static,
{
  todo!()
}

pub(crate) fn block_in_place<F, R>(f: F) -> R
where
  F: FnOnce() -> R,
{
  f()
}

fn with_current<R>(f: impl FnOnce(Option<&Context>) -> R) -> R {
  f(None)
}

impl<T: Future> CoreStage<T> {
  pub(super) fn with_mut<R>(&self, f: impl FnOnce(*mut Stage<T>) -> R) -> R {
    todo!()
  }

  fn with_core<F, R>(&self, f: F) -> R
  where
    F: FnOnce(&mut Core) -> R,
  {
    todo!()
  }
}
"#,
    );

    let items = combined.extract(grep.root()).collect::<Vec<_>>();
    let item_shapes = items
      .iter()
      .map(|item| {
        (
          item.entry.symbol_type,
          item.entry.name.as_ref(),
          item.is_exported,
        )
      })
      .collect::<Vec<_>>();

    assert_eq!(
      item_shapes,
      vec![
        (SymbolType::Struct, "Cell", true),
        (SymbolType::Struct, "Launch", true),
        (SymbolType::Struct, "Local", false),
        (SymbolType::Enum, "Scheduler", true),
        (SymbolType::Enum, "Stage", false),
        (SymbolType::Function, "spawn", true),
        (SymbolType::Function, "block_in_place", true),
        (SymbolType::Function, "with_current", false),
        (SymbolType::Object, "CoreStage<T>", false),
      ]
    );

    let scheduler = items
      .iter()
      .find(|item| item.entry.name == "Scheduler")
      .expect("restricted visibility generic enum should be extracted");
    let variants = scheduler
      .members
      .iter()
      .map(|member| member.entry.name.as_ref())
      .collect::<Vec<_>>();
    assert_eq!(variants, vec!["CurrentThread", "MultiThread"]);

    let implementation = items
      .iter()
      .find(|item| item.entry.name == "CoreStage<T>")
      .expect("generic impl should be extracted");
    let methods = implementation
      .members
      .iter()
      .map(|member| {
        (
          member.entry.name.as_ref(),
          member.entry.signature.as_ref(),
          member.is_public,
        )
      })
      .collect::<Vec<_>>();
    assert_eq!(
      methods,
      vec![
        (
          "with_mut",
          "pub(super) fn with_mut<R>(&self, f: impl FnOnce(*mut Stage<T>) -> R) -> R",
          true
        ),
        ("with_core", "fn with_core<F, R>(&self, f: F) -> R", false),
      ]
    );
  }

  #[test]
  fn rust_builtin_rules_extract_type_aliases() {
    let combined = rust_combined();
    let grep = SupportLang::Rust.ast_grep(
      r#"
pub type Result<T> = std::result::Result<T, Error>;
type Inner = u8;
pub(crate) type Map<K, V>
where
  K: Eq,
= HashMap<K, V>;

impl Parse for Config {
  type Output = u8;
}
"#,
    );

    let items = combined.extract(grep.root()).collect::<Vec<_>>();
    let aliases = items
      .iter()
      .filter(|item| item.entry.symbol_type == SymbolType::TypeParameter)
      .map(|item| {
        (
          item.entry.name.as_ref(),
          item.entry.signature.as_ref(),
          item.is_exported,
        )
      })
      .collect::<Vec<_>>();
    assert_eq!(
      aliases,
      vec![
        (
          "Result",
          "pub type Result<T> = std::result::Result<T, Error>",
          true
        ),
        ("Inner", "type Inner = u8", false),
        ("Map", "pub(crate) type Map<K, V>", true),
      ]
    );
  }

  #[test]
  fn rust_builtin_rules_list_type_aliases_in_inline_modules() {
    let combined = rust_combined();
    let grep = SupportLang::Rust.ast_grep(
      r#"
mod api {
  pub type Id = u64;
  type Raw = u8;

  impl Parse for Config {
    type Output = u8;
  }

  const SIZE: usize = {
    type Local = u8;
    1
  };
}
"#,
    );

    let items = combined.extract(grep.root()).collect::<Vec<_>>();
    let api = items
      .iter()
      .find(|item| item.entry.name == "api")
      .expect("inline module should be extracted");
    let aliases = api
      .members
      .iter()
      .filter(|member| member.entry.symbol_type == SymbolType::TypeParameter)
      .map(|member| {
        (
          member.entry.name.as_ref(),
          member.entry.signature.as_ref(),
          member.is_public,
        )
      })
      .collect::<Vec<_>>();
    assert_eq!(
      aliases,
      vec![
        ("Id", "pub type Id = u64", true),
        ("Raw", "type Raw = u8", false),
      ]
    );
  }

  #[test]
  fn rust_type_filter_keeps_nested_aliases_out_of_top_level() {
    let combined = rust_combined_with(OutlineExtractorOptions {
      symbol_types: Some(vec![SymbolType::TypeParameter]),
      ..Default::default()
    });
    let grep = SupportLang::Rust.ast_grep(
      r#"
pub type Result<T> = std::result::Result<T, Error>;

mod api {
  pub type Id = u64;
}

impl Parse for Config {
  type Output = u8;
}

fn helper() {
  type Local = u8;
}
"#,
    );

    let names = combined
      .extract(grep.root())
      .map(|item| item.entry.name.to_string())
      .collect::<Vec<_>>();
    assert_eq!(names, vec!["Result"]);
  }

  #[test]
  fn rust_builtin_rules_extract_async_functions_and_methods() {
    let combined = rust_combined();
    let grep = SupportLang::Rust.ast_grep(
      r#"
pub async fn exported_async() -> usize { 1 }

async fn private_async<T: Send>(input: T)
where
  T: Clone,
{
  todo!()
}

mod api {
  pub async fn nested_async() {}
  async fn hidden_async() {}
}

struct Client;

impl Client {
  pub async fn connect<T>(&self, item: T) -> Result<(), ()>
  where
    T: Send,
  {
    Ok(())
  }

  async fn close(&self) {}
}

trait Service {
  async fn poll(&self);
  async fn defaulted<T>(&self) -> usize
  where
    T: Send,
  {
    1
  }
}
"#,
    );

    let items = combined.extract(grep.root()).collect::<Vec<_>>();
    let item_shapes = items
      .iter()
      .map(|item| {
        (
          item.entry.symbol_type,
          item.entry.name.as_ref(),
          item.entry.signature.as_ref(),
          item.is_exported,
        )
      })
      .collect::<Vec<_>>();

    assert_eq!(
      item_shapes,
      vec![
        (
          SymbolType::Function,
          "exported_async",
          "pub async fn exported_async() -> usize",
          true
        ),
        (
          SymbolType::Function,
          "private_async",
          "async fn private_async<T: Send>(input: T)",
          false
        ),
        (SymbolType::Module, "api", "mod api", false),
        (SymbolType::Struct, "Client", "struct Client", false),
        (SymbolType::Object, "Client", "impl Client", false),
        (SymbolType::Interface, "Service", "trait Service", false),
      ]
    );

    let api = items
      .iter()
      .find(|item| item.entry.name == "api")
      .expect("module should be extracted");
    let module_functions = api
      .members
      .iter()
      .map(|member| {
        (
          member.entry.symbol_type,
          member.entry.name.as_ref(),
          member.entry.signature.as_ref(),
          member.is_public,
        )
      })
      .collect::<Vec<_>>();
    assert_eq!(
      module_functions,
      vec![
        (
          SymbolType::Function,
          "nested_async",
          "pub async fn nested_async()",
          true
        ),
        (
          SymbolType::Function,
          "hidden_async",
          "async fn hidden_async()",
          false
        ),
      ]
    );

    let implementation = items
      .iter()
      .find(|item| item.entry.signature == "impl Client")
      .expect("impl should be extracted");
    let impl_methods = implementation
      .members
      .iter()
      .map(|member| {
        (
          member.entry.name.as_ref(),
          member.entry.signature.as_ref(),
          member.is_public,
        )
      })
      .collect::<Vec<_>>();
    assert_eq!(
      impl_methods,
      vec![
        (
          "connect",
          "pub async fn connect<T>(&self, item: T) -> Result<(), ()>",
          true
        ),
        ("close", "async fn close(&self)", false),
      ]
    );

    let service = items
      .iter()
      .find(|item| item.entry.name == "Service")
      .expect("trait should be extracted");
    let trait_methods = service
      .members
      .iter()
      .map(|member| {
        (
          member.entry.name.as_ref(),
          member.entry.signature.as_ref(),
          member.is_public,
        )
      })
      .collect::<Vec<_>>();
    assert_eq!(
      trait_methods,
      vec![
        ("poll", "async fn poll(&self)", true),
        ("defaulted", "async fn defaulted<T>(&self) -> usize", true),
      ]
    );
  }

  #[test]
  fn rust_builtin_rules_preserve_equals_in_const_and_static_types() {
    let combined = rust_combined();
    for (source, signature) in [
      (
        "pub const CURSOR: Option<&dyn Iterator<Item = u8>> = None;",
        "pub const CURSOR: Option<&dyn Iterator<Item = u8>>",
      ),
      (
        "pub static SHARED: Option<&(dyn Iterator<Item = u8> + Sync)> = None;",
        "pub static SHARED: Option<&(dyn Iterator<Item = u8> + Sync)>",
      ),
      (
        "static mut CURSOR: Option<&dyn Iterator<Item = u8>> = None;",
        "static mut CURSOR: Option<&dyn Iterator<Item = u8>>",
      ),
      (
        "pub(crate) const SAME: [u8; (1 == 1) as usize] = [0];",
        "pub(crate) const SAME: [u8; (1 == 1) as usize]",
      ),
      (
        "const BUFFER: [u8; { let size = 1; size }] = [0];",
        "const BUFFER: [u8; { let size = 1; size }]",
      ),
      (
        "static BUFFER: [u8; { let size = 1; size }] = [0];",
        "static BUFFER: [u8; { let size = 1; size }]",
      ),
    ] {
      let grep = SupportLang::Rust.ast_grep(source);
      let items = combined.extract(grep.root()).collect::<Vec<_>>();
      assert_eq!(items.len(), 1, "{source}");
      assert_eq!(items[0].entry.signature, signature, "{source}");
    }
  }

  #[test]
  fn rust_builtin_rules_keep_const_and_static_modifiers() {
    let combined = rust_combined();
    let grep = SupportLang::Rust.ast_grep(
      r#"
pub const LIMIT: usize = 3;
pub(crate) const LOCAL: &str = "a=b";
const PRIVATE: u8 = 1;
pub(super) static NAME: &str = "x";
static mut COUNTER: u32 = 0;
pub static mut SHARED: u32 = 0;
"#,
    );

    let items = combined
      .extract(grep.root())
      .map(|item| {
        (
          item.entry.symbol_type,
          item.entry.name.to_string(),
          item.entry.signature.to_string(),
          item.is_exported,
        )
      })
      .collect::<Vec<_>>();

    assert_eq!(
      items,
      vec![
        (
          SymbolType::Constant,
          "LIMIT".to_string(),
          "pub const LIMIT: usize".to_string(),
          true
        ),
        (
          SymbolType::Constant,
          "LOCAL".to_string(),
          "pub(crate) const LOCAL: &str".to_string(),
          true
        ),
        (
          SymbolType::Constant,
          "PRIVATE".to_string(),
          "const PRIVATE: u8".to_string(),
          false
        ),
        (
          SymbolType::Variable,
          "NAME".to_string(),
          "pub(super) static NAME: &str".to_string(),
          true
        ),
        (
          SymbolType::Variable,
          "COUNTER".to_string(),
          "static mut COUNTER: u32".to_string(),
          false
        ),
        (
          SymbolType::Variable,
          "SHARED".to_string(),
          "pub static mut SHARED: u32".to_string(),
          true
        ),
      ]
    );
  }

  fn only(symbol_type: SymbolType) -> OutlineExtractorOptions {
    OutlineExtractorOptions {
      symbol_types: Some(vec![symbol_type]),
      ..Default::default()
    }
  }

  fn filtered_names(
    language: SupportLang,
    source: &str,
    options: OutlineExtractorOptions,
  ) -> Vec<String> {
    let combined = combined_for_lang(language, options);
    let grep = language.ast_grep(source);
    combined
      .extract(grep.root())
      .map(|item| item.entry.name.into_owned())
      .collect()
  }

  #[test]
  fn rust_function_filter_keeps_nested_functions_and_methods_out_of_top_level() {
    let source = r#"
const INIT: () = {
  fn nested_in_const() {}
};

fn top() {
  fn nested() {}
}

mod api {
  pub fn module_fn() {}
}

struct Service;

impl Service {
  fn private_method(&self) {}
  pub fn public_method(&self) {}
}

trait Contract {
  fn required(&self);
  fn provided(&self) {}
}
"#;
    assert_eq!(
      filtered_names(SupportLang::Rust, source, only(SymbolType::Function)),
      ["top"]
    );
  }

  #[test]
  fn rust_exported_filter_keeps_impl_methods_out_of_top_level() {
    let source = r#"
pub fn exported() {}

fn private() {}

mod api {
  pub fn module_fn() {}
}

struct Service;

impl Service {
  pub fn public_method(&self) {}
  fn private_method(&self) {}
}

trait Contract {
  fn required(&self);
}
"#;
    assert_eq!(
      filtered_names(
        SupportLang::Rust,
        source,
        OutlineExtractorOptions {
          exported: OutlineFlagFilter::Yes,
          ..Default::default()
        }
      ),
      ["exported"]
    );
  }

  #[test]
  fn typescript_function_and_export_filters_keep_members_out_of_top_level() {
    let source = r#"
function top() {
  function nested() {}
}

class Service {
  method() {}
  private privateMethod() {}
}
"#;
    assert_eq!(
      filtered_names(SupportLang::TypeScript, source, only(SymbolType::Function)),
      ["top"]
    );
    let source = r#"
export function exported() {}
function hidden() {}
class Service {
  method() {
    function nested() {}
  }
}
"#;
    assert_eq!(
      filtered_names(
        SupportLang::TypeScript,
        source,
        OutlineExtractorOptions {
          exported: OutlineFlagFilter::Yes,
          ..Default::default()
        }
      ),
      ["exported"]
    );
  }

  #[test]
  fn python_function_filter_keeps_class_methods_out_of_top_level() {
    let source = r#"
def top():
    def nested():
        pass

class Service:
    def method(self):
        pass

    async def async_method(self):
        pass
"#;
    assert_eq!(
      filtered_names(SupportLang::Python, source, only(SymbolType::Function)),
      ["top"]
    );
  }

  #[test]
  fn typescript_variable_filter_keeps_typed_lets_and_guards_nested_scopes() {
    let source = r#"
const constant: number = 1;
let variable: number = 2;
let untyped = 3;

function container() {
  let local: number = 4;
}

class Service {
  method() {
    let nested: number = 5;
  }
}
"#;
    assert_eq!(
      filtered_names(SupportLang::TypeScript, source, only(SymbolType::Variable)),
      ["variable", "untyped"]
    );
  }

  #[test]
  fn tsx_variable_filter_keeps_typed_lets_and_guards_nested_scopes() {
    let source = r#"
const constant: number = 1;
let variable: number = 2;
let untyped = 3;

function Container() {
  let local: number = 4;
  return null;
}

const Component = () => {
  let nested: number = 5;
  return null;
};

class Service {
  method() {
    let methodLocal: number = 6;
  }
}
"#;
    assert_eq!(
      filtered_names(SupportLang::Tsx, source, only(SymbolType::Variable)),
      ["variable", "untyped"]
    );
  }

  fn assert_c_declarations(source: &str, kind: SymbolType, expected: &[(&str, &[&str])]) {
    let grep = SupportLang::C.ast_grep(source);
    let combined = combined_for_lang(SupportLang::C, only(kind));
    let items = combined.extract(grep.root()).collect::<Vec<_>>();
    assert_eq!(items.len(), expected.len());
    for (item, &(name, members)) in items.iter().zip(expected) {
      assert_eq!(item.entry.name, name);
      let names = item
        .members
        .iter()
        .map(|m| m.entry.name.as_ref())
        .collect::<Vec<_>>();
      assert_eq!(names, members);
    }
  }

  #[test]
  fn c_type_definition_filters_keep_top_level_types_and_hide_nested_scopes() {
    let source = r#"
typedef struct Config { int value; } Config;
typedef union Value { int data; } Value;
typedef enum Mode { Fast, Slow } Mode;

int count;

int helper(int value) {
  struct Local { int x; } local;
  enum Inner { A } inner;
  return value;
}
"#;
    assert_c_declarations(
      source,
      SymbolType::Struct,
      &[("Config", &["value"]), ("Value", &["data"])],
    );
    assert_c_declarations(source, SymbolType::Enum, &[("Mode", &["Fast", "Slow"])]);
    assert_eq!(
      filtered_names(SupportLang::C, source, only(SymbolType::Function)),
      ["helper"]
    );
  }

  #[test]
  fn typescript_and_tsx_private_filter_keeps_exported_declarations_out() {
    let source = r#"
export function exportedFunction() {}
function privateFunction() {}
export class ExportedClass {}
export interface ExportedInterface {}
export type ExportedType = number;
export enum ExportedEnum { A }
class PrivateClass {}
"#;
    for language in [SupportLang::TypeScript, SupportLang::Tsx] {
      let options = OutlineExtractorOptions {
        exported: OutlineFlagFilter::No,
        ..Default::default()
      };
      assert_eq!(
        filtered_names(language, source, options),
        ["privateFunction", "PrivateClass"]
      );
    }
  }

  #[test]
  fn typescript_and_tsx_namespace_and_ambient_module_export_and_private_filters() {
    let source = r#"
export namespace PublicApi {
  export function inside() {}
}
namespace Local.Tools {
  export class Nested {}
}
declare namespace AmbientApi {
  export interface Client {}
}
export declare namespace ExportedAmbientApi {
  export type Result = string;
}
declare module "plain-pkg" {
  export interface Resource {}
}
export declare module "exported-pkg" {
  export type API = string;
}
declare global {
  interface Window { x: number; }
  export interface GlobalExport {}
  export namespace GlobalNs { interface Nested {} }
}
"#;
    for language in [SupportLang::TypeScript, SupportLang::Tsx] {
      let exports_only = OutlineExtractorOptions {
        exported: OutlineFlagFilter::Yes,
        ..Default::default()
      };
      let private_only = OutlineExtractorOptions {
        exported: OutlineFlagFilter::No,
        ..Default::default()
      };
      assert_eq!(
        filtered_names(language, source, exports_only),
        [
          "PublicApi",
          "AmbientApi",
          "ExportedAmbientApi",
          "plain-pkg",
          "exported-pkg",
          "global"
        ]
      );
      assert_eq!(
        filtered_names(language, source, private_only),
        ["Local.Tools"]
      );
    }
  }

  #[test]
  fn typescript_and_tsx_exports_and_imports_modes_enable_immediate_pruning() {
    let body = (0..80)
      .map(|i| format!("  const v{i} = compute({i}) + {i};"))
      .collect::<Vec<_>>()
      .join("\n");
    let source = format!(
      "import {{ dep }} from './dep';\nsetup(() => {{\n{body}\n}});\nexport function api() {{}}\n"
    );
    for language in [SupportLang::TypeScript, SupportLang::Tsx] {
      let rules = parse_outline_rules::<SupportLang>(DEFAULT_OUTLINE_RULES)
        .expect("default outline rules should deserialize")
        .into_iter()
        .filter(|rule| rule.common().language == language)
        .collect::<Vec<_>>();
      let exports = CombinedExtractors::try_from_rules(
        rules.clone(),
        OutlineExtractorOptions {
          exported: OutlineFlagFilter::Yes,
          imports: OutlineFlagFilter::No,
          members: None,
          ..Default::default()
        },
        &Default::default(),
      )
      .expect("exports rules should compile");
      let imports = CombinedExtractors::try_from_rules(
        rules.clone(),
        OutlineExtractorOptions {
          imports: OutlineFlagFilter::Yes,
          members: None,
          ..Default::default()
        },
        &Default::default(),
      )
      .expect("imports rules should compile");
      let all = CombinedExtractors::try_from_rules(
        rules,
        OutlineExtractorOptions {
          members: None,
          ..Default::default()
        },
        &Default::default(),
      )
      .expect("all rules should compile");

      assert!(exports.is_items_immediate_only());
      assert!(imports.is_items_immediate_only());
      assert!(!all.is_items_immediate_only());

      let grep = language.ast_grep(&source);
      let exports_visited = exports.visited_node_count(grep.root());
      let imports_visited = imports.visited_node_count(grep.root());
      let all_visited = all.visited_node_count(grep.root());
      assert_eq!(exports_visited, 4);
      assert_eq!(imports_visited, 4);
      assert!(exports_visited * 20 < all_visited);
    }
  }

  #[test]
  fn c_declaration_wrapper_filters_keep_embedded_types() {
    let source = r#"
struct Foo { int x; } foo;
union U { int x; } u;
enum E { A, B } e;
struct Bar { int y; };
"#;
    assert_c_declarations(
      source,
      SymbolType::Struct,
      &[("Foo", &["x"]), ("U", &["x"]), ("Bar", &["y"])],
    );
    assert_c_declarations(source, SymbolType::Enum, &[("E", &["A", "B"])]);
  }

  #[test]
  fn python_class_filter_keeps_nested_classes_out_of_top_level() {
    let source = r#"
def factory():
    class Local:
        pass

class Top:
    class Nested:
        pass
"#;
    assert_eq!(
      filtered_names(SupportLang::Python, source, only(SymbolType::Class)),
      ["Top"]
    );
  }
}
