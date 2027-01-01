# Contributing

Thank you for helping. You do not need to write code: testing JustTheDriver on your computer and reporting the result is one of the most useful things you can do.

## Ways to help

| You want to | Do this |
|---|---|
| Report that something works or fails on your computer | Open a "Test report" issue |
| Report a bug | Open a "Bug report" issue |
| Propose a feature | Open a "Feature request" issue before writing code |
| Write code | Pick an item of [ROADMAP.md](ROADMAP.md) and say in an issue that you are working on it |
| Report a security problem | Follow [SECURITY.md](SECURITY.md). Do not open a public issue |

## Language

Everything in this repository is written in English: code, comments, tests, interface texts, error messages, docs, commit messages, branches, issues and pull requests. It does not have to be perfect.

## Set up the project

You need Windows 10 or 11 and stable Rust. An NVIDIA card is only needed to install a driver.

1. Fork the repository and create a branch from `main`.
2. Make the change. [docs/development.md](docs/development.md) says what each module does.
3. Run the same checks as CI:

   ```powershell
   cargo fmt --check
   cargo clippy --locked --all-targets -- -D warnings
   cargo test --locked
   ```

4. Open a pull request that says what changes, why and how you checked it.

## Rules

- Keep each pull request about one thing.
- Add a test for new logic. Tests must not install drivers, trust certificates or write to the real registry.
- If you change the window, review its screens as pictures. [docs/development.md](docs/development.md) explains how.
- If you change what the program does, update [docs/reference.md](docs/reference.md). If the people who use it will notice, add a line to [CHANGELOG.md](CHANGELOG.md).
- Say what you tested on a real computer and what you did not.
- Do not commit files from NVIDIA packages, such as drivers, libraries or images.
- Do not copy code, texts or images from other programs unless their license allows it.

## License of your contributions

Unless you say otherwise, any contribution that you send to be included in this project is licensed under both MIT and Apache 2.0, as defined in the Apache 2.0 license, without additional terms.
