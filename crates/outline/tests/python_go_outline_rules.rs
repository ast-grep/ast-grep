use ast_grep_language::SupportLang;

mod common;

const PYTHON_RULES: &str = include_str!("../src/default_rules/python.yml");
const GO_RULES: &str = include_str!("../src/default_rules/go.yml");

#[test]
fn python_rules_extract_imports_classes_functions_and_methods() {
  common::assert_outline_snapshot(
    SupportLang::Python,
    PYTHON_RULES,
    r#"
import functools
from django.db import models

DEFAULT_AUTO_FIELD = "django.db.models.BigAutoField"
urlpatterns = []

def module_helper(queryset):
    local_count = queryset.count()
    return queryset.count()

async def fetch_related(queryset):
    return [row async for row in queryset]

class QuerySetRunner:
    empty_result_set_value = None
    query = models.Query()

    @property
    def db(self):
        return self.query.db

    class Meta:
        app_label = "outline"

    def __init__(self, queryset):
        self.queryset = queryset

    async def execute(self):
        local_value = 1
        return await self.queryset.afirst()

class AsyncOnly:
    async def run(self):
        return None
"#,
    r#"
- Module import private functools
- Module import private django.db
- Constant item exported DEFAULT_AUTO_FIELD
- Variable item exported urlpatterns
- Function item exported module_helper
- Function item exported fetch_related
- Class item exported QuerySetRunner
  - Field public empty_result_set_value
  - Field public query
  - Method public db
  - Class public Meta
  - Method public __init__
  - Method public execute
- Class item exported AsyncOnly
  - Method public run
"#,
  );
}

#[test]
fn python_rules_extract_signatures() {
  common::assert_outline_signature_snapshot(
    SupportLang::Python,
    PYTHON_RULES,
    r#"
from django.db import models

async def fetch_related(queryset):
    return [row async for row in queryset]

class QuerySetRunner:
    query = models.Query()

    @property
    def db(self):
        return self.query.db

    async def execute(self):
        return await self.queryset.afirst()
"#,
    r#"
- Module import private django.db | from django.db import models
- Function item exported fetch_related | async def fetch_related(queryset):
- Class item exported QuerySetRunner | class QuerySetRunner:
  - Field public query | query = models.Query()
  - Method public db | def db(self):
  - Method public execute | async def execute(self):
"#,
  );
}

