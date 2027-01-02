# JustTheDriver

Clean NVIDIA driver installs for Windows. JustTheDriver downloads the official driver and installs only the components that you choose. By default it leaves out the NVIDIA App, the telemetry client and the extras, and you can add any of them.

<p>
  <img src="docs/images/driver.png" width="32%" alt="First page: the card, the installed driver, and the choice between the best driver, another version or a file on disk">
  <img src="docs/images/components.png" width="32%" alt="Second page: the list of components, with only the display driver, HDMI audio and PhysX selected, and what the NVIDIA App does and needs">
  <img src="docs/images/tweaks.png" width="32%" alt="Fourth page: the installation tweaks, each with a short explanation">
</p>

> [!WARNING]
> **This is an early version and it can be unstable.** It replaces the graphics driver as administrator, and it was only tried on one desktop computer. An installation can fail, or leave you with a black screen or without the NVIDIA driver until you install it again. Save your work, create a restore point and keep the installer of your current driver before you use it. Do not use it on a computer that you cannot afford to repair. It comes without any warranty, and you use it at your own risk.

- **Choose the driver:** Game Ready or Studio, the latest version or an older one, or a package that you already have.
- **Choose the components:** each one has an explanation, and selecting one adds what it needs.
- **Install the NVIDIA App, if you want it:** select "NVIDIA App" in the list of components and its parts are added. [What it brings](docs/reference.md#the-nvidia-app).
- **Install without questions:** from the window, from the command line or with a single `.exe` for your other computers.
- **Keep the original signature:** the driver files are not modified unless you choose an option that [changes the driver](docs/reference.md#options-that-change-the-driver).
- **Undo it:** the program stores the previous values of the system tweaks and can restore them.

JustTheDriver is free and open source, and it needs help from people with other cards and computers. See [how to help](#how-to-help).

## Status

> The first public versions are [published](https://github.com/AdolfotULS/justthedriver/releases), and they can be unstable. These results are from one desktop computer with Windows 11 and a GeForce RTX 4070 SUPER.

| Tested | Not tested yet |
|---|---|
| Preparing Game Ready 621.47, with and without the NVIDIA App, Studio 621.47 and 546.65, the oldest version of the list | Installing a complete driver, with every component |
| Unattended installation of the trimmed 621.47 over the same version, with the driver working after a restart. Changing to 621.40 and back, and installing the NVIDIA App | Changing between versions that are further apart |
| A clean installation, unattended and with the NVIDIA window | |
| Building the single `.exe` and installing with `-y` on the same computer | Installing with that `.exe` on another computer |
| Installing a driver without telemetry, and one with an added card ID, signed on this computer, and going back to the original | A modified driver with a game that has anti-cheat, the method compatible with Easy Anti-Cheat, and a card that the driver does not list |
| Applying the tweaks and undoing them, comparing the registry. Message signaled interrupts and disabling Ansel, checked after restarting the card | The visible effect of the others, and all of them after restarting Windows |
| Installing from a copied folder, with programs that run before and after | The automatic restart |
| Blocking the drivers of Windows Update and restoring the values, also after a real installation | |
| Installing and uninstalling the program, with its daily check. The notice of a new driver, which waits while a window uses the whole screen | The notice with a real game open |
| The controls of the main pages with only the keyboard, in automatic tests | Narrator |
| Every page with the room of a 1366×768 screen at 150 %, on the real computer. The first page on small screens, down to 640×480, and dropping a file on it, on a test machine without an NVIDIA card | Dropping a file from Explorer |
| A scan of both programs with Microsoft Defender in each build | Other antivirus programs |
| | Windows 10 and laptops |

In earlier tests on that computer the NVIDIA installer ended with `0x80070005` (access denied). [The cause](docs/development.md#the-0x80070005-error) was how the tests were started: from a packaged application that isolates the registry. The complete NVIDIA package fails there in the same way, and both end without errors outside of it. As administrator, the program now notices it and does not install. Open it from File Explorer, the Start menu or a normal terminal.

[ROADMAP.md](ROADMAP.md) has the pending work, and [CHANGELOG.md](CHANGELOG.md) what changes in each version.

## Get started

You need 64-bit Windows 10 or 11, an NVIDIA card and about 5 GB of free space.

1. Download `JustTheDriver.exe` from the [releases](https://github.com/AdolfotULS/justthedriver/releases), or `justthedriver-cli.exe` for the command line. You can also [build them](#build-it-yourself).
2. [Check the download](#check-the-download).
3. Open it and follow the five steps: version, components, preparation, tweaks and installation.

Save your work and create a restore point first. The screen can flicker or go black for some seconds while the driver is replaced. [How to go back](docs/reference.md#how-to-go-back) explains how to undo each change.

To install with `justthedriver-cli.exe` without any questions, which accepts the NVIDIA license, run this in the folder that has it:

```powershell
.\justthedriver-cli build --unattended --out driver
.\justthedriver-cli install driver
```

To install the NVIDIA App too, add `--keep nvidia-app` to the first command.

[docs/reference.md](docs/reference.md) describes every option, what each one changes and the known limits.

## Check the download

The programs are not signed with a paid certificate, so Windows does not know who made them. SmartScreen can say "Windows protected your PC", and the administrator prompt says "Unknown publisher". That warning means that the file is new or not common. It does not say that it is safe or dangerous, so check it yourself:

1. Compare the result of this command with the line of `SHA256SUMS.txt` in the same release. Capital and small letters are the same:

   ```powershell
   Get-FileHash .\JustTheDriver.exe
   ```

2. With the [GitHub command line](https://cli.github.com), check that GitHub built that file from the code of this repository:

   ```powershell
   gh attestation verify .\JustTheDriver.exe --repo AdolfotULS/justthedriver
   ```

If both are correct, select "More info" and "Run anyway". If one is not, delete the file and [tell us](SECURITY.md). Do not turn SmartScreen or your antivirus off.

## Build it yourself

You need [Rust](https://rustup.rs) with the Microsoft C++ build tools.

```powershell
git clone https://github.com/AdolfotULS/justthedriver
cd justthedriver
cargo build --release
```

The programs are in `target\release`.

## How to help

- **Try it and tell us.** A result on another card, a laptop or Windows 10 is as useful as code. Use the "Test report" issue form.
- **Report a bug** with the card, the driver version, the Windows version and the messages of the program.
- **Pick something from the [roadmap](ROADMAP.md).** [CONTRIBUTING.md](CONTRIBUTING.md) explains how, and [docs/development.md](docs/development.md) describes the code.

Report security problems in private, as [SECURITY.md](SECURITY.md) says.

## License

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your choice.

JustTheDriver is an independent project. It is not affiliated with, sponsored by or endorsed by NVIDIA, and it does not redistribute its files. NVIDIA, GeForce and RTX are trademarks of NVIDIA Corporation. The driver is covered by the NVIDIA license.
