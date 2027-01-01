use std::collections::{BTreeSet, HashMap};

use anyhow::{Context, Result, ensure};
use quick_xml::{
    Reader, Writer,
    events::{BytesStart, BytesText, Event},
};

use serde::{Deserialize, Serialize};

use crate::archive::PackageManifest;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InstallerOptions {
    /// Without installer telemetry or advertising.
    pub quiet: bool,
    pub clean: bool,
    pub unattended: bool,
    /// Lets an unattended installation restart the computer if it needs to.
    pub restart: bool,
}

impl InstallerOptions {
    pub fn restarts(&self) -> bool {
        self.unattended && self.restart
    }
}

struct Dependencies {
    name: String,
    requires: Vec<String>,
}

pub fn drop_removed_files(xml: &str, is_removed: impl Fn(&str) -> bool) -> Result<String> {
    let strings = collect_strings(xml)?;
    rewrite(xml, |parents, event, writer| {
        if let Event::Empty(element) = event
            && parents == ["setup", "manifest"]
            && tag(element) == "file"
        {
            let path = resolve(&attribute(element, "name")?.unwrap_or_default(), &strings);
            if is_removed(&path) {
                return Ok(());
            }
        }
        Ok(writer.write_event(event.borrow())?)
    })
}

const PROPERTIES: [&str; 4] = [
    "EnableTelemetry",
    "CleanInstall",
    "ProgressOnly",
    "IgnoreReboot",
];

/// Leaves only these options, also if the file already had others.
pub fn set_options(xml: &str, options: InstallerOptions) -> Result<String> {
    let mut properties = Vec::new();
    if options.quiet {
        properties.push(("EnableTelemetry", "false"));
    }
    if options.clean {
        properties.push(("CleanInstall", "true"));
    }
    if options.unattended {
        properties.push(("ProgressOnly", "true"));
        if !options.restart {
            properties.push(("IgnoreReboot", "true"));
        }
    }
    let mut section_found = false;
    let patched = rewrite(xml, |parents, event, writer| {
        if let Event::Empty(element) = event
            && parents == ["setup", "properties"]
            && let Some(name) = attribute(element, "name")?
            && PROPERTIES.contains(&name.as_str())
        {
            return Ok(());
        }
        writer.write_event(event.borrow())?;
        if let Event::Start(element) = event
            && parents == ["setup"]
            && tag(element) == "properties"
        {
            section_found = true;
            for (name, value) in &properties {
                writer.write_event(Event::Text(BytesText::new("\n\t\t")))?;
                let property =
                    BytesStart::new("bool").with_attributes([("name", *name), ("value", *value)]);
                writer.write_event(Event::Empty(property))?;
            }
        }
        Ok(())
    })?;
    ensure!(
        section_found,
        "setup.cfg has no properties section; NVIDIA changed the format"
    );
    Ok(patched)
}

pub fn patch_presentations(xml: &str) -> Result<String> {
    rewrite(xml, |_, event, writer| {
        if let Event::Empty(element) = event
            && tag(element) == "string"
            && let Some(name) = attribute(element, "name")?
            && name.starts_with("ProgressPresentation")
            && name.ends_with("Url")
        {
            let blank =
                BytesStart::new("string").with_attributes([("name", name.as_str()), ("value", "")]);
            return Ok(writer.write_event(Event::Empty(blank))?);
        }
        Ok(writer.write_event(event.borrow())?)
    })
}

pub fn broken_dependencies(
    manifests: &[PackageManifest],
    is_removed: impl Fn(&str) -> bool,
) -> Result<Vec<String>> {
    let mut kept = Vec::new();
    let mut kept_names = BTreeSet::new();
    let mut removed_names = BTreeSet::new();
    for manifest in manifests {
        let parsed = parse_dependencies(&manifest.text)
            .with_context(|| format!("could not read a manifest of {}", manifest.folder))?;
        if is_removed(&manifest.folder) {
            removed_names.insert(parsed.name);
        } else {
            kept_names.insert(parsed.name.clone());
            kept.push(parsed);
        }
    }
    Ok(kept
        .iter()
        .flat_map(|package| {
            package
                .requires
                .iter()
                .filter(|required| {
                    removed_names.contains(*required) && !kept_names.contains(*required)
                })
                .map(|required| format!("{} needs {required}", package.name))
        })
        .collect())
}

