//! Child-process ownership (Job Objects) and read-only process inspection.
//!
//! Tunnel tools are started directly with `CreateProcessW` (never through
//! cmd.exe / batch scripts), suspended until they are assigned to a Job Object
//! with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, then resumed. Stopping the
//! tunnel terminates the job, which takes the whole child tree down; if the
//! Network Tunnel process dies, Windows closes the job handle and kills the
//! tree as well.

use super::wide;
use crate::cmdline;
use crate::platform::{ProcessHandle, ProcessIdentity, ProcessInfo};
use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;
use std::sync::OnceLock;
use windows::core::{HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, BOOL, ERROR_INVALID_PARAMETER, FILETIME, HANDLE, HWND, INVALID_HANDLE_VALUE,
    LPARAM, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_ALWAYS,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Threading::{
    CreateProcessW, GetCurrentProcessId, GetExitCodeProcess, GetProcessTimes, OpenProcess,
    QueryFullProcessImageNameW, ResumeThread, TerminateProcess, WaitForSingleObject,
    CREATE_NO_WINDOW, CREATE_SUSPENDED, PROCESS_INFORMATION, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    STARTF_USESTDHANDLES, STARTUPINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, ShowWindowAsync, SW_HIDE,
    SW_SHOWNA, WM_CLOSE,
};

/// Public process entry used by inspection helpers.
#[derive(Debug, Clone)]
pub struct ProcEntry {
    pub pid: u32,
    pub parent_pid: u32,
    pub exe_name: String,
}

pub fn is_alive_pid(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: OpenProcess only queries the kernel for a handle; no pointers.
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return false;
    };
    let mut code = 0u32;
    // SAFETY: `handle` was just opened with query rights; `code` is a valid out pointer.
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) }.is_ok();
    // SAFETY: handle is owned here and not used afterwards.
    unsafe {
        let _ = CloseHandle(handle);
    }
    ok && code == 259 // STILL_ACTIVE
}

/// Snapshot of all processes (pid, parent pid, executable base name).
pub fn snapshot_processes() -> Vec<ProcEntry> {
    snapshot_processes_matching(&[])
}

fn snapshot_processes_matching(exe_names: &[&str]) -> Vec<ProcEntry> {
    let mut out = Vec::new();
    // SAFETY: snapshot call takes only flags and an ignored pid; the returned
    // handle is checked against INVALID_HANDLE_VALUE before use.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    let Ok(snap) = snap else { return out };
    if snap == INVALID_HANDLE_VALUE {
        return out;
    }
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `snap` is a valid snapshot handle and `entry` is a properly sized out struct.
    unsafe {
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let name_end = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = &entry.szExeFile[..name_end];
                if exe_names.is_empty()
                    || exe_names
                        .iter()
                        .any(|candidate| same_exe_name(name, candidate))
                {
                    out.push(ProcEntry {
                        pid: entry.th32ProcessID,
                        parent_pid: entry.th32ParentProcessID,
                        exe_name: String::from_utf16_lossy(name),
                    });
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

fn same_exe_name(wide_name: &[u16], name: &str) -> bool {
    char::decode_utf16(wide_name.iter().copied())
        .map(|c| {
            c.unwrap_or(char::REPLACEMENT_CHARACTER)
                .to_ascii_lowercase()
        })
        .eq(name.chars().map(|c| c.to_ascii_lowercase()))
}

/// Full image path of a process, if it is still running and accessible.
pub fn full_image_path(pid: u32) -> Option<String> {
    // SAFETY: OpenProcess only requests a query-rights handle.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let path = image_path_handle(handle);
    // SAFETY: handle is owned here and closed once.
    unsafe {
        let _ = CloseHandle(handle);
    }
    path
}

fn image_path_handle(handle: HANDLE) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let mut size = buf.len() as u32;
    // SAFETY: `handle` has PROCESS_QUERY_LIMITED_INFORMATION; buffer and length are valid.
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
    };
    ok.ok()?;
    buf.truncate(size as usize);
    Some(String::from_utf16_lossy(&buf))
}

/// All running processes whose image base name matches one of `exe_names`
/// (case-insensitive, e.g. `brave.exe`).
pub fn processes_by_name(exe_names: &[&str]) -> Vec<ProcessInfo> {
    let mut out = Vec::new();
    if exe_names.is_empty() {
        return out;
    }
    for entry in snapshot_processes_matching(exe_names) {
        if entry.pid != 0 {
            out.extend(process_info_if(entry.pid, |_| true));
        }
    }
    out
}

pub fn shortcut_processes(app_path: &str, name: &str) -> Result<Vec<ProcessInfo>, String> {
    let mut processes = Vec::new();
    for entry in snapshot_processes_matching(&[name]) {
        let mut matched_image = false;
        let info = process_info_if(entry.pid, |path| {
            matched_image = crate::platform::same_path(path, app_path);
            matched_image
        });
        if let Some(info) = info {
            processes.push(info);
        } else if matched_image && is_alive_pid(entry.pid) {
            return Err("Could not verify the proxy settings of the running app. Close it and try the shortcut again.".into());
        }
    }
    Ok(processes)
}

/// Verify the image before reading its arguments, using the same live handle
/// throughout so a reused PID cannot mix data from two processes.
pub(super) fn process_info_if(pid: u32, matches: impl FnOnce(&str) -> bool) -> Option<ProcessInfo> {
    // SAFETY: OpenProcess only requests query rights.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let result = (|| {
        let exe_path = image_path_handle(handle).filter(|path| matches(path))?;
        Some(ProcessInfo {
            pid,
            exe_path,
            command_line: query_command_line_handle(handle)?,
            created: process_creation_time(handle)?,
        })
    })();
    // SAFETY: handle is owned here and closed once.
    unsafe {
        let _ = CloseHandle(handle);
    }
    result
}

