# Reference

Everything that JustTheDriver does and changes. The [README](../README.md) has the short version.

## The window

Open `JustTheDriver.exe`. Windows asks for administrator rights and a window guides you through these steps:

1. **Version:** the latest driver for your card, another version or a package on disk, which you can also drop on the window. Studio drivers are included.
2. **Components:** what you want to keep. Each one says what it does and what it needs, and selecting it adds that too. If the package has parts that the program does not know, it shows them before continuing.
3. **Preparation:** downloads the package, checks that NVIDIA signed it and trims it. You can cancel it.
4. **Tweaks:** installer options and optional system changes.
5. **Installation:** warns that this is an early version, lists the options that you chose, opens the NVIDIA installer and checks which version is active afterwards.

Packages are stored in `JustTheDriver-drivers`, next to the program. Preparing a version again replaces its trimmed folder. What was left unfinished there, for example by a power cut, is deleted when a day has passed and you prepare another one. The last settings are stored in `JustTheDriver.json` when you leave the tweaks page, and "Use previous settings" recovers them.

The prepared folder has its own `JustTheDriver.json` with the choices made for it, so a copy of the folder ("Copy folder…" on the last page) installs the same way on another computer with `justthedriver-cli install`. The programs to run before and after must exist there at the same path. Only install folders from people you trust: the programs inside run as administrator.

"Build one .exe…" puts the folder, its choices and this program in one file for your other computers. Building it takes a few minutes. The file asks for administrator rights, extracts the driver to a folder in Program Files, shows the choices and asks before installing. It checks again that NVIDIA signed the installer, which may need an internet connection, and deletes that folder when it ends. With `-y` it installs without questions, which accepts the NVIDIA license and the saved choices. Use `-y` from a terminal opened as administrator, or the messages can go to another console that closes at the end. Keep that terminal open until it finishes. It must stay under 4 GB, the limit of a Windows program. It is for personal use: the NVIDIA license does not allow sharing it.

The first page also offers:

- **Install JustTheDriver on this machine:** copies it to Program Files and adds it to the Start menu and to the installed apps list. If another copy is installed, the one that you opened can replace it from the same place, unless the installed one is newer.
- **Notify me about new drivers:** installs the program, if it is not installed yet, and creates a scheduled task that checks once a day. Each version is mentioned only once, and the notice waits while a game or a presentation uses the whole screen. It looks for Studio drivers if that option is selected on the first page.

`JustTheDriver.exe /install` installs the program without opening its window. It shows no messages and returns 0 if it worked. `--uninstall --quiet` removes it in the same way, with the packages that it downloaded and prepared.

"Show all versions" also lets you choose another card, for example to prepare a package for another computer. Before installing, the program warns you if the driver does not support your card.

When it opens, the program asks GitHub if there is a newer version of itself and shows a link. It does not download it.

## Tweaks

They are applied after the installation and need a restart. The program stores the previous values in `HKLM\SOFTWARE\JustTheDriver`, and "Undo applied tweaks" on the first page restores them. That key is deleted when nothing is left in it.

| Tweak | What it changes |
|---|---|
| DLSS indicator | `ShowDlssIndicator` of NGXCore. It is selected if the indicator is already on, and clearing it turns it off |
| Disable MPO | `OverlayTestMode` of DWM |
| Disable Ansel | Runs `NvCameraEnable.exe off`, included in the driver. If you change to a driver without that tool, undoing the tweaks leaves Ansel as it is |
| Disable HDCP | `RMHdcpKeyglobZero` of the card |
| Keep HDMI audio awake | Idle times of the NVIDIA audio device |
| Message signaled interrupts (MSI) | `MSISupported` of the device |
| Interrupt priority | `DevicePriority` of the device. "Default" removes it |
| Interrupt policy | `DevicePolicy` of the device, and `AssignmentSetOverride` with the chosen processors, from a list or as a hexadecimal value. Only the first 64 can be chosen |
| Do not start Display Container | The service changes to manual start |

You can also run a program before and after the installation. Write its full path and its arguments. The program waits for each one, and if the first one fails it does not install anything.

"Allow automatic restart" is cleared by default. If you select it, Windows closes every program and restarts one minute after an unattended installation that needs it. `shutdown /a` cancels it.

## Windows Update

While it installs, the program stops Windows from installing another graphics driver. It changes `SearchOrderConfig` of `DriverSearching` and the `ExcludeWUDriversInQualityUpdate` policy, and restores both values when the installation ends or fails, or if you close the console. If it was cut short, for example by a power cut, they are restored the next time you open the program. `justthedriver-cli install` only does it from a terminal opened as administrator.

## Options that change the driver

| Option | What it changes |
|---|---|
| Add hardware support | Adds the ID of a card to the driver list, with the settings of a similar card |
| Disable driver telemetry | `NvSupportTelemetry` in the `.inf` files |

