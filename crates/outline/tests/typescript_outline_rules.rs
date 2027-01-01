use ast_grep_language::SupportLang;

mod common;

const TYPESCRIPT_RULES: &str = include_str!("../src/default_rules/typescript.yml");

#[test]
fn extracts_typescript_outline_from_realistic_vscode_style_code() {
  common::assert_outline_snapshot(
    SupportLang::TypeScript,
    TYPESCRIPT_RULES,
    r#"
import * as DOM from '../../../../../../base/browser/dom.js';
import { Lazy } from '../../../../../../base/common/lazy.js';
import type { INotebookEditorContribution } from '../../notebookBrowser.js';

export { NotebookFindFilters };
export { INotebookFindScope } from '../../../common/notebookCommon.js';

const FIND_SHOW_TRANSITION = 'find-show-transition';
export const FIND_HIDE_TRANSITION = 'find-hide-transition';
export let MAX_MATCHES_COUNT_WIDTH: number = 69;
let validateIndicesThrottled: ReturnType<typeof throttleRAF>;
let typedArrow: () => void = () => {};
const getNonDeletedElements = (elements: readonly ExcalidrawElement[]) => {
  return elements.filter((element) => !element.isDeleted);
};
const hashSelectionOpts = ({ selectedElementIds }: { selectedElementIds: Readonly<Record<string, true>> }) => {
  return Object.keys(selectedElementIds).join(',');
};
const noop = () => {}, _RPCProtocolSymbol = Symbol.for('rpc.protocol');

export interface IShowNotebookFindWidgetOptions {
  focus?: boolean;
  findScope?: INotebookFindScope;
  matchIndex?: number;
}

export type FindDirection = 'next' | 'previous';

export enum MatchKind {
  Exact,
  Fuzzy = 'fuzzy',
}

export function createFindWidget(): NotebookFindWidget {
  return new NotebookFindWidget();
}

function localHelper() {}

setup(() => {
  const callbackLocal = () => {};
  let callbackState = 1;
});

export class NotebookFindContrib extends Disposable implements INotebookEditorContribution {
  static readonly id: string = 'workbench.notebook.find';
  private readonly _widget: Lazy<NotebookFindWidget>;

  constructor(private readonly notebookEditor: INotebookEditor) {
    super();
  }

  get widget(): NotebookFindWidget {
    return this._widget.value;
  }

  hide() {
    this._widget.rawValue?.hide();
  }

  private _reset(): void {}
}

class NotebookFindWidget extends SimpleFindReplaceWidget {
  protected _findWidgetVisible: boolean = false;

  show(initialInput?: string): Promise<void> {
    return Promise.resolve();
  }
}
"#,
    r#"
- Module import private '../../../../../../base/browser/dom.js'
- Module import private '../../../../../../base/common/lazy.js'
- Module import private '../../notebookBrowser.js'
- Module item exported exports
- Module item exported '../../../common/notebookCommon.js'
- Constant item private FIND_SHOW_TRANSITION
- Constant item exported FIND_HIDE_TRANSITION
- Variable item exported MAX_MATCHES_COUNT_WIDTH
- Variable item private validateIndicesThrottled
- Function item private typedArrow
- Function item private getNonDeletedElements
- Function item private hashSelectionOpts
- Function item private noop
- Constant item private _RPCProtocolSymbol
- Interface item exported IShowNotebookFindWidgetOptions
  - Field public focus
  - Field public findScope
  - Field public matchIndex
- Struct item exported FindDirection
- Enum item exported MatchKind
  - EnumMember public Exact
  - EnumMember public Fuzzy
- Function item exported createFindWidget
- Function item private localHelper
- Class item exported NotebookFindContrib
  - Field public id
  - Field private _widget
  - Constructor public constructor
  - Method public widget
  - Method public hide
  - Method private _reset
- Class item private NotebookFindWidget
  - Field private _findWidgetVisible
  - Method public show
"#,
  );
}

#[test]
fn extracts_tsx_outline_with_jsx_values() {
  common::assert_outline_snapshot(
    SupportLang::Tsx,
    TYPESCRIPT_RULES,
    r#"
import React from 'react';

export interface BadgeProps {
  title: string;
}

export function Badge(props: BadgeProps) {
  return <span>{props.title}</span>;
}

export class Panel extends React.Component<BadgeProps> {
  render() {
    return <Badge title="demo" />;
  }
}

export const BadgeFactory = () => <Badge title="demo" />;

const renderBadge = (title: string) => <Badge title={title} />;
const renderElementShape = (element: ExcalidrawElement) => {
  return <Badge title={element.id} />;
};
let currentRenderer: React.FC<BadgeProps>;
let typedRenderer: React.FC<BadgeProps> = () => <Badge title="typed" />;
"#,
    r#"
- Module import private 'react'
- Interface item exported BadgeProps
  - Field public title
- Function item exported Badge
- Class item exported Panel
  - Method public render
- Constant item exported BadgeFactory
- Function item private renderBadge
- Function item private renderElementShape
- Variable item private currentRenderer
- Function item private typedRenderer
"#,
  );
}