fn process_creation_time(handle: HANDLE) -> Option<u64> {
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: the caller owns a live process handle with query rights; each
    // output points to a separate writable FILETIME.
    unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) }.ok()?;
    Some((u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime))
}

pub fn process_identity(pid: u32) -> Option<ProcessIdentity> {
    // SAFETY: query-only open by PID. The returned handle is owned here.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let created = process_creation_time(handle);
    // SAFETY: close the handle exactly once after querying it.
    unsafe {
        let _ = CloseHandle(handle);
    }
    created.map(|created| ProcessIdentity { pid, created })
}

type NtQueryInformationProcessFn =
    unsafe extern "system" fn(HANDLE, u32, *mut c_void, u32, *mut u32) -> i32;

fn nt_query_information_process() -> Option<NtQueryInformationProcessFn> {
    static FN: OnceLock<Option<NtQueryInformationProcessFn>> = OnceLock::new();
    *FN.get_or_init(|| {
        // SAFETY: ntdll.dll is always loaded in every Windows process; the
        // returned pointer is only reinterpreted as the documented NtQuery
        // signature after checking it is non-null.
        unsafe {
            let ntdll = GetModuleHandleW(windows::core::w!("ntdll.dll")).ok()?;
            let addr = GetProcAddress(ntdll, windows::core::s!("NtQueryInformationProcess"))?;
            let func: unsafe extern "system" fn() -> isize = addr;
            Some(std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                NtQueryInformationProcessFn,
            >(func))
        }
    })
}

fn query_command_line_handle(handle: HANDLE) -> Option<String> {
    let func = nt_query_information_process()?;
    let mut needed = 0u32;
    // SAFETY: first call with a null buffer asks for the required size; the
    // handle has query rights and `needed` is a valid out pointer.
    let status = unsafe { func(handle, 60, std::ptr::null_mut(), 0, &mut needed) };
    if needed == 0 || needed > 1024 * 1024 {
        return None;
    }
    let _ = status;
    let mut buf = vec![0u8; needed as usize + size_of::<usize>()];
    // SAFETY: buffer is writable for its full length and the handle is valid.
    let status = unsafe {
        func(
            handle,
            60,
            buf.as_mut_ptr() as *mut c_void,
            buf.len() as u32,
            &mut needed,
        )
    };
    if status < 0 {
        return None;
    }
    // UNICODE_STRING { Length: u16, MaximumLength: u16, pad: u32, Buffer: *mut u16 }
    let byte_len = u16::from_le_bytes([buf[0], buf[1]]) as usize;
    let ptr = usize::from_le_bytes([
        buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15],
    ]);
    let base = buf.as_ptr() as usize;
    if byte_len == 0 || ptr < base || ptr + byte_len > base + buf.len() {
        return None;
    }
    let off = ptr - base;
    let (words, _) = buf[off..off + byte_len].as_chunks::<2>();
    let units: Vec<u16> = words.iter().copied().map(u16::from_le_bytes).collect();
    Some(String::from_utf16_lossy(&units))
}

/// Owns one tool process and the Job Object containing its whole tree.
pub struct JobProcess {
    job: Option<HANDLE>,
    process: HANDLE,
    pid: u32,
}

