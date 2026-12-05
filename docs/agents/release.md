# Cutting a release

A release is a version bump merged to `main`, a tag on it, and a GitHub release carrying the two exes and, since v2.3.0, the Linux CLI.

1. From an up-to-date `main`, switch to `release/vX-Y-Z` (the pre-push hook allows no dots in a branch name). Bump `[package] version` in `Cargo.toml`, run `cargo build --release` (it updates `Cargo.lock` and builds the exes the release attaches), and commit both files alone as `release: X.Y.Z`. Push, open a PR with that title, and squash-merge it (see #157). The commit hook refuses commits on `main`, so the bump takes a PR like every other change. Patch for a fix, minor for anything a user can newly do.
2. Pull `main`, tag the squash commit with an annotated tag (`git tag -a vX.Y.Z -m vX.Y.Z`), and push the tag.
3. Build the Linux CLI on the homelab, which has Docker but no Rust. The image must be Debian trixie: the prebuilt ONNX runtime needs glibc 2.38, which bookworm lacks.

   ```sh
   ssh homelab 'd=$(mktemp -d) && git clone -q --depth 1 -b vX.Y.Z https://github.com/Reuzehagel/draft-v2 $d/draft && docker run --rm -v $d/draft:/src -w /src rust:1-trixie bash -c "apt-get update -qq && apt-get install -y -qq libclang-dev && cargo build --release --no-default-features --bin draft-cli && ./target/release/draft-cli --version" && echo $d'
   scp homelab:<dir>/draft/target/release/draft-cli draft-cli-linux-x86_64
   ```

4. `gh release create vX.Y.Z target/release/draft.exe target/release/draft-cli.exe draft-cli-linux-x86_64 --title vX.Y.Z --notes-file <notes>`.

Check the built version with `target/release/draft-cli.exe --version`: it shares the crate version. `draft.exe` is a window program that prints nothing and never exits, so run from a shell it hangs the call and leaves a tray app that locks the exe against the next build. If `cargo build --release` fails with `Access is denied (os error 5)` on `draft.exe`, the user's running Draft holds it: ask him to quit it from the tray, since it is his live dictation tool.

## Notes

Written for users, not from the commit log: what changed for them, grouped under the area they would look in (`## Providers`, `## Settings`, …), with tests, docs and refactors left out. List every PR merged since the previous tag (`git log vPREV..HEAD --oneline`) and drop the ones a user can't notice. End with the `## Downloads` section, copied from the previous release (`gh release view vPREV`): it says which exe to download.

## The MSI is not shipped

Releases attach only the exes, by choice: users download `draft.exe` from the release page, so an installer would add a WiX toolchain and a second version to bump for no one who asked. `wix/` still builds one (`wix/README.md`), with `main.wxs` left at `Version="0.1.0"`.
