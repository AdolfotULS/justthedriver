use std::{
    collections::BTreeSet,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, GetActiveProcessorCount};

use crate::{
    folders,
    gpu::{self, DeviceKind, NvidiaDevice},
    registry::{Root, Value},
};

pub const PROGRAM_KEY: &str = r"SOFTWARE\JustTheDriver";
const JOURNAL: &str = "Undo";
const DRIVER_SERVICE: &str = r"SYSTEM\CurrentControlSet\Services\nvlddmkm";
const CONTAINER_SERVICE: &str = r"SYSTEM\CurrentControlSet\Services\NVDisplay.ContainerLocalSystem";
const MANUAL_START: u32 = 3;
const NGX_KEY: &str = r"SOFTWARE\NVIDIA Corporation\Global\NGXCore";
const DLSS_INDICATOR: &str = "ShowDlssIndicator";
const SHOW_DLSS: u32 = 1024;
const SINGLE_PLANE: u32 = 5;
/// Inside the folder of the driver.
const ANSEL_TOOL: &str = r"NvCamera\NvCameraEnable.exe";

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, clap::ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
pub enum Tweak {
    /// Shows in games which DLSS version is in use
    DlssIndicator,
    /// Hides that indicator, even if another program turned it on
    DlssIndicatorOff,
    /// Disables Multiplane Overlay
    DisableMpo,
    /// Disables the in-game screenshot tool
    DisableAnsel,
    /// Disables HDCP; protected video may lose quality
    DisableHdcp,
    /// Keeps HDMI audio awake
    AudioAlwaysOn,
    /// Uses message signaled interrupts
    MessageInterrupts,
    /// Does not start NVIDIA Display Container with Windows
    ManualContainer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum InterruptPriority {
    Default,
    Low,
    Normal,
    High,
}

/// In the order of the `IRQ_DEVICE_POLICY` values of Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum InterruptPolicy {
    Default,
    AllCloseProcessors,
    OneCloseProcessor,
    AllProcessors,
    SpecifiedProcessors,
    SpreadAcrossProcessors,
}

/// How the interrupts of the card are handled. `None` leaves what the computer has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Interrupts {
    pub priority: Option<InterruptPriority>,
    pub policy: Option<InterruptPolicy>,
    /// One bit per processor. Only `SpecifiedProcessors` uses it.
    pub processors: u64,
}

impl Interrupts {
    pub fn is_empty(&self) -> bool {
        self.priority.is_none() && self.policy.is_none()
    }

    pub fn check(&self) -> Result<()> {
        if self.policy == Some(InterruptPolicy::SpecifiedProcessors) {
            ensure!(self.processors != 0, "Select at least one processor.");
            ensure!(
                self.processors & !available_processors() == 0,
                "This computer does not have all the selected processors."
            );
        }
        Ok(())
    }
}

/// One bit for each processor of the first group, the only one that the setting can use.
pub fn available_processors() -> u64 {
    let count = unsafe { GetActiveProcessorCount(0) };
    u64::MAX >> (64 - count.clamp(1, 64))
}

struct Change {
    key: String,
    name: &'static str,
    /// `None` removes the value.
    value: Option<Value>,
}

#[derive(Default, Serialize, Deserialize)]
struct Journal {
    ansel: bool,
    entries: Vec<Previous>,
}

#[derive(Serialize, Deserialize)]
struct Previous {
    key: String,
    name: String,
    value: Option<Value>,
}

/// Returns whether something was different before.
pub fn apply(root: &Root, tweaks: &BTreeSet<Tweak>, interrupts: &Interrupts) -> Result<bool> {
    let devices = gpu::nvidia_devices();
    let mut changes = changes(tweaks, &devices);
    changes.extend(interrupt_changes(interrupts, &devices));
    let mut changed = apply_changes(root, changes)?;
    if tweaks.contains(&Tweak::DisableAnsel) {
        let tool = ansel_tool(root)?;
        let mut journal = load(root)?;
        journal.ansel = true;
        save(root, &journal)?;
        set_ansel(&tool, false)?;
        changed = true;
    }
    Ok(changed)
}

pub fn shows_dlss_indicator(root: &Root) -> bool {
    root.read(NGX_KEY, DLSS_INDICATOR)
        .is_ok_and(|value| value.is_some_and(|value| value != Value::dword(0)))
}

pub fn can_undo(root: &Root) -> bool {
    root.read(PROGRAM_KEY, JOURNAL).is_ok_and(|v| v.is_some())
}