// SAFETY: the struct only holds kernel handles; every operation on them is
// thread-safe (CreateProcess handle, Job Object, Process handle).
unsafe impl Send for JobProcess {}

impl ProcessHandle for JobProcess {
    fn is_alive(&self) -> bool {
        // SAFETY: `self.process` is an owned, valid process handle.
        unsafe { WaitForSingleObject(self.process, 0) == WAIT_TIMEOUT }
    }

    fn kill(&mut self) {
        // Terminating the job takes the tool and every helper it spawned down.
        if let Some(job) = self.job.take() {
            // SAFETY: `job` is a valid Job Object handle owned by this struct.
            unsafe {
                let _ = TerminateJobObject(job, 1);
            }
            // SAFETY: process belongs to the job; wait briefly then make sure.
            unsafe {
                let _ = WaitForSingleObject(self.process, 2000);
            }
            // SAFETY: job handle is owned here and not used again.
            unsafe {
                let _ = CloseHandle(job);
            }
        }
        // SAFETY: `self.process` is an owned handle; terminating an already
        // exited process is harmless.
        unsafe {
            if WaitForSingleObject(self.process, 0) == WAIT_TIMEOUT {
                let _ = TerminateProcess(self.process, 1);
                let _ = WaitForSingleObject(self.process, 2000);
            }
            let _ = CloseHandle(self.process);
        }
        // Make the handle unusable for later Drop.
        self.process = HANDLE::default();
    }
}

impl Drop for JobProcess {
    fn drop(&mut self) {
        if !self.process.is_invalid() {
            self.kill();
        }
    }
}

impl JobProcess {
    pub fn pid(&self) -> u32 {
        self.pid
    }
}

/// Starts `program` with `args`, hidden, stdout+stderr redirected to
/// `log_path`, in a Job Object that kills the whole tree on stop or exit.
pub fn spawn(
    program: &str,
    args: &[String],
    log_path: &Path,
    cwd: &Path,
) -> Result<Box<dyn ProcessHandle>, String> {
    if let Some(dir) = log_path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Reset the log for this run.
    let _ = std::fs::write(log_path, b"");

    let log_w = wide(&log_path.to_string_lossy());
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: true.into(),
    };
    // SAFETY: path and security attributes are valid; the returned handle is
    // checked and owned by this function.
    let log_handle = unsafe {
        CreateFileW(
            PCWSTR(log_w.as_ptr()),
            FILE_GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            Some(&sa),
            OPEN_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .map_err(|e| format!("cannot open tool log {}: {e}", log_path.display()))?;

    // Assemble the command line: program, then quoted args. CreateProcessW may
    // modify the buffer, so it must be writable and NUL-terminated.
    let mut all = Vec::with_capacity(args.len() + 1);
    all.push(program.to_string());
    all.extend(args.iter().cloned());
    let mut cmdline: Vec<u16> = cmdline::join_args(&all).encode_utf16().collect();
    cmdline.push(0);
    let cwd_w = wide(&cwd.to_string_lossy());

    let si = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESTDHANDLES,
        hStdInput: HANDLE::default(),
        hStdOutput: log_handle,
        hStdError: log_handle,
        ..Default::default()
    };
    let mut pi = PROCESS_INFORMATION::default();

    // SAFETY: all pointers reference live buffers for the duration of the
    // call; the process is created suspended so the Job Object can be
    // assigned before any child process is spawned.
    let created = unsafe {
        CreateProcessW(
            None,
            PWSTR(cmdline.as_mut_ptr()),
            None,
            None,
            true,
            CREATE_NO_WINDOW | CREATE_SUSPENDED,
            None,
            PCWSTR(cwd_w.as_ptr()),
            &si,
            &mut pi,
        )
    };
    // SAFETY: the log handle was duplicated into the child; ours is no longer needed.
    unsafe {
        let _ = CloseHandle(log_handle);
    }
    if let Err(e) = created {
        return Err(format!("{e}"));
    }

    // SAFETY: CreateJobObjectW only allocates a kernel object.
    let job = unsafe { CreateJobObjectW(None, PCWSTR::null()) }.ok();
    if let Some(job) = job {
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `job` is valid; `info` is correctly sized for the class.
        let set_ok = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        }
        .is_ok();
        // SAFETY: the process was created suspended, so assigning it to the job
        // before ResumeThread guarantees every child is born inside the job.
        let assign_ok = set_ok && unsafe { AssignProcessToJobObject(job, pi.hProcess) }.is_ok();
        if !assign_ok {
            // SAFETY: closing our handle is safe; the process keeps running.
            unsafe {
                let _ = CloseHandle(job);
            }
            return resume_and_wrap(None, pi);
        }
        return resume_and_wrap(Some(job), pi);
    }
    resume_and_wrap(None, pi)
}

