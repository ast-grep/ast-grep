Prefix: ASTG
Next: 2
### ASTG-1 · P3 · Terminal version output omits the owned maintainer footer

- **Area:** Owned-tool CLI
- **Where:** `crates/cli/src/lib.rs:39` (footer configured for help); `crates/cli/src/lib.rs:56-74` (`Commands` has no `version` subcommand); `crates/cli/src/owned.footer`; `crates/cli/tests/owned_help_test.rs:12-21` (help-only coverage)
- **Problem:** The CLI configures the owned footer through Clap's help settings. The owned-footer regression covers `-h` and `--help`, but not `--version`; the version response therefore has no owned maintainer footer. Redirected version output is also not covered by the current regression.
- **Recommendation:** Add the footer to `--version` and the `version` subcommand. Show it once in each version response while preserving existing redirected and structured version formats. Keep `-v` as an alias only where it already means version, and preserve verbose or other meanings elsewhere. Test both version forms on a PTY and under capture.
- **Fix with:** none
- **Effort:** S
