use std::{
    ffi::c_void,
    mem::size_of,
    ptr::{null, null_mut},
};

use windows_sys::{
    Wdk::System::SystemServices::RtlGetVersion,
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::*,
            Properties::{
                DEVPKEY_Device_DeviceDesc, DEVPKEY_Device_Driver, DEVPKEY_Device_DriverInfPath,
                DEVPKEY_Device_DriverProvider, DEVPKEY_Device_DriverVersion,
                DEVPKEY_Device_HardwareIds, DEVPKEY_Device_InstanceId,
            },
        },
        Foundation::{DEVPROPKEY, FreeLibrary},
        System::{
            LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            Power::{
                POWER_PLATFORM_ROLE_V2, PlatformRoleMobile, PlatformRoleSlate,
                PowerDeterminePlatformRoleEx,
            },
            SystemInformation::OSVERSIONINFOW,
        },
    },
    core::{GUID, w},
};

const WINDOWS_11_FIRST_BUILD: u32 = 22000;
/// Windows calls such a card "Display" or "Microsoft Basic Display Adapter".
const WITHOUT_DRIVER: &str = "NVIDIA card without its driver";

#[derive(Debug)]
pub struct Gpu {
    pub name: String,
    pub device_id: String,
    pub driver_version: Option<String>,
    /// Whether the computer is a laptop. The name of older cards does not say it.
    pub portable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Display,
    Audio,
    AudioController,
}

pub struct NvidiaDevice {
    pub kind: DeviceKind,
    pub instance: String,
    /// Registry key with the driver settings of the device.
    pub class_key: String,
}

impl Gpu {
    pub fn is_laptop(&self) -> bool {
        self.portable || is_laptop(&self.name)
    }
}

pub fn is_laptop(name: &str) -> bool {
    name.contains("Laptop") || name.contains("Max-Q")
}

/// Whether this computer is a laptop or a tablet.
pub fn is_portable() -> bool {
    let role = unsafe { PowerDeterminePlatformRoleEx(POWER_PLATFORM_ROLE_V2) };
    [PlatformRoleMobile, PlatformRoleSlate].contains(&role)
}

