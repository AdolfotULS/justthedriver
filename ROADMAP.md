# Roadmap

The main features are written. What is missing is mostly testing them on real computers and publishing the first release.

Say in an issue which item you are working on. Items marked with **Help wanted** need a computer that we do not have.

## 1. Prove it on real computers

Installing changes the driver of the computer. Create a restore point first and keep the package of your current driver at hand.

- [x] Unattended installation of a trimmed driver, from the folder and from the single `.exe`, over the same version.
- [x] Secure Boot: no code integrity events (3076 or 3077) about the driver after a restart.
- [ ] Change to a newer and to an older version.
- [ ] Installation with the NVIDIA window, and a clean installation.
- [ ] Sound over HDMI and DisplayPort with the trimmed driver.
- [ ] Each tweak after a restart, and undoing it.
- [ ] Classic Control Panel after signing in again.
- [ ] A driver without telemetry, signed by JustTheDriver.
- [ ] The notice of a new driver, and with a full screen game open.
- [ ] **Help wanted:** Windows 10.
- [ ] **Help wanted:** laptops, with one and with two graphics cards.
- [ ] **Help wanted:** other GeForce series, and a computer with a Studio driver.
- [ ] **Help wanted:** a card that the driver does not list, to test "Add hardware support".
- [ ] **Help wanted:** a game with Easy Anti-Cheat and a modified driver.

## 2. Open problems

- [ ] On one computer, the NVIDIA installer ends with `0x80070005` after installing the driver, because Windows does not let it open `HKLM\SOFTWARE` for writing. Find out what blocks the key and if the complete NVIDIA package fails in the same way.
- [ ] An empty `HKLM\SOFTWARE\JustTheDriver` key stays after an installation.
- [ ] Confirm the exit codes of the NVIDIA installer. We take 1 as "a restart is needed".

## 3. Quality

- [ ] **Help wanted:** use the whole window with Narrator or another screen reader.
- [ ] Small screens: 1366×768 with 150 % scaling.
- [ ] Scan the programs with an antivirus and report false positives.

## 4. First release

- [ ] Workflow that builds both programs in GitHub Actions and publishes them with their SHA-256 and a proof of origin.
- [ ] Sign the programs, and explain the SmartScreen warning until then.
- [ ] Publish in winget and Scoop.

## Out of scope

- Windows 7 and 8, and 32-bit systems. Current drivers do not support them.
- Own download servers. The driver always comes from NVIDIA.
- Sharing drivers or trimmed packages.
- Changing NVIDIA programs, for example to remove the limit of NVENC sessions.
- Disabling Secure Boot, memory integrity or signature checks.
