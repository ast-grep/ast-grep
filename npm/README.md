# @ast-grep/cli

<p align=center>
  <img src="https://ast-grep.github.io/logo.svg" alt="ast-grep"/>
</p>

## ast-grep(sg)

ast-grep(sg) is a CLI tool for code structural search, lint, and rewriting.

Requires Node.js 20 or later.

Install `@ast-grep/cli` to select the native binary for your platform.
Keep optional dependencies enabled. With `--ignore-scripts`, the Node.js
launcher runs the binary on each invocation. On Unix, the optional postinstall
step replaces the launcher with the native executable for faster startup.

For a fixed platform, you can also install the native package directly.
For example, on Apple silicon Macs, run `npm install -g @ast-grep/cli-darwin-arm64`.

Please see [ast-grep's official site](https://ast-grep.github.io/) and [repository](https://github.com/ast-grep/ast-grep)
for more information.
