---
name: walrust-pull-request
description: How to prepare a change for Walrust so the maintainer can read and merge it. Use before committing, opening a pull request, or changing releases, sign-in or calls.
---

# A pull request for Walrust

`CONTRIBUTING.md` has the basics. This adds what the maintainer asked for in reviews.

## One topic each

- One pull request does one thing. A fix, a feature and a build change are three.
- Branch from `main`, not from another open pull request.
- If it grew large, split it before opening it.

## What the maintainer decided

Do not change these unless an issue or the maintainer asks for it.

- **Releases are checked by hand.** CI builds, tests and packages. It does not publish.
- **The sign-in QR code has no logo on it**, so that it scans easily.
- **Echo cancellation is a choice in the settings**, not always on.

## Before opening it

```sh
cargo fmt
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

- Try what can be seen with `cargo run -- --demo`, and add a screenshot.
- Calls and screen sharing need a real account and real devices: the tests do not show that
  they work. On Linux, say on which system and desktop you tried them, or that you did not.
- Say what was not tested.
- No phone numbers, chat content or keys in code, tests or pictures.

## Writing it

- Commit titles and the description are plain English or Indonesian: what changes for the
  user, then why.
- New text on screen is written in Indonesian in the source and translated in every file
  under `lang/`. `cargo test lang` lists what is missing.
- A new database change is a new entry at the end of `MIGRATIONS` in `src/store/schema.rs`.
  Never edit a released one.