/// Whether the installed driver is Studio. `None` if the driver does not say it.
///
/// Windows does not store it anywhere: only the driver knows, through its public NVAPI library.
pub fn has_studio_driver() -> Option<bool> {
    const INITIALIZE: u32 = 0x0150_e828;
    const UNLOAD: u32 = 0xd22b_dd7e;
    const DRIVER_INFO: u32 = 0x721f_aceb;
    const STUDIO: u32 = 1 << 1;
    const OTHER_KINDS: u32 = 0b111 << 2;

    #[repr(C)]
    struct DriverInfo {
        version: u32,
        driver: u32,
        branch: [u8; 64],
        flags: u32,
    }
    type Query = unsafe extern "C" fn(u32) -> *const c_void;
    type Simple = unsafe extern "C" fn() -> i32;
    type Read = unsafe extern "C" fn(*mut DriverInfo) -> i32;

    unsafe {
        let library = LoadLibraryExW(w!("nvapi64.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if library.is_null() {
            return None;
        }
        let read = || {
            let query: Query = std::mem::transmute(GetProcAddress(
                library,
                c"nvapi_QueryInterface".as_ptr().cast(),
            )?);
            let function = |id| Some(query(id)).filter(|function| !function.is_null());
            let initialize: Simple = std::mem::transmute(function(INITIALIZE)?);
            let unload: Simple = std::mem::transmute(function(UNLOAD)?);
            let read: Read = std::mem::transmute(function(DRIVER_INFO)?);
            if initialize() != 0 {
                return None;
            }
            let mut info = DriverInfo {
                version: size_of::<DriverInfo>() as u32 | 1 << 16,
                driver: 0,
                branch: [0; 64],
                flags: 0,
            };
            let found = read(&mut info) == 0 && info.flags & (STUDIO | OTHER_KINDS) != 0;
            unload();
            found.then_some(info.flags & STUDIO != 0)
        };
        let studio = read();
        // The library must not stay open while the driver is replaced.
        FreeLibrary(library);
        studio
    }
}

pub fn detect() -> Vec<Gpu> {
    let mut gpus = Vec::new();
    let portable = is_portable();
    // Without a driver, the card has no class.
    for_each_device(DIGCF_PRESENT | DIGCF_ALLCLASSES, null(), |property| {
        gpus.extend(read_gpu(property, portable));
    });
    // The first one is the card that the program works with.
    gpus.sort_by_key(|gpu| gpu.driver_version.is_none());
    gpus
}

fn read_gpu(property: &dyn Fn(&DEVPROPKEY) -> Option<String>, portable: bool) -> Option<Gpu> {
    let hardware_ids = property(&DEVPKEY_Device_HardwareIds)?;
    if device_kind(&hardware_ids) != Some(DeviceKind::Display) {
        return None;
    }
    let has_driver =
        property(&DEVPKEY_Device_DriverProvider).is_some_and(|name| name.contains("NVIDIA"));
    Some(Gpu {
        name: property(&DEVPKEY_Device_DeviceDesc)
            .filter(|_| has_driver)
            .unwrap_or_else(|| WITHOUT_DRIVER.into()),
        device_id: nvidia_device_id(&hardware_ids)?,
        driver_version: property(&DEVPKEY_Device_DriverVersion)
            .filter(|_| has_driver)
            .as_deref()
            .and_then(nvidia_version),
        portable,
    })
}

/// The names that Windows gave to the INF of the driver that each card uses, such as `oem10.inf`.
pub fn driver_infs() -> Vec<String> {
    let mut infs = Vec::new();
    for_each_device(DIGCF_PRESENT | DIGCF_ALLCLASSES, null(), |property| {
        if property(&DEVPKEY_Device_HardwareIds)
            .is_some_and(|ids| device_kind(&ids) == Some(DeviceKind::Display))
        {
            infs.extend(property(&DEVPKEY_Device_DriverInfPath));
        }
    });
    infs
}

pub fn nvidia_devices() -> Vec<NvidiaDevice> {
    let mut devices = Vec::new();
    for_each_device(DIGCF_PRESENT | DIGCF_ALLCLASSES, null(), |property| {
        let read = || {
            Some(NvidiaDevice {
                kind: device_kind(&property(&DEVPKEY_Device_HardwareIds)?)?,
                instance: property(&DEVPKEY_Device_InstanceId)?,
                class_key: format!(
                    r"SYSTEM\CurrentControlSet\Control\Class\{}",
                    property(&DEVPKEY_Device_Driver)?
                ),
            })
        };
        devices.extend(read());
    });
    devices
}

fn device_kind(hardware_ids: &str) -> Option<DeviceKind> {
    let ids = hardware_ids.to_ascii_uppercase();
    if ids.starts_with(r"HDAUDIO\FUNC_01&VEN_10DE&") {
        Some(DeviceKind::Audio)
    } else if !ids.starts_with(r"PCI\VEN_10DE&") {
        None
    } else if ids.contains("&CC_03") {
        Some(DeviceKind::Display)
    } else if ids.contains("&CC_0403") {
        Some(DeviceKind::AudioController)
    } else {
        None
    }
}

fn for_each_device(
    flags: u32,
    class: *const GUID,
    mut visit: impl FnMut(&dyn Fn(&DEVPROPKEY) -> Option<String>),
) {
    unsafe {
        let devices = SetupDiGetClassDevsW(class, null(), null_mut(), flags);
        for index in 0.. {
            let mut device = SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInfo(devices, index, &mut device) == 0 {
                break;
            }
            visit(&|key| read_property(devices, &device, key));
        }
        SetupDiDestroyDeviceInfoList(devices);
    }
}

pub fn is_windows_11() -> bool {
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    unsafe { RtlGetVersion(&mut info) };
    info.dwBuildNumber >= WINDOWS_11_FIRST_BUILD
}

unsafe fn read_property(
    devices: HDEVINFO,
    device: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut kind = 0;
    let mut bytes = 0;
    let found = unsafe {
        SetupDiGetDevicePropertyW(
            devices,
            device,
            key,
            &mut kind,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut bytes,
            0,
        )
    };
    if found == 0 {
        return None;
    }
    // The separators of string lists become spaces.
    let text = String::from_utf16_lossy(&buffer[..bytes as usize / 2]).replace('\0', " ");
    Some(text.trim_end().to_owned())
}

fn nvidia_device_id(hardware_id: &str) -> Option<String> {
    let upper = hardware_id.to_ascii_uppercase();
    let (_, rest) = upper.split_once("VEN_10DE&DEV_")?;
    rest.get(..4).map(str::to_owned)
}

pub fn nvidia_version(windows_version: &str) -> Option<String> {
    let digits: String = windows_version
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    let version = digits.get(digits.len().checked_sub(5)?..)?;
    Some(format!("{}.{}", &version[..3], &version[3..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_device_id_only_from_nvidia_hardware() {
        let nvidia = r"PCI\VEN_10DE&DEV_2783&SUBSYS_00000000&REV_A1";
        assert_eq!(nvidia_device_id(nvidia).as_deref(), Some("2783"));
        assert_eq!(nvidia_device_id(r"PCI\VEN_1002&DEV_164E"), None);
    }

    #[test]
    fn finds_a_card_without_its_driver() {
        let card = r"PCI\VEN_10DE&DEV_2783 PCI\VEN_10DE&DEV_2783&CC_0300";
        let read = |name: &str, driver: Option<(&str, &str)>| {
            let property = |key: &DEVPROPKEY| {
                let same = |other: &DEVPROPKEY| {
                    (key.fmtid.data1, key.pid) == (other.fmtid.data1, other.pid)
                };
                let text = if same(&DEVPKEY_Device_HardwareIds) {
                    Some(card)
                } else if same(&DEVPKEY_Device_DeviceDesc) {
                    Some(name)
                } else if same(&DEVPKEY_Device_DriverProvider) {
                    driver.map(|(provider, _)| provider)
                } else {
                    driver.map(|(_, version)| version)
                };
                text.map(str::to_owned)
            };
            let gpu = read_gpu(&property, false).unwrap();
            assert_eq!(gpu.device_id, "2783");
            (gpu.name, gpu.driver_version)
        };
        let without = (WITHOUT_DRIVER.to_owned(), None);
        assert_eq!(read("Display", None), without);
        let basic = Some(("Microsoft", "10.0.26100.1"));
        assert_eq!(read("Microsoft Basic Display Adapter", basic), without);
        let nvidia = Some(("NVIDIA", "32.0.16.2147"));
        let expected = ("NVIDIA GeForce".to_owned(), Some("621.47".to_owned()));
        assert_eq!(read("NVIDIA GeForce", nvidia), expected);
    }

    #[test]
    fn asks_the_driver_for_its_kind_without_failing() {
        // Computers without an NVIDIA driver, such as the CI ones, have no answer.
        assert!(has_studio_driver().is_none() || !detect().is_empty());
    }

    #[test]
    fn classifies_nvidia_devices() {
        for (ids, kind) in [
            (
                r"PCI\VEN_10DE&DEV_2783 PCI\VEN_10DE&DEV_2783&CC_030000",
                Some(DeviceKind::Display),
            ),
            (
                r"PCI\VEN_10DE&DEV_22BC PCI\VEN_10DE&DEV_22BC&CC_0403",
                Some(DeviceKind::AudioController),
            ),
            (
                r"HDAUDIO\FUNC_01&VEN_10DE&DEV_00A5",
                Some(DeviceKind::Audio),
            ),
            (r"PCI\VEN_10DE&DEV_1AD8&CC_0C8000", None),
            (r"PCI\VEN_1002&DEV_164E&CC_0300", None),
        ] {
            assert_eq!(device_kind(ids), kind, "{ids}");
        }
    }

    #[test]
    fn converts_windows_version_to_nvidia_version() {
        assert_eq!(nvidia_version("32.0.16.2147").as_deref(), Some("621.47"));
        assert_eq!(nvidia_version("1.2"), None);
    }
}
