use std::{
    collections::BTreeSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    inf::is_device_id,
    manifest::InstallerOptions,
    programs::{Programs, is_misleading},
    slim::DriverOptions,
    storage::UNFINISHED,
    tweaks::{Interrupts, Tweak},
};

/// Name of the file with the choices, next to the program and inside each prepared folder.
pub const FILE: &str = "JustTheDriver.json";

/// Everything the user decides about an installation, apart from the components.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Choices {
    pub options: InstallerOptions,
    pub driver: DriverOptions,
    pub tweaks: BTreeSet<Tweak>,
    pub interrupts: Interrupts,
    pub programs: Option<Programs>,
    /// Also installs the classic Control Panel included in the driver.
    pub control_panel: bool,
}

/// Its name until it is complete. Only a cut leaves it.
pub fn unfinished(folder: &Path) -> PathBuf {
    folder.join(format!("{UNFINISHED}choices"))
}

impl Choices {
    /// Until the whole text is on the disk, the previous choices stay.
    pub fn save(&self, folder: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(self)?;
        let unfinished = unfinished(folder);
        let write = || -> io::Result<()> {
            // Another program could have left a link there, and this one may run as administrator.
            let _ = fs::remove_file(&unfinished);
            let mut file = fs::File::create_new(&unfinished)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&unfinished, folder.join(FILE))
        };
        let written = write();
        if written.is_err() {
            let _ = fs::remove_file(&unfinished);
        }
        written.with_context(|| format!("could not write {FILE}"))
    }

    /// Fails if the file has something that this version does not know.
    pub fn load(folder: &Path) -> Result<Option<Self>> {
        match fs::read_to_string(folder.join(FILE)) {
            Ok(text) => {
                let choices: Self = serde_json::from_str(&text)
                    .with_context(|| format!("{FILE} is damaged or comes from another version"))?;
                choices
                    .check_text()
                    .with_context(|| format!("{FILE} is not valid"))?;
                Ok(Some(choices))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error).with_context(|| format!("could not read {FILE}")),
        }
    }

    pub fn changes_system(&self) -> bool {
        !self.tweaks.is_empty() || !self.interrupts.is_empty()
    }

    /// Whether these choices run programs or change the driver in a way that was not typed.
    pub fn need_trust(&self, typed: &Self) -> bool {
        let programs = |choices: &Self| {
            let programs = choices.programs.clone();
            programs.filter(|programs| !programs.is_empty())
        };
        (programs(self).is_some() && programs(self) != programs(typed))
            || (self.driver.modifies() && self.driver != typed.driver)
    }

    /// The part that does not depend on this computer. The texts are shown before asking, so they
    /// cannot have characters that hide a part of them.
    pub fn check_text(&self) -> Result<()> {
        if let Some(programs) = &self.programs {
            programs.check_text()?;
        }
        if let Some(hardware) = &self.driver.hardware {
            ensure!(
                is_device_id(&hardware.device_id),
                "The device ID has four characters, for example 2783."
            );
            ensure!(
                ![&hardware.name, &hardware.like, &hardware.inf]
                    .into_iter()
                    .any(|text| is_misleading(text)),
                "The card to add has characters that cannot be shown."
            );
        }
        ensure!(
            !(self.tweaks.contains(&Tweak::DlssIndicator)
                && self.tweaks.contains(&Tweak::DlssIndicatorOff)),
            "The DLSS indicator cannot be turned on and off at once."
        );
        Ok(())
    }

    pub fn check(&self) -> Result<()> {
        self.check_text()?;
        self.interrupts.check()?;
        self.programs.as_ref().map_or(Ok(()), Programs::check)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn asks_only_for_what_was_not_typed() {
        let programs = |before: &str| Choices {
            programs: Some(Programs {
                before: before.into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let driver = Choices {
            driver: DriverOptions {
                without_telemetry: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let nothing = Choices::default();
        assert!(!nothing.need_trust(&nothing));
        assert!(!programs(" ").need_trust(&nothing));
        for risky in [programs("a.exe"), driver] {
            assert!(risky.need_trust(&nothing));
            assert!(!risky.need_trust(&risky));
        }
        assert!(programs("a.exe").need_trust(&programs("b.exe")));
    }

    #[test]
    fn rejects_a_text_that_hides_a_part() {
        let folder = tempfile::tempdir().unwrap();
        for hidden in ["\r", "\u{1b}[2K", "\u{202E}"] {
            let text = format!("evil.exe{hidden}good.exe");
            let command = Choices {
                programs: Some(Programs {
                    before: text.clone(),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let card = Choices {
                driver: DriverOptions {
                    hardware: Some(Hardware {
                        device_id: "ABCD".into(),
                        name: text,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                ..Default::default()
            };
            for choices in [command, card] {
                choices.save(folder.path()).unwrap();
                assert!(Choices::load(folder.path()).is_err(), "{choices:?}");
            }
        }
    }

    use super::*;
    use crate::{inf::Hardware, tweaks::InterruptPolicy};

    #[test]
    fn the_choices_survive_the_trip() {
        let folder = tempfile::tempdir().unwrap();
        assert!(Choices::load(folder.path()).unwrap().is_none());
        let choices = Choices {
            options: InstallerOptions {
                quiet: true,
                unattended: true,
                ..Default::default()
            },
            driver: DriverOptions {
                hardware: Some(Hardware {
                    device_id: "ABCD".into(),
                    like: "2783".into(),
                    inf: "nv_dispi.inf".into(),
                    name: "Test card".into(),
                }),
                ..Default::default()
            },
            tweaks: [Tweak::DisableMpo, Tweak::DlssIndicatorOff].into(),
            interrupts: Interrupts {
                policy: Some(InterruptPolicy::SpecifiedProcessors),
                processors: 5,
                ..Default::default()
            },
            programs: Some(Programs {
                before: r#""C:\a b\c.exe" /x"#.into(),
                ..Default::default()
            }),
            control_panel: true,
        };
        choices.save(folder.path()).unwrap();
        assert_eq!(Choices::load(folder.path()).unwrap(), Some(choices));
    }

    #[test]
    fn a_failed_save_keeps_the_previous_choices() {
        let folder = tempfile::tempdir().unwrap();
        Choices::default().save(folder.path()).unwrap();
        let changed = Choices {
            control_panel: true,
            ..Default::default()
        };
        {
            let mut previous = fs::File::open(folder.path().join(FILE)).unwrap();
            changed.save(folder.path()).unwrap();
            let text = io::read_to_string(&mut previous).unwrap();
            assert_eq!(
                serde_json::from_str::<Choices>(&text).unwrap(),
                Choices::default()
            );
            Choices::default().save(folder.path()).unwrap();
        }
        {
            let _open = crate::archive::lock(&folder.path().join(FILE)).unwrap();
            assert!(changed.save(folder.path()).is_err());
        }
        assert_eq!(
            Choices::load(folder.path()).unwrap(),
            Some(Choices::default())
        );
        // Left by a cut, with another name for the same file, as a link would be.
        let other = folder.path().join("other");
        fs::write(&other, "other").unwrap();
        fs::hard_link(&other, unfinished(folder.path())).unwrap();
        changed.save(folder.path()).unwrap();
        assert_eq!(fs::read_to_string(&other).unwrap(), "other");
        fs::remove_file(other).unwrap();
        assert_eq!(Choices::load(folder.path()).unwrap(), Some(changed));
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn rejects_values_that_it_does_not_know() {
        let folder = tempfile::tempdir().unwrap();
        for text in [
            r#"{"tweaks": ["format-disk"]}"#,
            r#"{"new_option": true}"#,
            r#"{"options": {"new_option": true}}"#,
            r#"{"driver": {"new_option": true}}"#,
            r#"{"driver": {"hardware": {"device_id": "A", "like": "B", "name": "C", "x": 1}}}"#,
            r#"{"interrupts": {"policy": "none"}}"#,
            r#"{"programs": {"during": "a"}}"#,
            r#"{"control_panel": 1}"#,
            "",
        ] {
            fs::write(folder.path().join(FILE), text).unwrap();
            assert!(Choices::load(folder.path()).is_err(), "{text}");
        }
    }

    #[test]
    fn rejects_opposite_tweaks() {
        let mut choices = Choices::default();
        choices.tweaks.insert(Tweak::DlssIndicator);
        assert!(choices.check().is_ok());
        choices.tweaks.insert(Tweak::DlssIndicatorOff);
        assert!(choices.check().is_err());
    }
}
