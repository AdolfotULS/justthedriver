# Development

Needs Windows and stable Rust. See [CONTRIBUTING.md](../CONTRIBUTING.md) for the rules, including that everything in the repository is written in English.

```powershell
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
```

To review the screens without opening the window, save them as pictures in a folder that exists:

```powershell
$env:JUSTTHEDRIVER_SHOTS = "C:\screens"
cargo test draws_every_screen -- --ignored
```

To check the signature of a real modified driver, point `JUSTTHEDRIVER_PACKAGE` to a copy of a trimmed package. The test does not install it or trust its certificate:

```powershell
$env:JUSTTHEDRIVER_PACKAGE = "C:\package-slim"
cargo test signs_a_real_driver -- --ignored
```

`reads_a_real_installer` works the same way: it extracts the installer in `JUSTTHEDRIVER_BUNDLE` and compares it with the folder in `JUSTTHEDRIVER_PACKAGE`.

## Release

`scripts/build-release.ps1` leaves both programs in `target\dist` with `SHA256SUMS.txt`. It removes the folders of the computer from them, and fails if one is left. For that reason the connections use the TLS of Windows: a library compiled from C would write its own folders.

The "Release" workflow runs the same script, after every check of the CI, and adds a proof of origin:

- **By hand**, from the Actions page, it only leaves the programs as an artifact of the run.
- **With a tag** such as `v0.2.0`, it also publishes the version. Before it:
  1. Put the version in `Cargo.toml`. The tag must be the same.
  2. Write its notes in `docs/releases/<version>.md`.
  3. Change "not released yet" to the date in [CHANGELOG.md](../CHANGELOG.md), and update the status of the README.

## Dependencies

- The "Dependencies" workflow looks for known vulnerabilities in every change and each week. [deny.toml](../deny.toml) limits it to what the Windows programs use.
- Dependabot proposes updates each week, for Rust and for the actions. The actions are pinned to a commit, with their version in a comment.

## Modules

| Module | Responsibility |
|---|---|
| `folders` | Find the Windows folders |
| `gpu` | Detect the card and the Windows version |
| `catalog` | Look up and download drivers |
| `signature` | Check the NVIDIA signature |
| `archive` | Read and extract the package |
| `components` | Decide what is kept |
| `manifest` | Change the XML files and check dependencies |
| `inf` | Change the driver description files |
| `resign` | Sign a modified driver and manage its certificate |
| `slim` | Create the final folder |
| `bundle` | One `.exe` with a prepared folder |
| `storage` | Copy folders and check the free space |
| `install` | Open the installer and check the result |
| `tweaks` | Apply and undo the system tweaks |
| `updates` | Block the drivers of Windows Update during the installation |
| `choices` | What the user chose for an installation |
| `programs` | Run the programs before and after the installation |
| `drop` | Receive files dropped on the window |
| `machine` | Install the program and notify about new drivers |
| `registry` | Read and write the registry |
| `powershell` | Run fixed PowerShell scripts |
| `progress` | Progress and cancellation |
| `console` | What the console shows and asks before installing |
| `app` | Window |