Changing the driver breaks its Microsoft signature, so the program signs it again:

- It creates a certificate for that installation. The key exists only in memory and is discarded after signing.
- Windows then trusts that certificate, which is added to `Root` and `TrustedPublisher`. "Remove certificates" on the first page removes it.
- Programs such as `nvlddmkm.sys` are not modified and keep their own signature.
- "Use method compatible with Easy Anti-Cheat" leaves those programs out of the new signature, so only the original one counts. Because of that, Windows warns that it cannot verify the publisher, and the installation waits until you answer, also if it is unattended. If you refuse, the driver you had stays, unless a clean installation already removed it.
- Some games with anti-cheat may still reject a modified driver.

## Command line

`justthedriver-cli.exe` prepares and installs the same drivers without a window. Only the window installs the program, notifies about new versions and recovers the previous settings:

```powershell
justthedriver-cli build
justthedriver-cli install <package>-slim
```

| Command | What it does |
|---|---|
| `detect` | Shows the NVIDIA card, the installed driver, whether it is a Studio one and whether the computer is a laptop |
| `list` | Shows the latest available drivers and the page with their release notes |
| `cards [words]` | Shows the cards that NVIDIA lists, with the ID for `--product-id` and the series, which tells repeated names apart |
| `similar-cards <folder> [words]` | Shows the cards that a prepared driver supports, for `--like` and `--inf` |
| `components [--explain]` | Shows the components and whether they are kept. With `--explain`, also what each one does and needs |
| `download` | Downloads the driver and checks its signature |
| `build` | Creates the folder with the trimmed driver, without installing it |
| `install <folder>` | Installs a prepared folder and checks the active version |
| `copy <folder> <target>` | Copies a prepared folder with its choices |
| `bundle <folder> [--out <file.exe>]` | Joins a prepared folder and its choices in one `.exe` |
| `undo-tweaks` | Undoes the applied tweaks |
| `remove-certificates` | Removes the certificates of modified drivers |

Options of `build`:

| Option | Effect |
|---|---|
| `--file <package.exe>` | Uses a downloaded package |
| `--studio` | Looks for the Studio driver |
| `--driver <version>` | Downloads that version instead of the latest one |
| `--gpu <name>` or `--product-id <id>` | Looks for the driver of another card |
| `--profile <name>` | Starting selection: `all`, `recommended` (default) or `minimum`. The classic Control Panel is apart, with `--control-panel` |
| `--keep <ids>` and `--remove <ids>` | Changes the components, separated by commas |
| `--rules <file.toml>` | Uses your own rules |
| `--installer-telemetry` | Leaves the telemetry and the advertising of the NVIDIA installer on |
| `--clean` | The installer deletes your previous NVIDIA settings. |
| `--unattended` | The installer asks nothing. By using it you accept the NVIDIA license, found in `EULA.txt` |
| `--restart` | With `--unattended`, restarts Windows at the end of the installation if it is needed |
| `--remove-unknown <folders>` | Removes folders that the rules do not know, separated by commas |
| `--dry-run` | Shows the result without creating the folder. Without `--file`, it still downloads the package |
| `--out <folder>` | Chooses the output folder |

`build` also accepts the options of the next table, except the last two. It saves them in the folder and `install` uses them. What you type in `install` has priority over what is saved.

Options of `install`. All except `--control-panel` and the last two need a terminal opened as administrator. If the saved choices run programs or change the driver, it shows them and asks if you trust who prepared the folder. It does not ask about what you typed yourself:

