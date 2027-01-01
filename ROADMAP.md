# Roadmap

The main features are written. What is missing is mostly testing them on real computers and publishing the first release.

A marked item was checked. If it says "in tests", nobody has seen it in a real installation yet.

Say in an issue which item you are working on. Items marked with **Help wanted** need a computer that we do not have.

## 1. Prove it on real computers

Installing changes the driver of the computer. Create a restore point first and keep the package of your current driver at hand.

- [x] Unattended installation of a trimmed driver, from the folder and from the single `.exe`, over the same version.
- [x] Secure Boot: no code integrity events (3076 or 3077) about the driver after a restart.
- [ ] Change to a newer and to an older version.
- [ ] Installation with the NVIDIA window, and a clean installation.
- [ ] Installation with the NVIDIA App. Preparing it with everything that it needs was checked with 621.47.
- [ ] Sound over HDMI and DisplayPort with the trimmed driver.
- [ ] Each tweak after a restart, and undoing it.
- [ ] Classic Control Panel after signing in again.
- [ ] A driver without telemetry, signed by JustTheDriver.
- [ ] The notice of a new driver, and with a full screen game open.
- [ ] Programs that run before and after the installation, and the automatic restart.
- [ ] Installing from a copied folder, and with the single `.exe` on a computer without JustTheDriver.
- [ ] Dropping a package on the window from Explorer.
- [ ] Safe Mode: the warning about the classic Control Panel, and the steps of "How to go back".
- [ ] **Help wanted:** Windows 10 ([#7](https://github.com/AdolfotULS/justthedriver/issues/7)).
- [ ] **Help wanted:** laptops, with one and with two graphics cards ([#8](https://github.com/AdolfotULS/justthedriver/issues/8)).
- [ ] **Help wanted:** other GeForce series, and a computer with a Studio driver.
- [ ] **Help wanted:** a card that the driver does not list, to test "Add hardware support" ([#10](https://github.com/AdolfotULS/justthedriver/issues/10)).
- [ ] **Help wanted:** a game with Easy Anti-Cheat and a modified driver.

## 2. Open problems

- [ ] On one computer, the NVIDIA installer ends with `0x80070005` after installing the driver, because Windows does not let it open `HKLM\SOFTWARE` for writing. Find out what blocks the key and if the complete NVIDIA package fails in the same way.
- [x] An empty `HKLM\SOFTWARE\JustTheDriver` key stayed after an installation. Checked in tests.
- [ ] Confirm the exit codes of the NVIDIA installer. We take 1 as "a restart is needed".
- [x] An unattended installation ended with exit code 0 when the NVIDIA installer reported an error but the driver was active. It is now 3, [with the other codes](docs/reference.md#command-line). Checked in tests.

## 3. Quality

- [x] Pictures of the window in the README, without NVIDIA images or personal data.
- [x] Check the dependencies for known vulnerabilities and propose their updates automatically.
- [x] Pin the GitHub Actions to exact commits.
- [ ] **Help wanted:** use the whole window with Narrator or another screen reader ([#9](https://github.com/AdolfotULS/justthedriver/issues/9)).
- [ ] Small screens: 1366×768 with 150 % scaling ([#11](https://github.com/AdolfotULS/justthedriver/issues/11)).
- [ ] Scan the programs with an antivirus and report false positives.

## 4. First release

- [x] Workflow that builds both programs in GitHub Actions, with their SHA-256 and a proof of origin. Checked by hand.
- [ ] Publish a version with a `v*` tag.
- [x] Build without the folders of the computer that compiles.
- [x] Changelog and release notes: what is tested, what is not and how to undo it.
- [ ] See the notice of a new version of JustTheDriver, which needs a first release.
- [x] Explain the SmartScreen warning.
- [ ] Sign the programs.
- [ ] Publish in winget and Scoop.

## Out of scope

- Windows 7 and 8, and 32-bit systems. Current drivers do not support them.
- Own download servers. The driver always comes from NVIDIA.
- Sharing drivers or trimmed packages.
- Changing NVIDIA programs, for example to remove the limit of NVENC sessions.
- Disabling Secure Boot, memory integrity or signature checks.
