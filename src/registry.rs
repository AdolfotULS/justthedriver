use std::{
    io,
    ptr::{null, null_mut},
};

use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
    System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_BINARY, REG_DWORD,
        REG_EXPAND_SZ, REG_SZ, RRF_NOEXPAND, RRF_RT_ANY, RegCloseKey, RegDeleteKeyValueW,
        RegDeleteKeyW, RegDeleteTreeW, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW,
        RegSetKeyValueW,
    },
};

use crate::signature::wide;

/// Everything the program writes goes through a root, so tests can use a private hive.
pub struct Root(HKEY);

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Value {
    kind: u32,
    data: Vec<u8>,
}

impl Value {
    pub fn dword(number: u32) -> Self {
        Self {
            kind: REG_DWORD,
            data: number.to_le_bytes().to_vec(),
        }
    }

    pub fn binary(data: &[u8]) -> Self {
        Self {
            kind: REG_BINARY,
            data: data.to_vec(),
        }
    }

    pub fn text(text: &str) -> Self {
        Self {
            kind: REG_SZ,
            data: wide(text).into_iter().flat_map(u16::to_le_bytes).collect(),
        }
    }

    pub fn as_text(&self) -> Option<String> {
        if self.kind != REG_SZ && self.kind != REG_EXPAND_SZ {
            return None;
        }
        let units: Vec<u16> = self
            .data
            .as_chunks()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .take_while(|&unit| unit != 0)
            .collect();
        Some(String::from_utf16_lossy(&units))
    }
}

impl Root {
    pub fn machine() -> Self {
        Self(HKEY_LOCAL_MACHINE)
    }

    pub fn read(&self, key: &str, name: &str) -> io::Result<Option<Value>> {
        let (key, name) = (wide(key), wide(name));
        let mut kind = 0;
        let mut size = 0;
        let mut read = |buffer: *mut u8, size: &mut u32| unsafe {
            RegGetValueW(
                self.0,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_ANY | RRF_NOEXPAND,
                &mut kind,
                buffer.cast(),
                size,
            )
        };
        match read(null_mut(), &mut size) {
            ERROR_SUCCESS => {}
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => return Ok(None),
            code => return Err(io::Error::from_raw_os_error(code as i32)),
        }
        let mut data = vec![0; size as usize];
        check(read(data.as_mut_ptr(), &mut size))?;
        data.truncate(size as usize);
        Ok(Some(Value { kind, data }))
    }

    pub fn write(&self, key: &str, name: &str, value: &Value) -> io::Result<()> {
        let (key, name) = (wide(key), wide(name));
        check(unsafe {
            RegSetKeyValueW(
                self.0,
                key.as_ptr(),
                name.as_ptr(),
                value.kind,
                value.data.as_ptr().cast(),
                value.data.len() as u32,
            )
        })
    }

    /// Whether Windows lets this program change the values of a key. It changes nothing.
    pub fn check_writable(&self, key: &str) -> io::Result<()> {
        let key = wide(key);
        let mut open = null_mut();
        check(unsafe { RegOpenKeyExW(self.0, key.as_ptr(), 0, KEY_SET_VALUE, &mut open) })?;
        unsafe { RegCloseKey(open) };
        Ok(())
    }

    pub fn delete(&self, key: &str, name: &str) -> io::Result<()> {
        let (key, name) = (wide(key), wide(name));
        ignore_missing(unsafe { RegDeleteKeyValueW(self.0, key.as_ptr(), name.as_ptr()) })
    }

    /// `None` removes the value.
    pub fn set(&self, key: &str, name: &str, value: Option<&Value>) -> io::Result<()> {
        match value {
            Some(value) => self.write(key, name, value),
            None => self.delete(key, name),
        }
    }

    /// Deletes a value of this program, and its key when nothing else is left in it.
    pub fn forget(&self, key: &str, name: &str) -> io::Result<()> {
        self.delete(key, name)?;
        self.delete_if_empty(key)
    }

