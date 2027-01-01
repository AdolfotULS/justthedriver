use std::collections::BTreeSet;

use anyhow::{Context, Result, bail, ensure};
use clap::ValueEnum;
use serde::Deserialize;

const DEFAULT_RULES: &str = include_str!("../rules/components.toml");
const SUPPORTED_SCHEMA: u32 = 2;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Policy {
    Required,
    Keep,
    /// Kept only on laptops.
    Laptop,
    Remove,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Profile {
    /// Every component
    All,
    /// The driver, HDMI audio and PhysX; on laptops, also the platform controllers
    Recommended,
    /// Only the driver
    Minimum,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Component {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub group: String,
    pub folders: Vec<String>,
    pub description: String,
    pub default: Policy,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub keep_files: Vec<String>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    schema: u32,
    #[serde(rename = "component")]
    pub components: Vec<Component>,
    /// Whether the card is from a laptop.
    #[serde(skip)]
    pub laptop: bool,
}

pub struct Selection<'a> {
    rules: &'a Rules,
    kept: BTreeSet<&'a str>,
    /// Removed folders that the rules do not know.
    unknown: Vec<String>,
}

impl Rules {
    pub fn embedded() -> Result<Self> {
        Self::parse(DEFAULT_RULES)
    }

    pub fn parse(text: &str) -> Result<Self> {
        let rules: Self = toml::from_str(text).context("invalid component rules")?;
        ensure!(
            rules.schema == SUPPORTED_SCHEMA,
            "unsupported rules version: {}",
            rules.schema
        );
        for component in &rules.components {
            for id in &component.requires {
                rules.find(id)?;
            }
        }
        Ok(rules)
    }

    pub fn select(
        &self,
        profile: Profile,
        keep: &[String],
        remove: &[String],
    ) -> Result<Selection<'_>> {
        for id in remove {
            let component = self.find(id)?;
            ensure!(component.default != Policy::Required, "{id:?} is required");
            ensure!(
                !keep.contains(id),
                "{id:?} cannot be in both --keep and --remove"
            );
        }
        let mut pending: Vec<&Component> = self
            .components
            .iter()
            .filter(|component| {
                let included = match profile {
                    Profile::All => true,
                    Profile::Recommended => match component.default {
                        Policy::Required | Policy::Keep => true,
                        Policy::Laptop => self.laptop,
                        Policy::Remove => false,
                    },
                    Profile::Minimum => component.default == Policy::Required,
                };
                included && !remove.contains(&component.id)
            })
            .collect();
        for id in keep {
            pending.push(self.find(id)?);
        }
        let mut kept = BTreeSet::new();
        while let Some(component) = pending.pop() {
            if !kept.insert(component.id.as_str()) {
                continue;
            }
            for id in &component.requires {
                if remove.contains(id) {
                    bail!("{:?} needs {id:?}, so it cannot be removed", component.id);
                }
                pending.push(self.find(id)?);
            }
        }
        Ok(Selection {
            rules: self,
            kept,
            unknown: Vec::new(),
        })
    }

    /// Marks a component and what it needs, or unmarks it and what needs it.
    pub fn toggle(&self, kept: &mut BTreeSet<String>, id: &str) -> Result<()> {
        if self.find(id)?.default == Policy::Required {
            return Ok(());
        }
        if !kept.contains(id) {
            kept.extend(self.select(Profile::Minimum, &[id.to_owned()], &[])?.ids());
            return Ok(());
        }
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            kept.remove(id);
            let dependents = self
                .components
                .iter()
                .filter(|c| kept.contains(&c.id) && c.requires.iter().any(|r| r == id));
            pending.extend(dependents.map(|component| component.id.as_str()));
        }
        Ok(())
    }

    /// Names of everything that a component brings with it.
    pub fn needs(&self, component: &Component) -> Vec<&str> {
        let Ok(selection) = self.select(Profile::Minimum, std::slice::from_ref(&component.id), &[])
        else {
            return Vec::new();
        };
        self.components
            .iter()
            .filter(|other| {
                selection.keeps(other)
                    && other.default != Policy::Required
                    && other.id != component.id
            })
            .map(|other| other.name.as_str())
            .collect()
    }

    /// What a component does and what it needs.
    pub fn explain(&self, component: &Component) -> String {
        let needs = self.needs(component);
        if needs.is_empty() {
            return component.description.clone();
        }
        format!("{}\n\nNeeds: {}.", component.description, needs.join(", "))
    }

    pub fn component_of(&self, folder: &str) -> Option<&Component> {
        self.components.iter().find(|component| {
            component
                .folders
                .iter()
                .any(|f| f.eq_ignore_ascii_case(folder))
        })
    }

    pub fn unknown(&self, folders: impl IntoIterator<Item = String>) -> Vec<String> {
        folders
            .into_iter()
            .filter(|folder| self.component_of(folder).is_none())
            .collect()
    }

    fn find(&self, id: &str) -> Result<&Component> {
        self.components
            .iter()
            .find(|component| component.id == id)
            .with_context(|| format!("unknown component: {id:?}; run `components` to see them"))
    }
}