| Option | Effect |
|---|---|
| `--control-panel` | Adds the classic Control Panel |
| `--tweaks <names>` | Applies system tweaks, separated by commas. `install --help` lists them |
| `--interrupt-priority <priority>` | `default`, `low`, `normal` or `high` |
| `--interrupt-policy <policy>` | Which processors handle the interrupts. `install --help` lists the values |
| `--processors <numbers>` | The processors of `specified-processors`, from 0 and separated by commas |
| `--run-before <command>` and `--run-after <command>` | Programs to run before and after installing |
| `--disable-driver-telemetry` | [Changes the driver](#options-that-change-the-driver) to turn off its telemetry |
| `--add-hardware <id> --like <id> [--inf <file>] [--name <name>]` | Changes the driver to support another card, with the settings of a similar one. `--like` also accepts `device.subsystem.vendor`, such as `2783.1435.10DE` |
| `--easy-anti-cheat` | Signs a modified driver with the method compatible with Easy Anti-Cheat. Windows shows a warning that you have to answer |
| `--restart` | Restarts Windows at the end if it is needed. Only for folders created with `build --unattended` |
| `--ignore-saved` | Does not use the choices saved in the folder |

Exit codes, for scripts. The single `.exe` uses them too:

| Code | Meaning |
|---|---|
| 0 | It worked. After an installation, the driver is active, or a restart that you allowed activates it |
| 1 | It failed, or a step after installing the driver failed. The message says which one |
| 2 | The command line is not valid. The single `.exe` returns 1 |
| 3 | The chosen version of the driver is active, but the NVIDIA installer reported an error. The message has its code. If that version was already installed, check that the installation was not cancelled |

To install without any questions:

```powershell
justthedriver-cli build --unattended --out driver
justthedriver-cli install driver
```

## What is kept

By default: the display driver, HDMI and DisplayPort audio, PhysX and the installer engine. The rules are in [rules/components.toml](../rules/components.toml).

- `--keep control-panel-libraries` keeps `NvCpl`, which only contains libraries of the classic Control Panel and does not install it. The NVIDIA App needs it.
- The classic Control Panel is not part of it, because NVIDIA no longer enables it on many cards. Select "Classic Control Panel", the second one of the list, or use `install --control-panel`.
- The NVIDIA App is left out. [You can add it](#the-nvidia-app).
- On laptops, NV Platform Controllers is kept too. Without it, some of them stay in a low power mode.
- If the graphics card has a USB-C port, use `--keep usb-c`.
- Folders that the rules do not know are kept, unless you clear them or use `--remove-unknown`.

## The NVIDIA App

It is optional. The app comes inside the driver package, so it is not a separate download. To install it with the driver:

- **In the window:** select "NVIDIA App" in the list of components. "All" selects it too.
- **In the command line:** `justthedriver-cli build --keep nvidia-app`, and then `install` as usual.

Selecting it adds what the app needs: FrameView, NV Container, NV Backend, MessageBus, ShadowPlay, Virtual Audio, DLISR, the Control Panel libraries and the telemetry. If you clear one of them in the window, the app is cleared too.

Installing a driver with the app was checked with 621.47. To remove it later, uninstall it from Windows: a driver without the app does not remove it.

## What changes in the package

- The folders of the removed components are left out. The legal texts of `NvApp`, or of `GFExperience` in older drivers, are kept, because the installer links to them.
- `setup.cfg`: references to files in those folders are removed and `EnableTelemetry=false` is added.
- `NVI2/presentations.cfg`: the advertising and tracking addresses are emptied.

## Known limits

- `NvTelemetry64.dll` is part of the display driver and always stays. The real effect of `EnableTelemetry=false` and `NvSupportTelemetry=0` is not confirmed yet.
- The version lookup uses undocumented NVIDIA services that can change. If that happens, use a package on disk.
- In Safe Mode, the NVIDIA installer skips some parts of the NVIDIA App without saying so. The program warns about it.
- The classic Control Panel comes with the driver, but NVIDIA does not enable it on many cards. The program adds it with DISM and it appears the next time you sign in. It cannot be added in Safe Mode. On those cards, a clean installation removes the one you had, and NVIDIA no longer updates it.
- The window is drawn by the processor, so that it stays open while the graphics driver is replaced.
- Some applications from the Microsoft Store isolate the programs that they open, and the NVIDIA installer fails there with `0x80070005`. The program notices it as administrator and does not install. Open it from File Explorer or the Start menu. [Why it happens](development.md#the-0x80070005-error).
- If a clean installation removes the previous driver and stops, the program opens the NVIDIA installer again, without the clean option.
- Without an NVIDIA driver, Windows does not know the name of the card. Choose it in "Show all versions" or with `--gpu`, or use a package on disk.
- An interrupted download starts again.
- About 5 GB of free space are needed.
- A prepared folder in a place where you can write, such as Downloads, can also be changed by any other program that you run, and its installer later runs as administrator. To avoid it, prepare the driver just before you install it, or install JustTheDriver in Program Files.
- Uninstalling the program deletes its folder the next time Windows restarts.

## How to go back

| To undo | Do this |
|---|---|
| The tweaks | "Undo applied tweaks" on the first page. Then restart |
| The certificate of a modified driver | First install an unmodified driver. Then "Remove certificates" on the first page. Windows keeps a copy of the modified driver, without using it, until you remove it with `pnputil` |
| The driver | Prepare the version you had, from the list or from a package on disk, and install it. "Perform a clean installation" also deletes the settings of the other one |
| The removed components | Prepare the same version again, choose "All" and install it, or run the original installer from the NVIDIA website |
| The block of Windows Update | It ends by itself. If the computer turned off in the middle, open the program once, or run the single `.exe` again and answer no |
| The program | First undo the tweaks and remove the certificates. Then uninstall it from the installed apps of Windows. If you already uninstalled it, open the downloaded program to undo them |

If the screen stays black, start Windows in Safe Mode and use "Roll Back Driver" in Device Manager if it is available. If not, uninstall the card there and select the option to remove its driver. Then restart normally and install the driver. These steps were not tested.