#[test]
fn extracts_typescript_duplicate_member_names_with_signatures() {
  common::assert_outline_signature_snapshot(
    SupportLang::TypeScript,
    TYPESCRIPT_RULES,
    r#"
export interface Parser {
  parse(input: string): Node;
  parse(input: Uint8Array): Node;
  reset(): void;
}
"#,
    r#"
- Interface item exported Parser | export interface Parser {
  - Method public parse | parse(input: string): Node
  - Method public parse | parse(input: Uint8Array): Node
  - Method public reset | reset(): void
"#,
  );
}

#[test]
fn extracts_decorated_typescript_signatures_from_declaration_lines() {
  common::assert_outline_signature_snapshot(
    SupportLang::TypeScript,
    TYPESCRIPT_RULES,
    r#"
@Injectable()
export class Foo implements Bar {
  @ApiProperty()
  email: string;
}
"#,
    r#"
- Class item exported Foo | export class Foo implements Bar {
  - Field public email | email: string
"#,
  );
}

#[test]
fn extracts_typescript_namespaces_as_standalone_items() {
  common::assert_outline_snapshot(
    SupportLang::TypeScript,
    TYPESCRIPT_RULES,
    r#"
export namespace PublicApi {
  export interface Options {}
  export function create() {}
}

namespace Local.Tools {
  export class Helper {}
}

declare namespace AmbientApi {
  export interface Client {}
}

export declare namespace ExportedAmbientApi {
  export type Result = string;
}
"#,
    r#"
- Module item exported PublicApi
- Module item private Local.Tools
- Module item exported AmbientApi
- Module item exported ExportedAmbientApi
"#,
  );
}

#[test]
fn extracts_typescript_ambient_modules_as_standalone_items() {
  common::assert_outline_snapshot(
    SupportLang::TypeScript,
    TYPESCRIPT_RULES,
    r#"
declare module "plain-package" {
  export interface Resource {}
}

export declare module "exported-package" {
  export type API = string;
}
"#,
    r#"
- Module item exported plain-package
- Module item exported exported-package
"#,
  );
}

#[test]
fn extracts_typescript_abstract_classes_and_members() {
  common::assert_outline_signature_snapshot(
    SupportLang::TypeScript,
    TYPESCRIPT_RULES,
    r#"
export abstract class Repository<T> {
  protected abstract table: string;
  constructor(protected db: Db) {}
  abstract find(id: string): Promise<T>;
  protected abstract validate(item: T): boolean;
  abstract get size(): number;
  save(item: T) {}
}

abstract class LocalBase {
  private abstract reset(): void;
}

export default abstract class DefaultBase {}
"#,
    r#"
- Class item exported Repository | export abstract class Repository<T> {
  - Field private table | protected abstract table: string
  - Constructor public constructor | constructor(protected db: Db) {}
  - Method public find | abstract find(id: string): Promise<T>
  - Method private validate | protected abstract validate(item: T): boolean
  - Method public size | abstract get size(): number
  - Method public save | save(item: T) {}
- Class item private LocalBase | abstract class LocalBase {
  - Method private reset | private abstract reset(): void
- Class item exported DefaultBase | export default abstract class DefaultBase {}
"#,
  );
}

#[test]
fn extracts_tsx_abstract_classes_and_members() {
  common::assert_outline_snapshot(
    SupportLang::Tsx,
    TYPESCRIPT_RULES,
    r#"
export abstract class Widget<P> extends React.Component<P> {
  abstract renderBody(): JSX.Element;
  render() {
    return <div>{this.renderBody()}</div>;
  }
}

abstract class LocalWidget {
  abstract mount(): void;
}
"#,
    r#"
- Class item exported Widget
  - Method public renderBody
  - Method public render
- Class item private LocalWidget
  - Method public mount
"#,
  );
}

#[test]
fn extracts_exported_ambient_classes() {
  for lang in [SupportLang::TypeScript, SupportLang::Tsx] {
    common::assert_outline_signature_snapshot(
      lang,
      TYPESCRIPT_RULES,
      r#"
export declare abstract class Base<T> {
  abstract find(): T;
}
export declare class Concrete {}
declare abstract class Local {}
"#,
      r#"
- Class item exported Base | export declare abstract class Base<T> {
  - Method public find | abstract find(): T
- Class item exported Concrete | export declare class Concrete {}
- Class item private Local | abstract class Local {}
"#,
    );
  }
}

#[test]
fn extracts_generator_functions() {
  for lang in [SupportLang::TypeScript, SupportLang::Tsx] {
    common::assert_outline_snapshot(
      lang,
      TYPESCRIPT_RULES,
      r#"
function* watchUser() {}

export function* fetchUser(id: string) {
  function mapUser(user: User) {}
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
}

#[test]
fn extracts_exports_without_semicolons() {
  for lang in [SupportLang::TypeScript, SupportLang::Tsx] {
    common::assert_outline_signature_snapshot(
      lang,
      TYPESCRIPT_RULES,
      r#"
export const limit = 10
export const typed: number = 1
export let current = limit
export let typedCurrent: number = 1
export const modes = ['a', 'b'] as const
export const create = (a, b) => {
  function inner() {}
  return inner
}
export const legacy = function () {}
export const options = {
  a: 1,
  b: 2,
}
export const withSemicolon = 1;
export { limit as max }
export { other } from './other'
"#,
      r#"
- Constant item exported limit | export const limit = 10
- Constant item exported typed | export const typed: number = 1
- Variable item exported current | export let current = limit
- Variable item exported typedCurrent | export let typedCurrent: number = 1
- Constant item exported modes | export const modes = ['a', 'b'] as const
- Constant item exported create | export const create = (a, b) => {
- Constant item exported legacy | export const legacy = function () {}
- Constant item exported options | export const options = {
- Constant item exported withSemicolon | export const withSemicolon = 1;
- Module item exported exports | export { limit as max }
- Module item exported './other' | export { other } from './other'
"#,
    );
  }
}

#[test]
fn does_not_list_only_the_first_name_of_an_export() {
  for lang in [SupportLang::TypeScript, SupportLang::Tsx] {
    common::assert_outline_snapshot(
      lang,
      TYPESCRIPT_RULES,
      r#"
export const a = 1, b = 2
export const c: number = 1, d: number = 2;
export let e = 1, f = 2
export let g: number = 1, h: number = 2;
"#,
      "",
    );
  }
}
