# Contributing

Bug reports and ideas are welcome as
[issues](https://github.com/cameronaaron/Tantalum/issues). For a security
problem, follow the [security policy](SECURITY.md) instead.

## Code

- Building, the patch series and the tools are described in
  [docs/MACOS.md](../docs/MACOS.md).
- The Rust code forbids `unsafe`. Run `cargo fmt`, `cargo clippy
--workspace --all-targets -- -D warnings` and `cargo test --workspace`
  before sending a change.
- A change to a patch goes through `tantalum-build refresh --check`, and
  a fix comes with a test that fails without it.
- Keep commits small, one change each, with a
  [Conventional Commits](https://www.conventionalcommits.org/) subject
  such as `fix(launcher): ...`.

Upstream Trivalent's own contributing guide is in
[docs/CONTRIBUTING.md](../docs/CONTRIBUTING.md); issues with Trivalent on
Linux belong there, not here.