impl Selection<'_> {
    /// Also removes folders of the package that the rules do not know.
    pub fn without_unknown(mut self, folders: Vec<String>) -> Self {
        self.unknown = folders;
        self
    }

    pub fn ids(&self) -> impl Iterator<Item = String> {
        self.kept.iter().map(|id| id.to_string())
    }

    pub fn keeps(&self, component: &Component) -> bool {
        self.kept.contains(component.id.as_str())
    }

    pub fn removes(&self, path: &str) -> bool {
        let path = path.replace('\\', "/");
        let folder = path.split('/').next().unwrap_or_default();
        let Some(component) = self.rules.component_of(folder) else {
            return self.unknown.iter().any(|f| f.eq_ignore_ascii_case(folder));
        };
        !self.keeps(component)
            && !component
                .keep_files
                .iter()
                .any(|prefix| path.starts_with(prefix))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn default_selection_is_the_bare_driver() {
        let rules = Rules::embedded().unwrap();
        let selection = rules.select(Profile::Recommended, &[], &[]).unwrap();
        for folder in ["Display.Driver", "NVI2", "HDAudio", "PhysX"] {
            assert!(!selection.removes(folder), "{folder}");
        }
        for folder in [
            "NvApp",
            "nvapp",
            "ShadowPlay",
            "NvTelemetry",
            "NvContainer",
            "NvCpl",
            "GFExperience.NvStreamSrv",
            "nodejs",
        ] {
            assert!(selection.removes(folder), "{folder}");
        }
    }

    #[test]
    fn toggling_follows_dependencies_both_ways() {
        let rules = Rules::embedded().unwrap();
        let minimum = rules.select(Profile::Minimum, &[], &[]).unwrap();
        let mut kept: BTreeSet<String> = minimum.ids().collect();
        rules.toggle(&mut kept, "shadowplay").unwrap();
        assert!(kept.contains("container") && kept.contains("virtual-audio"));
        rules.toggle(&mut kept, "container").unwrap();
        assert!(!kept.contains("shadowplay") && !kept.contains("message-bus"));
        rules.toggle(&mut kept, "display-driver").unwrap();
        assert!(kept.contains("display-driver"));
    }

    #[test]
    fn unknown_folders_are_kept_unless_they_are_named() {
        let rules = Rules::embedded().unwrap();
        let selection = rules.select(Profile::Recommended, &[], &[]).unwrap();
        assert!(!selection.removes("NewFolder/a.dll"));
        let selection = selection.without_unknown(ids(&["NewFolder", "PhysX"]));
        assert!(selection.removes("newfolder/a.dll") && !selection.removes("setup.exe"));
        assert!(!selection.removes("PhysX/a.dll"));
    }

    #[test]
    fn only_laptops_keep_the_platform_controllers() {
        let mut rules = Rules::embedded().unwrap();
        for (name, kept) in [
            ("NVIDIA GeForce RTX 4070 Laptop GPU", true),
            ("NVIDIA GeForce RTX 2080 with Max-Q Design", true),
            ("NVIDIA GeForce RTX 4070 SUPER", false),
        ] {
            rules.laptop = crate::gpu::is_laptop(name);
            let selection = rules.select(Profile::Recommended, &[], &[]).unwrap();
            assert_eq!(!selection.removes("NVPCF"), kept, "{name}");
            let minimum = rules.select(Profile::Minimum, &[], &[]).unwrap();
            assert!(minimum.removes("NVPCF"));
        }
    }

    #[test]
    fn explains_what_a_component_needs() {
        let rules = Rules::embedded().unwrap();
        let explain = |id| rules.explain(rules.find(id).unwrap());
        assert!(!explain("physx").contains("Needs"));
        assert!(explain("telemetry").ends_with("\n\nNeeds: NV Container."));
        // Also what its parts need.
        assert!(explain("nvidia-app").contains("Virtual Audio"));
    }

    #[test]
    fn keeping_a_component_keeps_its_dependencies() {
        let rules = Rules::embedded().unwrap();
        let selection = rules
            .select(Profile::Recommended, &ids(&["nvidia-app"]), &[])
            .unwrap();
        for folder in [
            "FrameViewSDK",
            "NvApp",
            "NvApp.MessageBus",
            "NvBackend",
            "NvContainer",
            "NvCpl",
            "NvDLISR",
            "NvTelemetry",
            "NvVAD",
            "ShadowPlay",
        ] {
            assert!(!selection.removes(folder), "{folder}");
        }
    }

    #[test]
    fn profiles_change_the_starting_selection() {
        let rules = Rules::embedded().unwrap();
        let minimum = rules.select(Profile::Minimum, &[], &[]).unwrap();
        assert!(minimum.removes("PhysX") && !minimum.removes("Display.Driver"));
        let all = rules.select(Profile::All, &[], &[]).unwrap();
        assert!(
            rules
                .components
                .iter()
                .all(|component| all.keeps(component))
        );
    }

    #[test]
    fn legal_texts_survive_without_the_app() {
        let rules = Rules::embedded().unwrap();
        let selection = rules.select(Profile::Recommended, &[], &[]).unwrap();
        assert!(!selection.removes(r"NvApp\Unified_EULA\EULA_DD_NvApp_${{LocaleName}}.html"));
        assert!(selection.removes("NvApp/NvApp.nvi"));
        assert!(!selection.removes("GFExperience/EULA.html"));
        assert!(selection.removes("GFExperience/GFExperience.nvi"));
    }

    #[test]
    fn rejects_impossible_selections() {
        let rules = Rules::embedded().unwrap();
        assert!(
            rules
                .select(Profile::Recommended, &[], &ids(&["display-driver"]))
                .is_err()
        );
        assert!(
            rules
                .select(
                    Profile::Recommended,
                    &ids(&["nvidia-app"]),
                    &ids(&["telemetry"])
                )
                .is_err()
        );
        assert!(
            rules
                .select(Profile::Recommended, &ids(&["physx"]), &ids(&["physx"]))
                .is_err()
        );
        assert!(
            rules
                .select(Profile::Recommended, &ids(&["missing"]), &[])
                .is_err()
        );
        assert!(
            rules
                .select(Profile::Recommended, &ids(&["control-panel"]), &[])
                .is_err()
        );
    }
}