fn parse_dependencies(xml: &str) -> Result<Dependencies> {
    let strings = collect_strings(xml)?;
    let mut name = None;
    let mut requires = Vec::new();
    visit(xml, |parents, element| {
        if parents.is_empty() {
            name = attribute(element, "name")?;
        } else if tag(element) == "package"
            && attribute(element, "type")?.as_deref() == Some("requires")
            && let Some(package) = attribute(element, "package")?
        {
            requires.push(resolve(&package, &strings));
        }
        Ok(())
    })?;
    let name = resolve(&name.context("missing package name")?, &strings);
    Ok(Dependencies { name, requires })
}

fn collect_strings(xml: &str) -> Result<HashMap<String, String>> {
    let mut strings = HashMap::new();
    visit(xml, |parents, element| {
        if tag(element) == "string"
            && parents.last().is_some_and(|parent| parent == "strings")
            && let (Some(name), Some(value)) =
                (attribute(element, "name")?, attribute(element, "value")?)
        {
            strings.entry(name).or_insert(value);
        }
        Ok(())
    })?;
    Ok(strings)
}

fn resolve(text: &str, strings: &HashMap<String, String>) -> String {
    let mut resolved = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("${{") {
        let Some((name, tail)) = after.split_once("}}") else {
            break;
        };
        resolved.push_str(before);
        match strings.get(name) {
            Some(value) => resolved.push_str(value),
            None => resolved.push_str(&format!("${{{{{name}}}}}")),
        }
        rest = tail;
    }
    resolved + rest
}

fn tag(element: &BytesStart) -> String {
    element.name().as_ref().to_owned()
}

pub(crate) fn attribute(element: &BytesStart, name: &str) -> Result<Option<String>> {
    for attribute in element.attributes() {
        let attribute = attribute?;
        if attribute.key.as_ref() == name {
            return Ok(Some(
                quick_xml::escape::unescape(&attribute.value)?.into_owned(),
            ));
        }
    }
    Ok(None)
}

fn visit(xml: &str, mut visitor: impl FnMut(&[String], &BytesStart) -> Result<()>) -> Result<()> {
    walk(xml, |parents, event| match event {
        Event::Start(element) | Event::Empty(element) => visitor(parents, element),
        _ => Ok(()),
    })
}

fn rewrite(
    xml: &str,
    mut transform: impl FnMut(&[String], &Event, &mut Writer<Vec<u8>>) -> Result<()>,
) -> Result<String> {
    let mut writer = Writer::new(Vec::with_capacity(xml.len()));
    walk(xml, |parents, event| transform(parents, event, &mut writer))?;
    Ok(String::from_utf8(writer.into_inner())?)
}