fn resume_and_wrap(
    job: Option<HANDLE>,
    pi: PROCESS_INFORMATION,
) -> Result<Box<dyn ProcessHandle>, String> {
    // SAFETY: thread handle is owned and valid; resuming a suspended process
    // created above is the documented use.
    let resumed = unsafe { ResumeThread(pi.hThread) };
    // SAFETY: the primary thread handle is not needed after resuming.
    unsafe {
        let _ = CloseHandle(pi.hThread);
    }
    if resumed == u32::MAX {
        // SAFETY: clean up the suspended process and job on failure.
        unsafe {
            let _ = TerminateProcess(pi.hProcess, 1);
            let _ = CloseHandle(pi.hProcess);
            if let Some(job) = job {
                let _ = CloseHandle(job);
            }
        }
        return Err("could not resume the tool process".into());
    }
    Ok(Box::new(JobProcess {
        job,
        process: pi.hProcess,
        pid: pi.dwProcessId,
    }))
}

struct HiddenWindow {
    hwnd: HWND,
    restore_transitions: bool,
}

fn disable_transitions(hwnd: HWND, disable: bool) -> bool {
    let disabled = BOOL::from(disable);
    // SAFETY: this attribute reads a Win32 BOOL for the duration of the call.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const disabled).cast(),
            size_of::<BOOL>() as u32,
        )
        .is_ok()
    }
}

fn conceal_window(hwnd: HWND) -> Option<HiddenWindow> {
    // Skip the compositor's hide animation on this window so it does not
    // linger on screen while the app handles its normal shutdown.
    let restore_transitions = disable_transitions(hwnd, true);
    // SAFETY: the asynchronous request targets this app's window.
    if unsafe { ShowWindowAsync(hwnd, SW_HIDE) }.as_bool() {
        return Some(HiddenWindow {
            hwnd,
            restore_transitions,
        });
    }
    if restore_transitions {
        disable_transitions(hwnd, false);
    }
    None
}

/// Posts `WM_CLOSE` to the application's windows, optionally concealing any
/// already visible windows until the relaunch is ready.
fn post_close(pid: u32, quiet: bool) -> Vec<HiddenWindow> {
    struct Ctx {
        pid: u32,
        quiet: bool,
        hidden: Vec<HiddenWindow>,
    }
    unsafe extern "system" fn callback(
        hwnd: HWND,
        lparam: LPARAM,
    ) -> windows::Win32::Foundation::BOOL {
        // SAFETY: `lparam` is the &mut Ctx passed by `post_close` below.
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx) };
        let mut owner = 0u32;
        // SAFETY: hwnd is provided by EnumWindows; owner is a valid out pointer.
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut owner));
        }
        if owner == ctx.pid {
            // SAFETY: the queries and asynchronous close target this app's window.
            unsafe {
                if ctx.quiet && IsWindowVisible(hwnd).as_bool() {
                    ctx.hidden.extend(conceal_window(hwnd));
                }
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        windows::Win32::Foundation::BOOL(1) // keep enumerating
    }
    let mut ctx = Ctx {
        pid,
        quiet,
        hidden: Vec::new(),
    };
    // SAFETY: callback only dereferences the pointer passed here, valid for the call.
    unsafe {
        let _ = EnumWindows(Some(callback), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.hidden
}

/// Graceful close then tree termination for a user application that is being
/// relaunched. Replaces `Close-AppProcess` (WM_CLOSE, 3s, then taskkill /T /F).
pub fn close_application(identity: ProcessIdentity, quiet: bool) -> Result<bool, String> {
    let pid = identity.pid;
    if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
        return Ok(false);
    }
    // SAFETY: query and synchronize rights let us verify and wait on this
    // exact process. Keeping this handle alive pins its PID during shutdown.
    let handle = match unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )
    } {
        Ok(handle) => handle,
        Err(error) if error.code() == HRESULT::from_win32(ERROR_INVALID_PARAMETER.0) => {
            return Ok(false);
        }
        Err(error) => return Err(format!("Could not open the application process: {error}")),
    };
    let result = (|| {
        let created =
            process_creation_time(handle).ok_or("Could not verify the application process")?;
        // SAFETY: `handle` has synchronize rights and remains open during all waits.
        if created != identity.created || unsafe { WaitForSingleObject(handle, 0) } == WAIT_OBJECT_0
        {
            return Ok(false);
        }
        let hidden = post_close(pid, quiet);
        if unsafe { WaitForSingleObject(handle, 3000) } == WAIT_OBJECT_0 {
            return Ok(true);
        }
        terminate_tree(pid);
        if unsafe { WaitForSingleObject(handle, 2000) } == WAIT_OBJECT_0 {
            return Ok(true);
        }
        for HiddenWindow {
            hwnd,
            restore_transitions,
        } in hidden
        {
            let mut owner = 0;
            // SAFETY: the window might have gone away; only restore it if it
            // still belongs to the application being closed.
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut owner));
                if owner == pid {
                    if restore_transitions {
                        disable_transitions(hwnd, false);
                    }
                    let _ = ShowWindowAsync(hwnd, SW_SHOWNA);
                }
            }
        }
        Err("The previous application process did not close.")
    })();
    // SAFETY: the owned handle is no longer in use.
    unsafe {
        let _ = CloseHandle(handle);
    }
    result.map_err(str::to_owned)
}