    pub fn delete_if_empty(&self, key: &str) -> io::Result<()> {
        let key = wide(key);
        let (mut subkeys, mut values) = (0, 0);
        let counted = unsafe {
            let mut open = null_mut();
            match RegOpenKeyExW(self.0, key.as_ptr(), 0, KEY_QUERY_VALUE, &mut open) {
                ERROR_SUCCESS => {}
                code => return ignore_missing(code),
            }
            let code = RegQueryInfoKeyW(
                open,
                null_mut(),
                null_mut(),
                null(),
                &mut subkeys,
                null_mut(),
                null_mut(),
                &mut values,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            );
            RegCloseKey(open);
            code
        };
        check(counted)?;
        if subkeys > 0 || values > 0 {
            return Ok(());
        }
        ignore_missing(unsafe { RegDeleteKeyW(self.0, key.as_ptr()) })
    }

    pub fn delete_key(&self, key: &str) -> io::Result<()> {
        let key = wide(key);
        ignore_missing(unsafe { RegDeleteTreeW(self.0, key.as_ptr()) })
    }
}

fn ignore_missing(code: u32) -> io::Result<()> {
    match code {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
        code => check(code),
    }
}

fn check(code: u32) -> io::Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

#[cfg(test)]
pub mod testing {
    use super::*;
    use windows_sys::Win32::System::Registry::{KEY_ALL_ACCESS, RegLoadAppKeyW};

    /// Private registry stored in a temporary file; the real one is never touched.
    pub struct Hive {
        pub root: Root,
        _directory: tempfile::TempDir,
    }

    impl Default for Hive {
        fn default() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let file = wide(directory.path().join("hive"));
            let mut root = null_mut();
            check(unsafe { RegLoadAppKeyW(file.as_ptr(), &mut root, KEY_ALL_ACCESS, 0, 0) })
                .unwrap();
            Self {
                root: Root(root),
                _directory: directory,
            }
        }
    }

    impl Root {
        pub fn has_key(&self, key: &str) -> bool {
            let key = wide(key);
            let mut open = null_mut();
            let code =
                unsafe { RegOpenKeyExW(self.0, key.as_ptr(), 0, KEY_QUERY_VALUE, &mut open) };
            if code == ERROR_SUCCESS {
                unsafe { RegCloseKey(open) };
            }
            code == ERROR_SUCCESS
        }
    }

    impl Drop for Hive {
        fn drop(&mut self) {
            unsafe { RegCloseKey(self.root.0) };
        }
    }

    #[test]
    fn the_last_value_takes_its_key_with_it() {
        let hive = Hive::default();
        let root = &hive.root;
        root.forget("A", "missing").unwrap();
        for name in ["x", "y"] {
            root.write("A", name, &Value::dword(1)).unwrap();
        }
        root.write(r"B\inside", "x", &Value::dword(1)).unwrap();
        root.write("B", "x", &Value::dword(1)).unwrap();

        root.forget("A", "x").unwrap();
        assert_eq!(root.read("A", "y").unwrap(), Some(Value::dword(1)));
        root.forget("A", "y").unwrap();
        assert!(!root.has_key("A"));
        root.forget("B", "x").unwrap();
        assert!(root.has_key(r"B\inside"));
    }

    #[test]
    fn checks_a_key_without_changing_it() {
        let hive = Hive::default();
        let root = &hive.root;
        let missing = root.check_writable("A").unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        assert!(!root.has_key("A"));
        root.write("A", "x", &Value::dword(1)).unwrap();
        root.check_writable("A").unwrap();
    }

    #[test]
    fn writes_reads_and_deletes_values() {
        let hive = Hive::default();
        let root = &hive.root;
        assert_eq!(root.read(r"A\B", "x").unwrap(), None);
        root.write(r"A\B", "x", &Value::text("naïve")).unwrap();
        let read = root.read(r"A\B", "x").unwrap().unwrap();
        assert_eq!(read.as_text().as_deref(), Some("naïve"));
        root.delete(r"A\B", "x").unwrap();
        root.delete(r"A\B", "x").unwrap();
        assert_eq!(root.read(r"A\B", "x").unwrap(), None);
        root.write(r"A\B", "y", &Value::dword(1)).unwrap();
        root.delete_key(r"A\B").unwrap();
        root.delete_key(r"A\B").unwrap();
        assert_eq!(root.read(r"A\B", "y").unwrap(), None);
    }
}
