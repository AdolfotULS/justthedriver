# Changelog

What changes in each version for the people who use it. The notes of each release are in [docs/releases](docs/releases).

## 0.2.3 (2027-01-02)

- The NVIDIA installer ended with the error `0x80070005` when another application had opened JustTheDriver and Windows isolated it, as with some from the Microsoft Store. The program now notices it as administrator, and says how to open it instead of starting an installation that fails halfway.
- The notice of a new driver opens above the other windows. Before, it could stay hidden behind them.

## 0.2.2 (2027-01-02)

Fixes found by installing drivers on a real computer:

- A modified driver, without telemetry or with an added card, is now installed. Before, Windows rejected its signature, and the original driver stayed although the program said that it had worked.
- A clean installation no longer leaves the computer without a driver when the NVIDIA installer stops after removing the previous one.
- The program finds the card when it has no NVIDIA driver.
- The method compatible with Easy Anti-Cheat says that Windows shows a warning.

## 0.2.1 (2027-01-01)

- The window, the command line and the single `.exe` warn, before installing, that this is an early version and it can be unstable.

## 0.2.0 (2027-01-01)

First public version. It is an early version and it can be unstable.

### What it does

- Finds, downloads and checks the official driver, Game Ready or Studio, or uses a package on disk.
- Chooses the components, with an explanation of each one and what it needs. The NVIDIA App is optional.
- Installs from the window, from the command line or with a single `.exe`, also without questions.
- Applies system tweaks and undoes them.
- Adds the ID of a card, or turns off the telemetry of the driver, and signs the driver again.
- Blocks the graphics drivers of Windows Update while it installs.
- Notifies about new drivers, if you ask for it.

### Since the first code published in this repository

- An empty `HKLM\SOFTWARE\JustTheDriver` key no longer stays after an installation.
- The command line returns 3 when the driver is active but the NVIDIA installer reported an error.
- The NVIDIA App also brings FrameView, which its overlay uses, and each component says what it needs.
- The processors for the interrupts can be typed as a hexadecimal value.
- "Use previous settings" also works if you only copied a folder or built the single `.exe`.
- A downloaded copy of the program can replace the installed one.
- The command line can look for cards, show what each component does and leave the telemetry of the installer on.
- The Windows folders and the environment of PowerShell no longer depend on variables that another program can change.
- Unfinished files are deleted after a day, and the original files of a modified driver are recovered after a cut.
- Screen readers announce the page, the progress and the errors, and read the explanation of each option.
- The connections use the TLS and the trusted certificates of Windows.
- The programs are built in GitHub Actions, scanned with Microsoft Defender, with their SHA-256 and a proof of origin.
- `--uninstall --quiet` uninstalls the program without questions.
- "Undo applied tweaks" no longer fails every time when the current driver has no Ansel.
- The command line also warns about the NVIDIA App in Safe Mode.
- A cut while the choices are saved no longer damages them.
