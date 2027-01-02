# Roadmap

The main features are written. What is missing is mostly testing them on real computers.

A marked item was checked. If it says "in tests", nobody has seen it in a real installation yet.

Say in an issue which item you are working on. Items marked with **Help wanted** need a computer that we do not have.

## 1. Prove it on real computers

Installing changes the driver of the computer. Create a restore point first and keep the package of your current driver at hand.

- [x] Unattended installation of a trimmed driver, from the folder and from the single `.exe`, over the same version.
- [x] Secure Boot: no code integrity events (3076 or 3077) about the driver after a restart.
- [x] Change to an older and to a newer version: 621.47, 621.40 and 621.47 again.
- [x] Unattended clean installation.
- [x] Clean installation with the NVIDIA window.
- [x] Installation with the NVIDIA App 11.0.9, which opens.
- [ ] Sound over HDMI and DisplayPort with the trimmed driver. Windows shows the devices working, but nobody listened to them.
- [ ] Each tweak after restarting Windows. Applying and undoing them was checked, and two of them after restarting only the card.
- [ ] Classic Control Panel after signing in again.
- [x] A driver without telemetry, signed by JustTheDriver, and going back to the original.
- [ ] The method compatible with Easy Anti-Cheat. Windows shows its warning, and nobody has accepted it yet.
- [x] The notice of a new driver. It waits while a window uses the whole screen, and appears once for each version.
- [ ] The notice with a real full screen game open.
- [x] Programs that run before and after the installation, and installing from a copied folder.
- [ ] The automatic restart.
- [ ] Installing with the single `.exe` on a computer without JustTheDriver.
- [ ] Dropping a package on the window from Explorer. The real window takes a file that another program drops on it.
- [ ] Safe Mode: the warning about the classic Control Panel, and the steps of "How to go back".
- [ ] **Help wanted:** Windows 10 ([#7](https://github.com/AdolfotULS/justthedriver/issues/7)).
- [ ] **Help wanted:** laptops, with one and with two graphics cards ([#8](https://github.com/AdolfotULS/justthedriver/issues/8)).
- [ ] **Help wanted:** other GeForce series, and a computer with a Studio driver.
- [ ] **Help wanted:** a card that the driver does not list, to test "Add hardware support" ([#10](https://github.com/AdolfotULS/justthedriver/issues/10)).
- [ ] **Help wanted:** a game with Easy Anti-Cheat and a modified driver.

## 2. Open problems

- [x] The NVIDIA installer ended with `0x80070005` on one computer. The tests were started from a packaged application that isolates the registry, and the complete NVIDIA package fails there too. The program now refuses to install in that case. [The evidence](docs/development.md#the-0x80070005-error).
- [x] An empty `HKLM\SOFTWARE\JustTheDriver` key stayed after an installation. Checked in tests.
- [x] Confirm the exit codes of the NVIDIA installer. NVIDIA documents 1 as "a restart is needed" [for its data center drivers](docs/development.md#exit-codes-of-the-nvidia-installer).
- [x] An unattended installation ended with exit code 0 when the NVIDIA installer reported an error but the driver was active. It is now 3, [with the other codes](docs/reference.md#command-line). Checked in tests.

## 3. Quality

- [x] Pictures of the window in the README, without NVIDIA images or personal data.
- [x] Check the dependencies for known vulnerabilities and propose their updates automatically.
- [x] Pin the GitHub Actions to exact commits.
- [ ] **Help wanted:** use the whole window with Narrator or another screen reader ([#9](https://github.com/AdolfotULS/justthedriver/issues/9)).
- [x] Open, install and uninstall the program on a real desktop, and start its daily check, in each change. That machine has no NVIDIA card.
- [ ] Small screens: 1366×768 with 150 % scaling ([#11](https://github.com/AdolfotULS/justthedriver/issues/11)). The first page fits with less room than that; the others were only drawn in tests.
- [x] Scan the programs with Microsoft Defender in each build. It detects nothing.

## 4. First release

- [x] Workflow that builds both programs in GitHub Actions, with their SHA-256 and a proof of origin. Checked by hand.
- [x] Publish a version with a `v*` tag.
- [x] Build without the folders of the computer that compiles.
- [x] Changelog and release notes: what is tested, what is not and how to undo it.
- [x] See the notice of a new version of JustTheDriver: 0.2.0 offers 0.2.1. Checked in tests, with the real answer of GitHub.
- [x] Explain the SmartScreen warning.
- [ ] Sign the programs. [The free option](docs/development.md#release) needs a published release.
- [ ] Publish in winget and Scoop. Each build writes the manifests.

## Out of scope

- Windows 7 and 8, and 32-bit systems. Current drivers do not support them.
- Own download servers. The driver always comes from NVIDIA.
- Sharing drivers or trimmed packages.
- Changing NVIDIA programs, for example to remove the limit of NVENC sessions.
- Disabling Secure Boot, memory integrity or signature checks.
