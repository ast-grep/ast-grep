use ast_grep_language::SupportLang;

mod common;

const JAVASCRIPT_RULES: &str = include_str!("../src/default_rules/javascript.yml");

#[test]
fn extracts_javascript_outline_from_es_module_code() {
  common::assert_outline_snapshot(
    SupportLang::JavaScript,
    JAVASCRIPT_RULES,
    r#"
import fs from 'fs';
import { join as pathJoin } from 'path';

export { localHelper };
export { readFile as read } from './io.js';
export * from './all.js';

const LOCAL = 1;
export const EXPORTED = 2;
let state;
let count = 0;
const makeThing = () => ({});

function localHelper() {}

export function run() {}

setup(() => {
  const callbackLocal = () => {};
  function nestedHelper() {}
});

class LocalBox {
  static version = 1;
  #secret = 2;

  constructor(name) {
    this.name = name;
  }

  get value() {
    return this.#secret;
  }

  hide() {}
  #reset() {}
}

export class Service extends Base {
  start() {}
}
"#,
    r#"
- Module import private 'fs'
- Module import private 'path'
- Module item exported exports
- Module item exported './io.js'
- Module item exported './all.js'
- Constant item private LOCAL
- Constant item exported EXPORTED
- Variable item private state
- Variable item private count
- Function item private makeThing
- Function item private localHelper
- Function item exported run
- Class item private LocalBox
  - Field public version
  - Field private #secret
  - Constructor public constructor
  - Method public value
  - Method public hide
  - Method private #reset
- Class item exported Service
  - Method public start
"#,
  );
}

#[test]
fn extracts_javascript_signatures() {
  common::assert_outline_signature_snapshot(
    SupportLang::JavaScript,
    JAVASCRIPT_RULES,
    r#"
export class Service {
  constructor(name) {
    this.name = name;
  }

  start() {}
  #reset() {}
}
"#,
    r#"
- Class item exported Service | export class Service {
  - Constructor public constructor | constructor(name) {
  - Method public start | start() {}
  - Method private #reset | #reset() {}
"#,
  );
}

#[test]
fn extracts_decorated_javascript_signatures_from_declaration_lines() {
  common::assert_outline_signature_snapshot(
    SupportLang::JavaScript,
    JAVASCRIPT_RULES,
    r#"
@Injectable()
export class Service {
  @ApiProperty()
  email;
}
"#,
    r#"
- Class item exported Service | export class Service {
  - Field public email | email
"#,
  );
}

#[test]
fn extracts_javascript_generator_functions() {
  common::assert_outline_snapshot(
    SupportLang::JavaScript,
    JAVASCRIPT_RULES,
    r#"
function* watchUser() {}

export function* fetchUser(id) {
  function mapUser(user) {}
  yield call(mapUser, id);
}

export async function* pages() {}

export default function* rootSaga() {}
"#,
    r#"
- Function item private watchUser
- Function item exported fetchUser
- Function item exported pages
- Function item exported rootSaga
"#,
  );
}

#[test]
fn extracts_each_exported_javascript_binding() {
  common::assert_outline_signature_snapshot(
    SupportLang::JavaScript,
    JAVASCRIPT_RULES,
    r#"
export const MIN = 0, MAX = 100;
export let start, end = MAX;
export let cache;
export let bareCache
export const fixed = 1;
export let current = MIN;
export let bareCurrent = MIN
export const get = () => { const inner = 1; return inner }, limit = 5;
const local = 3;
"#,
    r#"
- Constant item exported MIN | MIN = 0
- Constant item exported MAX | MAX = 100
- Variable item exported start | start
- Variable item exported end | end = MAX
- Variable item exported cache | export let cache;
- Variable item exported bareCache | export let bareCache
- Constant item exported fixed | export const fixed = 1;
- Variable item exported current | export let current = MIN;
- Variable item exported bareCurrent | export let bareCurrent = MIN
- Constant item exported get | get = () => { const inner = 1; return inner }
- Constant item exported limit | limit = 5
- Constant item private local | local = 3
"#,
  );
}
