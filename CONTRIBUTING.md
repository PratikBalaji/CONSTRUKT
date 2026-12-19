# Contributing to CONSTRUKT

Thanks for your interest! CONSTRUKT is early, so this is a great time to shape it.

## Ways to help

- **Try it and file issues.** Bugs, confusing docs, and missing formats are all useful.
- **Share sample data.** Small, freely licensed GDSII/OASIS files and netlists (e.g. from SkyWater SKY130 or other open PDKs) make the best test fixtures.
- **Pick up a roadmap item.** See the README roadmap and issues labeled `good first issue`.
- **Propose ideas.** Open a discussion or a feature request issue before large changes.

## Development setup

```sh
git clone https://github.com/PratikBalaji/CONSTRUKT
cd CONSTRUKT
cargo build
cargo test
```

Before opening a pull request, please run:

```sh
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test --all
```

CI runs the same checks.

## Pull requests

1. Fork the repo and create a branch from `main`.
2. Keep PRs focused: one feature or fix per PR.
3. Add tests for new behavior, ideally against a small real layout or netlist.
4. Describe what changed and why in the PR template.

## Design principles

- **Native data is the source of truth.** Never rasterize or flatten geometry to answer a question that the source file can answer exactly.
- **Exact before approximate.** Use the spatial index and connectivity graph to verify what embeddings suggest.
- **Cite the source.** Every answer should point back to a cell, layer, net, and coordinates.

## License

By contributing, you agree that your contributions are licensed under the MIT License.
