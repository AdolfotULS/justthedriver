use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, ptr::null_mut};

use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Shell::{
            DefSubclassProc, DragAcceptFiles, DragFinish, DragQueryFileW, HDROP, SetWindowSubclass,
        },
        WindowsAndMessaging::{
            ChangeWindowMessageFilterEx, MSGFLT_ALLOW, WM_COPYDATA, WM_DROPFILES,
        },
    },
};

const WM_COPYGLOBALDATA: u32 = 0x49;
const COUNT_FILES: u32 = u32::MAX;

type Receiver = Box<dyn Fn(Vec<PathBuf>)>;

/// Receives the files dropped on a window.
///
/// Explorer has fewer rights than this program, so Windows blocks the usual way of dropping
/// files. Only these older messages can be allowed.
///
/// # Safety
///
/// The window must be valid, belong to this thread and be used once.
pub unsafe fn accept(window: HWND, receiver: impl Fn(Vec<PathBuf>) + 'static) {
    let receiver: *mut Receiver = Box::into_raw(Box::new(Box::new(receiver)));
    unsafe {
        for message in [WM_DROPFILES, WM_COPYDATA, WM_COPYGLOBALDATA] {
            ChangeWindowMessageFilterEx(window, message, MSGFLT_ALLOW, null_mut());
        }
        SetWindowSubclass(window, Some(handle), 1, receiver as usize);
        DragAcceptFiles(window, 1);
    }
}

unsafe extern "system" fn handle(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    receiver: usize,
) -> LRESULT {
    unsafe {
        if message != WM_DROPFILES {
            return DefSubclassProc(window, message, wparam, lparam);
        }
        let files = dropped_files(wparam as HDROP);
        DragFinish(wparam as HDROP);
        (*(receiver as *const Receiver))(files);
        0
    }
}

unsafe fn dropped_files(drop: HDROP) -> Vec<PathBuf> {
    unsafe {
        (0..DragQueryFileW(drop, COUNT_FILES, null_mut(), 0))
            .map(|index| {
                let length = DragQueryFileW(drop, index, null_mut(), 0) as usize;
                let mut name = vec![0; length + 1];
                DragQueryFileW(drop, index, name.as_mut_ptr(), name.len() as u32);
                OsString::from_wide(&name[..length]).into()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signature::wide;
    use std::{cell::RefCell, mem::size_of, rc::Rc};
    use windows_sys::{
        Win32::{
            System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            UI::{
                Shell::DROPFILES,
                WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE, SendMessageW},
            },
        },
        core::w,
    };

    #[test]
    fn receives_every_dropped_file() {
        let received = Rc::new(RefCell::new(Vec::new()));
        let names: Vec<u16> = [r"C:\a b\ñ.exe", r"C:\c.txt", ""]
            .iter()
            .flat_map(wide)
            .collect();
        unsafe {
            let window = CreateWindowExW(
                0,
                w!("STATIC"),
                null_mut(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                null_mut(),
                null_mut(),
            );
            let target = received.clone();
            accept(window, move |files| target.borrow_mut().extend(files));
            let start = size_of::<DROPFILES>();
            let memory = GlobalAlloc(GMEM_MOVEABLE, start + names.len() * 2);
            let data = GlobalLock(memory).cast::<u8>();
            data.cast::<DROPFILES>().write_unaligned(DROPFILES {
                pFiles: start as u32,
                fWide: 1,
                ..Default::default()
            });
            data.add(start)
                .cast::<u16>()
                .copy_from_nonoverlapping(names.as_ptr(), names.len());
            GlobalUnlock(memory);
            SendMessageW(window, WM_DROPFILES, memory as usize, 0);
            DestroyWindow(window);
        }
        let expected: Vec<PathBuf> = [r"C:\a b\ñ.exe", r"C:\c.txt"].map(PathBuf::from).into();
        assert_eq!(*received.borrow(), expected);
    }
}