fn walk(xml: &str, mut visitor: impl FnMut(&[String], &Event) -> Result<()>) -> Result<()> {
    let mut reader = Reader::from_str(xml.trim_start_matches('\u{feff}'));
    let mut parents = Vec::new();
    loop {
        let event = reader.read_event()?;
        match &event {
            Event::Eof => {
                ensure!(parents.is_empty(), "incomplete XML");
                return Ok(());
            }
            Event::Start(element) => {
                visitor(&parents, &event)?;
                parents.push(tag(element));
            }
            Event::End(_) => {
                parents.pop();
                visitor(&parents, &event)?;
            }
            _ => visitor(&parents, &event)?,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_options_replace_the_previous_ones() {
        let all = InstallerOptions {
            quiet: true,
            clean: true,
            unattended: true,
            restart: false,
        };
        let first = set_options(SETUP, all).unwrap();
        for name in PROPERTIES {
            assert_eq!(first.matches(name).count(), 1, "{name}");
        }
        let again = set_options(&first, all).unwrap();
        let none = set_options(&first, InstallerOptions::default()).unwrap();
        for name in PROPERTIES {
            assert_eq!(again.matches(name).count(), 1, "{name}");
            assert!(!none.contains(name), "{name}");
        }
        assert!(none.contains("Existing"));
    }

    const SETUP: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<setup title="${{Title}}">
	<strings>
		<string name="Eula" value="NvApp\Eula_${{Locale}}.html"/>
		<string name="Dll" value="NVI2"/>
	</strings>
	<install><sub-package><properties><bool name="Inner" value="1 &amp; 2"/></properties></sub-package></install>
	<properties>
		<bool name="Existing" value="true"/>
	</properties>
	<manifest>
		<file name="setup.cfg"/>
		<file name="${{Eula}}"/>
		<file name="${{Dll}}/NVI2.dll" core="true"/>
	</manifest>
</setup>"#;

    fn without_app(folder: &str) -> bool {
        folder.starts_with("NvApp")
    }

    #[test]
    fn drops_only_manifest_files_from_removed_folders() {
        let patched = drop_removed_files(SETUP, without_app).unwrap();
        assert!(!patched.contains(r#"<file name="${{Eula}}"/>"#));
        assert!(patched.contains(r#"<file name="setup.cfg"/>"#));
        assert!(patched.contains(r#"<file name="${{Dll}}/NVI2.dll" core="true"/>"#));
        assert!(patched.contains("1 &amp; 2"));
        let kept = drop_removed_files(SETUP, |_| false).unwrap();
        assert!(kept.contains(r#"<file name="${{Eula}}"/>"#));
    }

    #[test]
    fn adds_properties_once_at_the_top_level() {
        let options = InstallerOptions {
            quiet: true,
            clean: true,
            unattended: true,
            restart: false,
        };
        let patched = set_options(SETUP, options).unwrap();
        for (name, value) in [
            ("EnableTelemetry", "false"),
            ("CleanInstall", "true"),
            ("ProgressOnly", "true"),
            ("IgnoreReboot", "true"),
        ] {
            let node = format!(r#"<bool name="{name}" value="{value}"/>"#);
            assert_eq!(patched.matches(&node).count(), 1, "{name}");
        }
        let restarts = InstallerOptions {
            restart: true,
            ..options
        };
        let patched = set_options(SETUP, restarts).unwrap();
        assert!(patched.contains("ProgressOnly") && !patched.contains("IgnoreReboot"));
        let plain = set_options(SETUP, InstallerOptions::default()).unwrap();
        assert!(
            !plain.contains("EnableTelemetry")
                && !plain.contains("CleanInstall")
                && !plain.contains("ProgressOnly")
        );
    }

    #[test]
    fn rejects_unknown_or_truncated_setup() {
        let options = InstallerOptions::default();
        assert!(set_options("<setup></setup>", options).is_err());
        assert!(set_options("<setup><properties>", options).is_err());
    }

    #[test]
    fn blanks_only_presentation_urls() {
        let xml = "\u{feff}<p><string name=\"ProgressPresentationUrl\" value=\"https://a\"/>\
                   <string name=\"ProgressPresentationSelectedPackageUrl\" value=\"https://b\"/>\
                   <string name=\"PresentationGroups\" value=\"x\"/></p>";
        let patched = patch_presentations(xml).unwrap();
        assert!(!patched.contains("https://"));
        assert!(patched.contains(r#"value="x""#));
    }

    #[test]
    fn reports_dependencies_on_removed_packages() {
        let manifest = |folder: &str, text: &str| PackageManifest {
            folder: folder.into(),
            text: text.into(),
        };
        let manifests = [
            manifest(
                "NvCpl",
                r#"<nvi name="Cpl"><dependencies><package type="requires" package="Box.Local"/><package type="after" package="App"/></dependencies></nvi>"#,
            ),
            manifest(
                "NvContainer",
                r#"<nvi name="${{Id}}"><strings><string name="Id" value="Box.Local"/></strings></nvi>"#,
            ),
            manifest("NvApp", r#"<nvi name="App"/>"#),
        ];
        let broken = broken_dependencies(&manifests, |folder| folder != "NvCpl").unwrap();
        assert_eq!(broken, ["Cpl needs Box.Local"]);
        assert!(
            broken_dependencies(&manifests, without_app)
                .unwrap()
                .is_empty()
        );
    }
}
