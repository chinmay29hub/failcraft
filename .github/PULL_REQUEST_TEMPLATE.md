## What and why

<!-- What does this change, and why? Link the issue it closes. -->

## How I checked it

Check the row matching your setup tier in `CONTRIBUTING.md`:

- [ ] Docs and stories only: `pnpm lint` passes
- [ ] Web UI or engine: `make test`, `pnpm lint`, `cargo fmt --check` and `cargo clippy --locked --workspace --all-targets -- -D warnings` pass
- [ ] CLI, real mode or Kubernetes: `make ci` passes locally
- [ ] New behaviour has a test (unit, golden or Playwright)
- [ ] UI changes: I looked at the page in a browser, on desktop and on a 375px-wide screen

## Engine or result changes

<!-- Skip if you did not touch engine/, sims/ or testdata/. -->

- [ ] A changed golden is intended, and the diff is explained above (a changed golden means changed engine behaviour)
- [ ] If the engine version needs to change, I say so here and leave the bump to the maintainer

## Docs

- [ ] README, docs or `CHANGELOG.md` updated where the change is user-visible
- [ ] Commit messages follow [Conventional Commits](https://www.conventionalcommits.org)
