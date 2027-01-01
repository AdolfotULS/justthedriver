//! Keeps Windows Update from installing another graphics driver during an installation.

use anyhow::{Context, Result};

use crate::{
    registry::{Root, Value},
    tweaks::PROGRAM_KEY,
};

const JOURNAL: &str = "BlockedUpdates";

/// The first one stops the search of a driver when Windows finds a device. The second one leaves
/// drivers out of Windows Update.
const BLOCKED: [(&str, &str, u32); 2] = [
    (
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching",
        "SearchOrderConfig",
        0,
    ),
    (
        r"SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate",
        "ExcludeWUDriversInQualityUpdate",
        1,
    ),
];

/// Restores the previous values when it ends, also after an error.
pub struct Block<'a>(&'a Root);

impl Block<'_> {
    pub fn end(self) -> Result<()> {
        restore(self.0)
    }
}

impl Drop for Block<'_> {
    fn drop(&mut self) {
        let _ = restore(self.0);
    }
}

pub fn block(root: &Root) -> Result<Block<'_>> {
    // A block that was never restored must not be taken for the values of the user.
    restore(root)?;
    let previous = BLOCKED
        .iter()
        .map(|(key, name, _)| root.read(key, name))
        .collect::<Result<Vec<_>, _>>()?;
    let text = serde_json::to_string(&previous)?;
    root.write(PROGRAM_KEY, JOURNAL, &Value::text(&text))?;
    let block = Block(root);
    for (key, name, value) in BLOCKED {
        root.write(key, name, &Value::dword(value))
            .with_context(|| format!("could not change {key}\\{name}"))?;
    }
    Ok(block)
}

pub fn is_blocked(root: &Root) -> Result<bool> {
    Ok(root.read(PROGRAM_KEY, JOURNAL)?.is_some())
}

/// Does nothing if there is no block left.
pub fn restore(root: &Root) -> Result<()> {
    let Some(journal) = root.read(PROGRAM_KEY, JOURNAL)? else {
        return Ok(());
    };
    let previous: [Option<Value>; BLOCKED.len()] =
        serde_json::from_str(&journal.as_text().unwrap_or_default())
            .context("the record of the Windows Update settings is damaged")?;
    for ((key, name, value), previous) in BLOCKED.into_iter().zip(previous) {
        // Another value means that someone changed it meanwhile.
        if root.read(key, name)? == Some(Value::dword(value)) {
            root.set(key, name, previous.as_ref())
                .with_context(|| format!("could not restore {key}\\{name}"))?;
            if previous.is_none() {
                // An empty key changes nothing, so it must not stop the rest.
                let _ = root.delete_if_empty(key);
            }
        }
    }
    Ok(root.forget(PROGRAM_KEY, JOURNAL)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::testing::Hive;

    fn values(root: &Root) -> [Option<Value>; 2] {
        BLOCKED.map(|(key, name, _)| root.read(key, name).unwrap())
    }

    fn blocked() -> [Option<Value>; 2] {
        BLOCKED.map(|(_, _, value)| Some(Value::dword(value)))
    }

    /// One value that exists and another that does not.
    fn hive() -> (Hive, [Option<Value>; 2]) {
        let hive = Hive::default();
        let (key, name, _) = BLOCKED[0];
        hive.root.write(key, name, &Value::dword(1)).unwrap();
        (hive, [Some(Value::dword(1)), None])
    }

    #[test]
    fn restores_the_values_when_it_ends_or_fails() {
        let (hive, original) = hive();
        let root = &hive.root;
        let block = block(root).unwrap();
        assert_eq!(values(root), blocked());
        block.end().unwrap();
        assert_eq!(values(root), original);
        assert!(!root.has_key(BLOCKED[1].0));

        let fails = || -> Result<()> {
            let _block = super::block(root)?;
            assert_eq!(values(root), blocked());
            anyhow::bail!("the installation failed")
        };
        assert!(fails().is_err());
        assert_eq!(values(root), original);
        assert!(!root.has_key(PROGRAM_KEY));
    }

    #[test]
    fn restores_a_block_that_was_cut_short() {
        let (hive, original) = hive();
        let root = &hive.root;
        std::mem::forget(block(root).unwrap());
        assert_eq!(values(root), blocked());
        assert!(is_blocked(root).unwrap());
        // Installing again must keep the first values, not the blocked ones.
        std::mem::forget(block(root).unwrap());
        restore(root).unwrap();
        assert_eq!(values(root), original);
        assert!(!is_blocked(root).unwrap());
        restore(root).unwrap();
        assert_eq!(values(root), original);
    }

    #[test]
    fn keeps_what_someone_changed_meanwhile() {
        let (hive, _) = hive();
        let root = &hive.root;
        let block = block(root).unwrap();
        let (key, name, _) = BLOCKED[0];
        root.write(key, name, &Value::dword(2)).unwrap();
        block.end().unwrap();
        assert_eq!(values(root), [Some(Value::dword(2)), None]);
    }
}