/// Kills `root` and every descendant (children found through the Toolhelp
/// parent-pid chain), deepest first, without running taskkill.exe.
pub fn terminate_tree(root: u32) {
    let entries = snapshot_processes();
    let mut children: std::collections::HashMap<u32, Vec<u32>> = std::collections::HashMap::new();
    for e in &entries {
        children.entry(e.parent_pid).or_default().push(e.pid);
    }
    fn collect(
        pid: u32,
        map: &std::collections::HashMap<u32, Vec<u32>>,
        out: &mut Vec<u32>,
        depth: usize,
    ) {
        if depth > 12 {
            return;
        }
        if let Some(kids) = map.get(&pid) {
            for &k in kids {
                if k != pid {
                    collect(k, map, out, depth + 1);
                    out.push(k);
                }
            }
        }
    }
    let mut order = Vec::new();
    collect(root, &children, &mut order, 0);
    order.push(root);
    for pid in order {
        if pid == 0 {
            continue;
        }
        // SAFETY: OpenProcess requests terminate access only for our target
        // pid; if denied (protected process) it simply fails and is skipped.
        if let Ok(handle) = unsafe { OpenProcess(PROCESS_TERMINATE, false, pid) } {
            // SAFETY: handle is owned and has PROCESS_TERMINATE.
            unsafe {
                let _ = TerminateProcess(handle, 1);
                let _ = CloseHandle(handle);
            }
        }
    }
}

/// Convenience wrapper kept separate from `spawn` so the engine only depends
/// on the `platform::Platform` trait, not on this module directly.
pub fn spawn_tool(
    program: &str,
    args: &[String],
    log_path: &Path,
    cwd: &Path,
) -> Result<Box<dyn ProcessHandle>, String> {
    spawn(program, args, log_path, cwd)
}

/// Starts a user application (not a tunnel tool): no Job Object (the user owns
/// the app), handles not inherited, working directory = executable directory.
pub fn spawn_detached(
    program: &str,
    args: &[String],
    cwd: &Path,
) -> Result<Option<ProcessIdentity>, String> {
    let mut all = Vec::with_capacity(args.len() + 1);
    all.push(program.to_string());
    all.extend(args.iter().cloned());
    let mut cmdline: Vec<u16> = cmdline::join_args(&all).encode_utf16().collect();
    cmdline.push(0);
    let cwd_w = wide(&cwd.to_string_lossy());
    let si = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut pi = PROCESS_INFORMATION::default();
    // SAFETY: command line and cwd buffers are live and NUL-terminated for the
    // call; CreateProcessW only modifies the command-line buffer. The returned
    // process/thread handles are closed below.
    let created = unsafe {
        CreateProcessW(
            None,
            PWSTR(cmdline.as_mut_ptr()),
            None,
            None,
            false,
            Default::default(),
            None,
            PCWSTR(cwd_w.as_ptr()),
            &si,
            &mut pi,
        )
    };
    if let Err(e) = created {
        return Err(format!("{e}"));
    }
    let identity = process_creation_time(pi.hProcess).map(|created| ProcessIdentity {
        pid: pi.dwProcessId,
        created,
    });
    // SAFETY: handles were returned by CreateProcessW and are owned here.
    unsafe {
        let _ = CloseHandle(pi.hThread);
        let _ = CloseHandle(pi.hProcess);
    }
    Ok(identity)
}