/// Restores everything it can. What fails stays in the record, to try again.
pub fn undo(root: &Root) -> Result<()> {
    let mut journal = load(root)?;
    let mut problems = Vec::new();
    journal.entries.retain(|previous| {
        let restored = root.set(&previous.key, &previous.name, previous.value.as_ref());
        if let Err(error) = &restored {
            let Previous { key, name, .. } = previous;
            problems.push(format!("could not restore {key}\\{name}: {error}"));
        }
        restored.is_err()
    });
    // Without the tool, the current driver has no Ansel to turn on again.
    if journal.ansel && driver_folder(root).is_some_and(|folder| lacks_ansel(&folder)) {
        journal.ansel = false;
    }
    if journal.ansel {
        match ansel_tool(root).and_then(|tool| set_ansel(&tool, true)) {
            Ok(()) => journal.ansel = false,
            Err(error) => problems.push(format!("{error:#}")),
        }
    }
    if problems.is_empty() {
        return Ok(root.forget(PROGRAM_KEY, JOURNAL)?);
    }
    save(root, &journal)?;
    bail!("{}", problems.join("; "))
}

fn interrupt_key(device: &NvidiaDevice, subkey: &str) -> String {
    format!(
        r"SYSTEM\CurrentControlSet\Enum\{}\Device Parameters\Interrupt Management\{subkey}",
        device.instance
    )
}

fn interrupt_changes(interrupts: &Interrupts, devices: &[NvidiaDevice]) -> Vec<Change> {
    let mut changes = Vec::new();
    for device in devices.iter().filter(|d| d.kind == DeviceKind::Display) {
        let mut add = |name, value| {
            let key = interrupt_key(device, "Affinity Policy");
            changes.push(Change { key, name, value });
        };
        if let Some(priority) = interrupts.priority {
            let value = (priority != InterruptPriority::Default).then_some(priority as u32);
            add("DevicePriority", value.map(Value::dword));
        }
        if let Some(policy) = interrupts.policy {
            add("DevicePolicy", Some(Value::dword(policy as u32)));
            let processors = (policy == InterruptPolicy::SpecifiedProcessors)
                .then(|| Value::binary(&interrupts.processors.to_le_bytes()));
            add("AssignmentSetOverride", processors);
        }
    }
    changes
}

fn changes(tweaks: &BTreeSet<Tweak>, devices: &[NvidiaDevice]) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut add = |key: String, name, value| {
        changes.push(Change {
            key,
            name,
            value: Some(value),
        });
    };
    let of_kind = |kind| devices.iter().filter(move |device| device.kind == kind);
    for tweak in tweaks {
        match tweak {
            Tweak::DlssIndicator => add(NGX_KEY.into(), DLSS_INDICATOR, Value::dword(SHOW_DLSS)),
            Tweak::DlssIndicatorOff => add(NGX_KEY.into(), DLSS_INDICATOR, Value::dword(0)),
            Tweak::DisableMpo => add(
                r"SOFTWARE\Microsoft\Windows\Dwm".into(),
                "OverlayTestMode",
                Value::dword(SINGLE_PLANE),
            ),
            Tweak::DisableHdcp => {
                for device in of_kind(DeviceKind::Display) {
                    let key = device.class_key.clone();
                    add(key, "RMHdcpKeyglobZero", Value::dword(1));
                }
            }
            Tweak::AudioAlwaysOn => {
                for device in of_kind(DeviceKind::Audio) {
                    for name in ["ConservationIdleTime", "PerformanceIdleTime"] {
                        let key = format!(r"{}\PowerSettings", device.class_key);
                        add(key, name, Value::binary(&[0; 4]));
                    }
                }
            }
            Tweak::MessageInterrupts => {
                for device in
                    of_kind(DeviceKind::Display).chain(of_kind(DeviceKind::AudioController))
                {
                    let key = interrupt_key(device, "MessageSignaledInterruptProperties");
                    add(key, "MSISupported", Value::dword(1));
                }
            }
            Tweak::ManualContainer => add(
                CONTAINER_SERVICE.into(),
                "Start",
                Value::dword(MANUAL_START),
            ),
            Tweak::DisableAnsel => {}
        }
    }
    changes
}

fn apply_changes(root: &Root, changes: Vec<Change>) -> Result<bool> {
    let mut journal = load(root)?;
    let mut changed = false;
    for change in &changes {
        let known = journal
            .entries
            .iter()
            .any(|entry| entry.key == change.key && entry.name == change.name);
        let current = root.read(&change.key, change.name)?;
        changed |= current != change.value;
        if !known && current != change.value {
            journal.entries.push(Previous {
                key: change.key.clone(),
                name: change.name.into(),
                value: current,
            });
        }
    }
    // Saved before writing so an interrupted run can still be undone.
    if !journal.entries.is_empty() {
        save(root, &journal)?;
    }
    for change in changes {
        root.set(&change.key, change.name, change.value.as_ref())
            .with_context(|| format!("could not change {}\\{}", change.key, change.name))?;
    }
    Ok(changed)
}

