use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

pub const NVIDIA_PCI: &str = r"PCI\VEN_10DE&DEV_";
pub const DEFAULT_NAME: &str = "NVIDIA Graphics Device";

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Model {
    pub name: String,
    pub device_id: String,
    /// `1435.10DE` if the row is only for the cards of one maker. Empty for the rest.
    pub subsystem: String,
    /// File that lists the card.
    pub inf: String,
}

impl Model {
    /// Device, subsystem and vendor, for example `1E07.1435.10DE`.
    pub fn id(&self) -> String {
        row_id(&self.device_id, &self.subsystem)
    }
}

fn row_id(device_id: &str, subsystem: &str) -> String {
    if subsystem.is_empty() {
        device_id.into()
    } else {
        format!("{device_id}.{subsystem}")
    }
}

/// A card the package does not list, installed with the settings of another one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hardware {
    pub device_id: String,
    /// Row of the similar card, as `Model::id` writes it.
    pub like: String,
    /// File of that row. Empty for the first one that has it.
    #[serde(default)]
    pub inf: String,
    #[serde(default = "default_name")]
    pub name: String,
}

fn default_name() -> String {
    DEFAULT_NAME.into()
}

/// The name goes between quotes in the `.inf`, where `%` also has a meaning.
pub fn is_valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name
            .chars()
            .all(|c| (c == ' ' || c.is_ascii_graphic()) && !matches!(c, '"' | '%'))
}

pub fn is_device_id(text: &str) -> bool {
    text.len() == 4 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Finds the row to copy, or explains why the card cannot be added.
pub fn template<'a>(models: &'a [Model], hardware: &Hardware) -> Result<&'a Model> {
    let id = &hardware.device_id;
    ensure!(
        is_device_id(id),
        "Type the four characters of the device ID, for example 2783."
    );
    ensure!(
        !models
            .iter()
            .any(|m| m.subsystem.is_empty() && m.device_id.eq_ignore_ascii_case(id)),
        "The driver already supports this card. There is no need to add it."
    );
    ensure!(
        is_valid_name(&hardware.name),
        "Type a name in plain letters, without quotes or percent signs."
    );
    models
        .iter()
        .find(|model| {
            model.id() == hardware.like
                && (hardware.inf.is_empty() || model.inf.eq_ignore_ascii_case(&hardware.inf))
        })
        .with_context(|| {
            let files: Vec<&str> = models
                .iter()
                .filter(|model| model.id() == hardware.like)
                .map(|model| model.inf.as_str())
                .collect();
            if !files.is_empty() {
                return format!(
                    "{} does not list {}. Choose one that does, such as {}",
                    hardware.inf,
                    hardware.like,
                    files.join(", ")
                );
            }
            let makers: Vec<String> = models
                .iter()
                .filter(|model| model.device_id == hardware.like)
                .map(Model::id)
                .take(10)
                .collect();
            if makers.is_empty() {
                return "Choose a similar card of the same generation as the template.".into();
            }
            format!(
                "The driver only lists {} for some makers. Choose one, such as {}",
                hardware.like,
                makers.join(", ")
            )
        })
}

pub fn models(inf: &str, file: &str) -> Vec<Model> {
    let names: BTreeMap<&str, &str> = inf
        .lines()
        .filter_map(|line| {
            let (key, value) = line.split_once('=')?;
            let name = value.trim().strip_prefix('"')?.strip_suffix('"')?;
            Some((key.trim(), name))
        })
        .collect();
    let mut models: Vec<Model> = inf
        .lines()
        .filter_map(|line| {
            let entry = parse_model(line)?;
            Some(Model {
                name: (*names.get(entry.key)?).to_owned(),
                device_id: entry.device_id.to_owned(),
                subsystem: entry.subsystem,
                inf: file.to_owned(),
            })
        })
        .collect();
    models.sort();
    models.dedup();
    models
}

/// Adds the card next to every row of its template. `template` must have accepted it first.
pub fn add_hardware(inf: &str, hardware: &Hardware) -> String {
    let id = hardware.device_id.to_ascii_uppercase();
    let name = hardware.name.trim();
    let mut patched = String::with_capacity(inf.len() + 256);
    for line in inf.split_inclusive('\n') {
        patched.push_str(line);
        if let Some(entry) = parse_model(line)
            && row_id(entry.device_id, &entry.subsystem) == hardware.like
        {
            let section = entry.section;
            patched.push_str(&format!(
                "%JUSTTHEDRIVER_DEV.{id}% = {section}, {NVIDIA_PCI}{id}\r\n"
            ));
        } else if line.trim().eq_ignore_ascii_case("[Strings]") {
            patched.push_str(&format!("JUSTTHEDRIVER_DEV.{id} = \"{name}\"\r\n"));
        }
    }
    patched
}

pub fn disable_telemetry(inf: &str) -> String {
    inf.split_inclusive('\n')
        .map(|line| match line.split_once('=') {
            Some((key, value))
                if key.trim().eq_ignore_ascii_case("NvSupportTelemetry") && value.trim() == "1" =>
            {
                line.replace('1', "0")
            }
            _ => line.to_owned(),
        })
        .collect()
}

