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

| Module | Responsibility |
|---|---|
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
