# Contributing to ifPDF Engine

This page says how a change gets into ifPDF Engine and what it must keep.

## How changes get in

Development happens in a private repository; this public repository receives an export of it
after each change. A pull request is not merged here: once it is accepted, its commits are
applied to the development repository with you kept as their author, and the pull request is
closed with a link to the exported commit that carries the change. An exported commit is a
snapshot of the whole public tree, so the public history shows the change, not your individual
commits.

## Licence

ifPDF Engine is licensed under the Apache License 2.0: see [`LICENSE`](LICENSE). Contributions
are taken under the same licence, inbound = outbound: by Section 5 of the licence, a
contribution you submit for inclusion is under its terms, without any additional terms or
conditions.

## Sign-off

Every commit carries a sign-off line whose email is the commit's author email:

```text
Signed-off-by: Your Name <you@example.com>
```

`git commit -s` adds it. By signing off you certify the
[Developer Certificate of Origin 1.1](https://developercertificate.org/): you wrote the change
or otherwise have the right to submit it under the project's open source licence, and you
agree that a record of it, your sign-off included, is public and kept.

The `dco` job of the pull-request workflow checks every commit of a pull request, merge commits
aside. To add a missing sign-off, run `git commit --amend -s` for the last commit or
`git rebase --signoff <base>` for several, then push the branch again.

## Clean room

- No code from Ghostscript, no translation of it and no close paraphrase of it. Do not read
  Ghostscript sources to write a contribution: Ghostscript is an external program whose output
  a change may be compared with, nothing more.
- No GPL or AGPL code, and no dependency under either licence.
- MuPDF, Ghostscript, qpdf and veraPDF are used only as external command-line tools in tests.

## What a change must keep

- The standard first: ISO 32000-2, ICC.1 / ISO 15076-1, PDF/X.
- The same input and options give byte-identical output.
- Broken input gives an error, not a crash.

## Before you open a pull request

Run the commands of the `test` job of [`.github/workflows/pr.yml`](.github/workflows/pr.yml),
with the Rust toolchain that job installs:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --no-fail-fast
cargo test -p ifpdf-cos --test golden
cargo test --release -p ifpdf-separate --test files -- --include-ignored
```

The workflow runs the same commands on GitHub-hosted runners for every pull request.

## Issues

Attach to an issue:

- the full command line;
- the version printed by `ifpdf --version`;
- a file that shows the problem, if it may be shared; otherwise a description of it.

Never attach private or confidential files: issues are public.
