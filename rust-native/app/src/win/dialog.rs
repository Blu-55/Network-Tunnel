//! Native "open executable" file picker using `GetOpenFileNameW` (comdlg32)
//! so no additional crate is needed for Browse.

use super::wide;
use std::mem::size_of;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};

/// Shows the modal file picker filtered to `*.exe`. Returns `None` when the
/// user cancels. Cancel/error both come back as a false `BOOL` from the API.
pub fn pick_executable() -> Option<String> {
    let filter: Vec<u16> = "Programs (*.exe)\0*.exe\0All files (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let title = wide("Choose an application");
    let mut file = vec![0u16; 32768];
    let ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_HIDEREADONLY
            | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    let mut ofn = ofn;
    // SAFETY: `ofn` is fully initialized with live buffers that outlive the
    // modal call; the API writes the chosen path into `file` and NUL-terminates.
    let ok = unsafe { GetOpenFileNameW(&mut ofn) }.as_bool();
    if !ok {
        return None;
    }
    let len = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    if len == 0 {
        None
    } else {
        Some(String::from_utf16_lossy(&file[..len]))
    }
}
