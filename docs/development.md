# Development

Needs Windows and stable Rust. See [CONTRIBUTING.md](../CONTRIBUTING.md) for the rules, including that everything in the repository is written in English.

```powershell
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
```

To review the screens without opening the window, save them as pictures in a folder that exists. Each one is also drawn at the size of a 1366×768 screen at 150 %:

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

## The real window

`scripts/try-window.ps1` opens the program on small screens, down to 640×480, which leaves less room than 1366×768 at 150 %. Then it reads its controls as a screen reader does, drops a file on it, installs the program, starts its daily check and uninstalls it. It changes the computer, so it only runs in the "window" job of the CI, which keeps the pictures. That machine has no NVIDIA card, so it does not install a driver.

## Release

`scripts/build-release.ps1` leaves both programs in `target\dist` with `SHA256SUMS.txt`. It removes the folders of the computer from them, and fails if one is left. For that reason the connections use the TLS of Windows: a library compiled from C would write its own folders.

The "Release" workflow runs the same script, after every check of the CI, scans the programs with Microsoft Defender (`scripts/scan.ps1`) and adds a proof of origin:

- **By hand**, from the Actions page, it only leaves the programs and the package manifests as artifacts of the run.
- **With a tag** such as `v0.2.0`, it also publishes the version. Before it:
  1. Put the version in `Cargo.toml`. The tag must be the same.
  2. Write its notes in `docs/releases/<version>.md`.
  3. Change "not released yet" to the date in [CHANGELOG.md](../CHANGELOG.md), and update the status of the README.

After publishing a version:

1. **winget:** download the `package-manifests` artifact of that run, check it with `winget validate --manifest <folder>` and `winget install --manifest <folder>`, which needs `winget settings --enable LocalManifestFiles` once in a terminal opened as administrator, and send the folder `manifests\a\AdolfotULS` to [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs) in a pull request.
2. **Scoop:** try `scoop install <folder>\justthedriver.json`, prepare a driver and check that the folder of drivers stays after an update (the saved options do not), and send the file to [ScoopInstaller/Extras](https://github.com/ScoopInstaller/Extras), which asks first for an issue with the package request.
3. **Signature:** the [SignPath Foundation](https://signpath.org/terms) signs open source programs for free. It only accepts projects that already have a release, asks for two-step verification in GitHub and for a "Code signing policy" section in the README, and somebody has to approve each signature.

`scripts/package-manifests.ps1` writes the manifests from `SHA256SUMS.txt`. Their addresses only work once the version is published.

## Exit codes of the NVIDIA installer

[NVIDIA documents them](https://docs.nvidia.com/datacenter/tesla/driver-installation-guide/windows.html): 0 is success, 1 is success with a restart needed, and any other value is a failure. That guide is about its data center drivers, which use the same installer. In a real installation we have only seen `0x80070005`.

## The `0x80070005` error

What we know from one computer with Windows 11 (build 26200):

- The step that fails is the last one of the NVIDIA installer (`AfterInstall`), which opens `HKLM\SOFTWARE` for writing.
- The permissions of the key are the ones of Windows, with full control for administrators. Even so, PowerShell as administrator gets the same error when it asks to write values in that key, without any NVIDIA file involved. So the removed components are not the cause, and the complete package should fail in the same way. That was not tried.
- Opening the key with the maximum access allowed works, and so does writing in `HKLM\SOFTWARE\NVIDIA Corporation`. This is how a filter of the registry behaves, not a permission.
- Among the filters loaded on that computer, the main suspect is `UCPD.sys`, a driver of Windows that protects some settings. It is not confirmed: that needs to compare with it turned off, which changes the security of Windows.

The driver and the sound are already installed when it happens, so the program checks the active version and returns 3.

A clean installation is different: the error comes after the installer removes the previous driver, and it stops there without installing the new one. When that leaves the card without a driver, the program opens the installer again without the clean option.

## The catalog of a modified driver

Windows only installs the driver without a warning if the catalog has every file that the `.inf` lists:

- By SHA-1, besides SHA-256. Without it, Windows finds no signature and rejects the driver (`0x800B0100`). `WinVerifyTrust` accepts the catalog anyway, so it is not enough as a check.
- As Windows installs them. The package has compressed files, such as `nvngx_dlssd.dl_`, and the catalog needs the hash of their content. If one is missing, Windows says that it cannot verify the publisher (`0xE000024B`).

The method compatible with Easy Anti-Cheat leaves files out on purpose, so that warning always appears with it.

To check a signed driver without installing it on the card, trust its certificate and run `pnputil /add-driver` as administrator. `C:\Windows\INF\setupapi.dev.log` has the reason if Windows rejects it. Remove the driver and the certificate afterwards.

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