#[test]
fn python_rules_extract_parenthesized_from_imports() {
  common::assert_outline_signature_snapshot(
    SupportLang::Python,
    PYTHON_RULES,
    r#"
from os import path
from typing import (Any, Optional)
from django.db.models import (
    CharField,
    IntegerField,
)
from . import (views, urls)
from .utils import (helper as h)
from collections import *
"#,
    r#"
- Module import private os | from os import path
- Module import private typing | from typing import (Any, Optional)
- Module import private django.db.models | from django.db.models import (
- Module import private . | from . import (views, urls)
- Module import private .utils | from .utils import (helper as h)
- Module import private collections | from collections import *
"#,
  );
}

#[test]
fn python_rules_extract_every_plain_import() {
  common::assert_outline_signature_snapshot(
    SupportLang::Python,
    PYTHON_RULES,
    r#"
from __future__ import annotations
import functools
import os, sys
import numpy as np
import os.path as osp, json
"#,
    r#"
- Module import private functools | import functools
- Module import private os | import os
- Module import private sys | import sys
- Module import private numpy | import numpy as np
- Module import private os.path | import os.path as osp
- Module import private json | import json
"#,
  );
}

#[test]
fn go_rules_extract_imports_funcs_methods_types_consts_and_vars() {
  common::assert_outline_snapshot(
    SupportLang::Go,
    GO_RULES,
    r#"
package gin

import (
    "net/http"
    "strings"
)

const defaultMultipartMemory = 32 << 20
var defaultTrustedCIDRs = []*net.IPNet{}

type HandlerFunc func(*Context)

type Engine struct {
    RouterGroup
    trees methodTrees
    maxParams uint16
    Config struct {
        Inner int
    }
}

type RoutesInfo interface {
    Last() RouteInfo
    ByName(string) (RouteInfo, bool)
    http.Handler
}

func New() *Engine {
    return &Engine{}
}

func (engine *Engine) Use(middleware ...HandlerFunc) IRoutes {
    return engine
}
"#,
    r#"
- Module import private net/http
- Module import private strings
- Constant item exported defaultMultipartMemory
- Variable item exported defaultTrustedCIDRs
- TypeParameter item exported HandlerFunc
- Struct item exported Engine
  - Field private trees
  - Field private maxParams
  - Field public Config
- Interface item exported RoutesInfo
  - Method public Last
  - Method public ByName
- Function item exported New
- Method item exported Use
"#,
  );
}

#[test]
fn go_rules_extract_signatures() {
  common::assert_outline_signature_snapshot(
    SupportLang::Go,
    GO_RULES,
    r#"
package gin

import "net/http"

type HandlerFunc func(*Context)

type Engine struct {
    RouterGroup
    maxParams uint16
}

type RoutesInfo interface {
    Last() RouteInfo
    byName(string) (RouteInfo, bool)
}

func New() *Engine {
    return &Engine{}
}

func (engine *Engine) Use(middleware ...HandlerFunc) IRoutes {
    return engine
}
"#,
    r#"
- Module import private net/http | "net/http"
- TypeParameter item exported HandlerFunc | type HandlerFunc func(*Context)
- Struct item exported Engine | type Engine struct {
  - Field private maxParams | maxParams uint16
- Interface item exported RoutesInfo | type RoutesInfo interface {
  - Method public Last | Last() RouteInfo
  - Method private byName | byName(string) (RouteInfo, bool)
- Function item exported New | func New() *Engine {
- Method item exported Use | func (engine *Engine) Use(middleware ...HandlerFunc) IRoutes {
"#,
  );
}

#[test]
fn go_rules_extract_grouped_types_and_aliases() {
  common::assert_outline_snapshot(
    SupportLang::Go,
    GO_RULES,
    r#"
package gin

type Alias = Engine

type (
    Engine struct {
        trees methodTrees
    }
    RouteInfo struct {
        Path string
    }
    RoutesInfo interface {
        Last() RouteInfo
    }
    HandlerFunc func(*Context)
    Params = []Param
)

type Single struct {
    Name string
}

type (
    // a group with one spec
    Lone struct { ID int }
)

type List[T any] = []T
"#,
    r#"
- TypeParameter item exported Alias
- Struct item exported Engine
  - Field private trees
- Struct item exported RouteInfo
  - Field public Path
- Interface item exported RoutesInfo
  - Method public Last
- TypeParameter item exported HandlerFunc
- TypeParameter item exported Params
- Struct item exported Single
  - Field public Name
- Struct item exported Lone
  - Field public ID
- TypeParameter item exported List
"#,
  );
}

#[test]
fn go_rules_extract_grouped_type_signatures() {
  common::assert_outline_signature_snapshot(
    SupportLang::Go,
    GO_RULES,
    r#"
package gin

type Alias = Engine

type (
    Engine struct {
        trees methodTrees
    }
    Params = []Param
)
"#,
    r#"
- TypeParameter item exported Alias | type Alias = Engine
- Struct item exported Engine | Engine struct {
  - Field private trees | trees methodTrees
- TypeParameter item exported Params | Params = []Param
"#,
  );
}

#[test]
fn go_rules_extract_every_name_of_a_multi_name_spec() {
  common::assert_outline_signature_snapshot(
    SupportLang::Go,
    GO_RULES,
    r#"
package p

const A = 1
const B, C = 2, 3
const (
    D = iota
    E, F = iota, iota + 1
    G, H
)
var x int
var y, z = 1, 2
var (
    u, v string
)

type Point struct {
    X, Y float64
    w, H int
    Z int
}
"#,
    r#"
- Constant item exported A | A = 1
- Constant item exported B | B
- Constant item exported C | C
- Constant item exported D | D = iota
- Constant item exported E | E
- Constant item exported F | F
- Constant item exported G | G
- Constant item exported H | H
- Variable item exported x | x int
- Variable item exported y | y
- Variable item exported z | z
- Variable item exported u | u
- Variable item exported v | v
- Struct item exported Point | type Point struct {
  - Field public X | X
  - Field public Y | Y
  - Field private w | w
  - Field public H | H
  - Field public Z | Z int
"#,
  );
}

#[test]
fn go_rules_skip_names_nested_in_multi_name_specs() {
  common::assert_outline_snapshot(
    SupportLang::Go,
    GO_RULES,
    r#"
package p

var a, b = func() int {
    var c, d int
    const k = 1
    type T struct{ F int }
    type I interface{ M() }
    type N int
    return c + d
}(), 0

type S struct {
    X, Y struct {
        Inner int
        P, Q int
    }
}
"#,
    r#"
- Variable item exported a
- Variable item exported b
- Struct item exported S
  - Field public X
  - Field public Y
"#,
  );
}