struct Entry<'a> {
    key: &'a str,
    section: &'a str,
    device_id: &'a str,
    subsystem: String,
}

/// Reads `%NAME% = Section, PCI\VEN_10DE&DEV_XXXX`, with or without `&SUBSYS_` and 8 characters.
fn parse_model(line: &str) -> Option<Entry<'_>> {
    let (key, target) = line.split_once('=')?;
    let (section, hardware) = target.split_once(',')?;
    let hardware = hardware.trim().strip_prefix(NVIDIA_PCI)?;
    let (device_id, subsystem) = match hardware.split_once("&SUBSYS_") {
        Some((device_id, maker)) => {
            let (subsystem, vendor) = maker.split_at_checked(4)?;
            if !is_device_id(subsystem) || !is_device_id(vendor) {
                return None;
            }
            (device_id, format!("{subsystem}.{vendor}"))
        }
        None => (hardware, String::new()),
    };
    is_device_id(device_id).then_some(Entry {
        key: key.trim().trim_matches('%'),
        section: section.trim(),
        device_id,
        subsystem,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const INF: &str = "[Models.17134]\r\n\
        %NVIDIA_DEV.2783% = Section058, PCI\\VEN_10DE&DEV_2783   \r\n\
        %NVIDIA_DEV.2783.1% = Section001, PCI\\VEN_10DE&DEV_2783&SUBSYS_11111043\r\n\
        [Models.26200]\r\n\
        %NVIDIA_DEV.2783% = Section059, PCI\\VEN_10DE&DEV_2783\r\n\
        [Section058]\r\n\
        NvSupportTelemetry = 1\r\n\
        Other = 1\r\n\
        [Strings]\r\n\
        NVIDIA_DEV.2783 = \"NVIDIA GeForce RTX 4070 SUPER\"\r\n\
        NVIDIA_DEV.2783.1 = \"NVIDIA Test\"\r\n";

    fn hardware(device_id: &str, like: &str) -> Hardware {
        Hardware {
            device_id: device_id.into(),
            like: like.into(),
            inf: String::new(),
            name: "Test card".into(),
        }
    }

    #[test]
    fn lists_each_row_once_with_its_subsystem() {
        let models = models(INF, "a.inf");
        let rows: Vec<_> = models.iter().map(|m| (m.name.as_str(), m.id())).collect();
        assert_eq!(
            rows,
            [
                ("NVIDIA GeForce RTX 4070 SUPER", "2783".into()),
                ("NVIDIA Test", "2783.1111.1043".into())
            ]
        );
        assert!(models.iter().all(|model| model.inf == "a.inf"));
    }

    #[test]
    fn adds_the_card_next_to_the_chosen_row() {
        for (like, sections) in [
            ("2783", &["Section058", "Section059"][..]),
            ("2783.1111.1043", &["Section001"]),
        ] {
            let hardware = hardware("abcd", like);
            template(&models(INF, ""), &hardware).unwrap();
            let patched = add_hardware(INF, &hardware);
            assert_eq!(patched.matches("DEV_ABCD\r\n").count(), sections.len());
            for section in sections {
                let subsystem = if like.len() > 4 {
                    "&SUBSYS_11111043\r\n"
                } else {
                    ""
                };
                let line =
                    format!("%JUSTTHEDRIVER_DEV.ABCD% = {section}, PCI\\VEN_10DE&DEV_ABCD\r\n");
                assert!(patched.contains(&format!("{subsystem}{line}")), "{patched}");
            }
            assert!(
                models(&patched, "")
                    .iter()
                    .any(|m| m.id() == "ABCD" && m.name == "Test card")
            );
        }
    }

    #[test]
    fn rejects_known_or_invalid_cards() {
        let models = models(INF, "a.inf");
        let rejects = |hardware: &Hardware| template(&models, hardware).is_err();
        assert!(rejects(&hardware("2783", "2783")));
        assert!(rejects(&hardware("ABC", "2783")));
        assert!(rejects(&hardware("ABCD", "0000")));
        let with_file = |inf: &str| Hardware {
            inf: inf.into(),
            ..hardware("ABCD", "2783")
        };
        assert!(!rejects(&with_file("a.inf")) && !rejects(&with_file("A.INF")));
        let problem = template(&models, &with_file("b.inf")).unwrap_err();
        assert_eq!(
            problem.to_string(),
            "b.inf does not list 2783. Choose one that does, such as a.inf"
        );
        for name in ["", " ", "a\"b", "a%b", "a\r\nb"] {
            let mut hardware = hardware("ABCD", "2783");
            hardware.name = name.into();
            assert!(rejects(&hardware));
        }
    }

    #[test]
    fn turns_off_only_the_telemetry_flag() {
        let patched = disable_telemetry(INF);
        assert!(patched.contains("NvSupportTelemetry = 0\r\nOther = 1\r\n"));
        assert_eq!(patched.len(), INF.len());
    }
}