fn load(root: &Root) -> Result<Journal> {
    let Some(value) = root.read(PROGRAM_KEY, JOURNAL)? else {
        return Ok(Journal::default());
    };
    let text = value.as_text().unwrap_or_default();
    serde_json::from_str(&text).context("the undo record of the tweaks is damaged")
}

fn save(root: &Root, journal: &Journal) -> Result<()> {
    let text = serde_json::to_string(journal)?;
    Ok(root.write(PROGRAM_KEY, JOURNAL, &Value::text(&text))?)
}

/// Folder of the active driver inside the Windows driver store.
fn driver_folder(root: &Root) -> Option<PathBuf> {
    let image = root.read(DRIVER_SERVICE, "ImagePath").ok()??.as_text()?;
    let relative = image.strip_prefix(r"\SystemRoot\").unwrap_or(&image);
    let path = folders::windows().ok()?.join(relative);
    Some(path.parent()?.to_owned())
}

fn lacks_ansel(driver: &Path) -> bool {
    driver.is_dir() && !driver.join(ANSEL_TOOL).exists()
}

fn ansel_tool(root: &Root) -> Result<PathBuf> {
    driver_folder(root)
        .map(|folder| folder.join(ANSEL_TOOL))
        .filter(|tool| tool.is_file())
        .context("this driver does not include the tool that changes Ansel")
}

fn set_ansel(tool: &Path, enabled: bool) -> Result<()> {
    let mut process = Command::new(tool)
        .arg(if enabled { "on" } else { "off" })
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .context("could not open the Ansel tool")?;
    for _ in 0..100 {
        if let Some(status) = process.try_wait()? {
            ensure!(status.success(), "the Ansel tool failed ({status})");
            return Ok(());
        }
        thread::sleep(Duration::from_millis(200));
    }
    process.kill()?;
    bail!("the Ansel tool did not respond")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::testing::Hive;

    fn devices() -> Vec<NvidiaDevice> {
        [
            (DeviceKind::Display, "D"),
            (DeviceKind::Audio, "A"),
            (DeviceKind::AudioController, "C"),
        ]
        .map(|(kind, name)| NvidiaDevice {
            kind,
            instance: format!(r"PCI\{name}\1"),
            class_key: format!(r"Class\{name}"),
        })
        .into()
    }

    #[test]
    fn each_tweak_targets_only_its_devices() {
        let keys = |tweak| -> Vec<String> {
            changes(&[tweak].into(), &devices())
                .into_iter()
                .map(|change| change.key)
                .collect()
        };
        assert_eq!(keys(Tweak::DisableHdcp), [r"Class\D"]);
        assert_eq!(keys(Tweak::AudioAlwaysOn), [r"Class\A\PowerSettings"; 2]);
        assert_eq!(keys(Tweak::MessageInterrupts).len(), 2);
        assert!(changes(&[Tweak::DisableHdcp].into(), &[]).is_empty());
    }

    #[test]
    fn undo_restores_the_values_from_before_the_first_change() {
        let hive = Hive::default();
        let root = &hive.root;
        root.write(NGX_KEY, DLSS_INDICATOR, &Value::dword(7))
            .unwrap();
        let tweaks = [Tweak::DlssIndicator, Tweak::DisableHdcp].into();
        for changed in [true, false] {
            let changes = changes(&tweaks, &devices());
            assert_eq!(apply_changes(root, changes).unwrap(), changed);
        }
        let hdcp = || root.read(r"Class\D", "RMHdcpKeyglobZero").unwrap();
        assert_eq!(hdcp(), Some(Value::dword(1)));
        assert!(can_undo(root));

        undo(root).unwrap();
        let dlss = root.read(NGX_KEY, DLSS_INDICATOR).unwrap();
        assert_eq!(dlss, Some(Value::dword(7)));
        assert_eq!(hdcp(), None);
        assert!(!can_undo(root) && !root.has_key(PROGRAM_KEY));
    }

    #[test]
    fn undo_restores_the_rest_when_something_fails() {
        let hive = Hive::default();
        let root = &hive.root;
        apply_changes(root, changes(&[Tweak::DlssIndicator].into(), &devices())).unwrap();
        let mut journal = load(root).unwrap();
        // This registry has no driver, so its Ansel tool cannot be found.
        journal.ansel = true;
        save(root, &journal).unwrap();
        assert!(undo(root).is_err());
        assert!(!shows_dlss_indicator(root));
        let left = load(root).unwrap();
        assert!(left.ansel && left.entries.is_empty());
    }

    #[test]
    fn undo_ends_when_the_new_driver_has_no_ansel() {
        let hive = Hive::default();
        let root = &hive.root;
        let journal = Journal {
            ansel: true,
            ..Default::default()
        };
        save(root, &journal).unwrap();
        let driver = tempfile::tempdir().unwrap();
        // An absolute path replaces the folder of Windows.
        let program = driver.path().join("nvlddmkm.sys").display().to_string();
        root.write(DRIVER_SERVICE, "ImagePath", &Value::text(&program))
            .unwrap();
        undo(root).unwrap();
        assert!(!can_undo(root));
    }

    #[test]
    fn a_driver_without_ansel_leaves_nothing_to_undo() {
        let hive = Hive::default();
        let tweaks = [Tweak::DisableAnsel].into();
        assert!(apply(&hive.root, &tweaks, &Interrupts::default()).is_err());
        assert!(!can_undo(&hive.root));
    }

    #[test]
    fn turns_off_a_dlss_indicator_that_another_program_turned_on() {
        let hive = Hive::default();
        let root = &hive.root;
        assert!(!shows_dlss_indicator(root));
        root.write(NGX_KEY, DLSS_INDICATOR, &Value::dword(SHOW_DLSS))
            .unwrap();
        assert!(shows_dlss_indicator(root));
        apply_changes(root, changes(&[Tweak::DlssIndicatorOff].into(), &devices())).unwrap();
        assert!(!shows_dlss_indicator(root));
        undo(root).unwrap();
        assert!(shows_dlss_indicator(root));
    }

    #[test]
    fn interrupts_write_the_values_of_windows_and_undo_restores_them() {
        const KEY: &str = r"SYSTEM\CurrentControlSet\Enum\PCI\D\1\Device Parameters\Interrupt Management\Affinity Policy";
        let hive = Hive::default();
        let root = &hive.root;
        let read = |name| root.read(KEY, name).unwrap();
        let apply = |priority, policy, processors| {
            let interrupts = Interrupts {
                priority: Some(priority),
                policy: Some(policy),
                processors,
            };
            apply_changes(root, interrupt_changes(&interrupts, &devices())).unwrap();
        };
        root.write(KEY, "DevicePriority", &Value::dword(2)).unwrap();
        root.write(KEY, "AssignmentSetOverride", &Value::binary(&[1]))
            .unwrap();

        for (priority, number) in [
            (InterruptPriority::Low, 1),
            (InterruptPriority::Normal, 2),
            (InterruptPriority::High, 3),
        ] {
            apply(priority, InterruptPolicy::Default, 0);
            assert_eq!(read("DevicePriority"), Some(Value::dword(number)));
        }
        for (policy, number) in [
            (InterruptPolicy::Default, 0),
            (InterruptPolicy::AllCloseProcessors, 1),
            (InterruptPolicy::OneCloseProcessor, 2),
            (InterruptPolicy::AllProcessors, 3),
            (InterruptPolicy::SpreadAcrossProcessors, 5),
            (InterruptPolicy::SpecifiedProcessors, 4),
        ] {
            apply(InterruptPriority::Default, policy, 0b101);
            assert_eq!(read("DevicePolicy"), Some(Value::dword(number)));
            let mask = (number == 4).then(|| Value::binary(&[5, 0, 0, 0, 0, 0, 0, 0]));
            assert_eq!(read("AssignmentSetOverride"), mask);
        }
        assert_eq!(read("DevicePriority"), None);

        undo(root).unwrap();
        assert_eq!(read("DevicePriority"), Some(Value::dword(2)));
        assert_eq!(read("DevicePolicy"), None);
        assert_eq!(read("AssignmentSetOverride"), Some(Value::binary(&[1])));
    }

    #[test]
    fn specified_processors_must_exist() {
        let check = |processors| {
            Interrupts {
                policy: Some(InterruptPolicy::SpecifiedProcessors),
                processors,
                ..Default::default()
            }
            .check()
        };
        assert!(check(0).is_err());
        assert!(check(1).is_ok() && check(available_processors()).is_ok());
        if available_processors() != u64::MAX {
            assert!(check(u64::MAX).is_err());
        }
    }
}
