use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, SetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, UNICODE_STRING,
    WIN32_ERROR,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    KEY_READ, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOWNORMAL,
};

#[link(name = "ntdll")]
extern "system" {
    fn NtQueryInformationProcess(
        ProcessHandle: HANDLE,
        ProcessInformationClass: u32,
        ProcessInformation: *mut c_void,
        ProcessInformationLength: u32,
        ReturnLength: *mut u32,
    ) -> i32;
}

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

static SINGLE_INSTANCE: OnceLock<Mutex<Option<isize>>> = OnceLock::new();

pub fn create_named_mutex(name: &str) -> (Option<HANDLE>, bool) {
    let name_w = to_wide(name);
    unsafe {
        SetLastError(WIN32_ERROR(0));
        let Ok(h) = CreateMutexW(None, false, PCWSTR(name_w.as_ptr())) else {
            return (None, true);
        };
        let err = GetLastError();
        (Some(h), err != ERROR_ALREADY_EXISTS)
    }
}

pub fn acquire_single_instance() -> bool {
    let (handle_opt, is_first) = create_named_mutex("Local\\lcu-auto-accept-single");
    if let Some(h) = handle_opt {
        if is_first {
            let slot = SINGLE_INSTANCE.get_or_init(|| Mutex::new(None));
            if let Ok(mut g) = slot.lock() {
                *g = Some(h.0 as isize);
            }
        } else {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
    }
    is_first
}

pub fn release_single_instance() {
    if let Some(slot) = SINGLE_INSTANCE.get() {
        if let Ok(mut g) = slot.lock() {
            if let Some(raw) = g.take() {
                unsafe {
                    let _ = CloseHandle(HANDLE(raw as *mut c_void));
                }
            }
        }
    }
}

pub fn virtual_screen() -> (i32, i32, i32, i32) {
    unsafe {
        let mut x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let mut y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let mut w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let mut h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if w <= 0 || h <= 0 {
            x = 0;
            y = 0;
            w = GetSystemMetrics(SM_CXSCREEN);
            h = GetSystemMetrics(SM_CYSCREEN);
        }
        (x, y, w, h)
    }
}

pub fn open_url(url: &str) -> bool {
    let op = to_wide("open");
    let target = to_wide(url);
    unsafe {
        let res = ShellExecuteW(
            HWND::default(),
            PCWSTR(op.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        (res.0 as isize) > 32
    }
}

pub fn find_processes(targets: &[&str]) -> Vec<(String, u32)> {
    let mut found = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return found;
        };
        if snap.is_invalid() {
            return found;
        }
        let mut pe = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut pe).is_ok() {
            loop {
                let len = pe
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(pe.szExeFile.len());
                let name = String::from_utf16_lossy(&pe.szExeFile[..len]).to_ascii_lowercase();
                if targets.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
                    found.push((name, pe.th32ProcessID));
                }
                if Process32NextW(snap, &mut pe).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    found
}

pub fn get_process_cmdline(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        if h.is_invalid() {
            return None;
        }
        // 用 u64 数组保证 8 字节对齐，避免将 u8 缓冲强转为 &UNICODE_STRING 触发未对齐 UB
        let mut buf_u64 = vec![0u64; 8192]; // 64 KB
        let byte_len = (buf_u64.len() * std::mem::size_of::<u64>()) as u32;
        let mut ret_len = 0u32;
        let status = NtQueryInformationProcess(
            h,
            60, // ProcessCommandLineInformation
            buf_u64.as_mut_ptr() as *mut c_void,
            byte_len,
            &mut ret_len,
        );
        let res = if status == 0 && (ret_len as usize) >= std::mem::size_of::<UNICODE_STRING>() {
            let us = std::ptr::read_unaligned(buf_u64.as_ptr() as *const UNICODE_STRING);
            let char_count = (us.Length as usize) / 2;
            let buf_start = buf_u64.as_ptr() as usize;
            let buf_end = buf_start + (ret_len as usize).min(byte_len as usize);
            let str_ptr = us.Buffer.0 as usize;
            let str_bytes = char_count.saturating_mul(2);
            if !us.Buffer.is_null()
                && char_count > 0
                && str_ptr >= buf_start
                && str_ptr.saturating_add(str_bytes) <= buf_end
            {
                let mut utf16 = Vec::with_capacity(char_count);
                let raw_u16 = us.Buffer.0;
                for i in 0..char_count {
                    utf16.push(std::ptr::read_unaligned(raw_u16.add(i)));
                }
                Some(String::from_utf16_lossy(&utf16))
            } else {
                None
            }
        } else {
            None
        };
        let _ = CloseHandle(h);
        res
    }
}

pub fn get_process_path(pid: u32) -> Option<PathBuf> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        if h.is_invalid() {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            h,
            PROCESS_NAME_FORMAT(0),
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(h);
        if ok && size > 0 {
            Some(PathBuf::from(String::from_utf16_lossy(&buf[..size as usize])))
        } else {
            None
        }
    }
}

pub fn reg_lol_install_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let entries: &[(HKEY, &str)] = &[
        (HKEY_CURRENT_USER, r"Software\Tencent\LOL"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Tencent\LOL"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Tencent\LOL"),
    ];
    let val_name = to_wide("InstallPath");

    for &(hive, subkey) in entries {
        let sub_w = to_wide(subkey);
        unsafe {
            let mut hkey = HKEY::default();
            if RegOpenKeyExW(hive, PCWSTR(sub_w.as_ptr()), 0, KEY_READ, &mut hkey).is_ok() {
                let mut buf = vec![0u8; 2048];
                let mut cb = buf.len() as u32;
                let mut vtype = REG_VALUE_TYPE::default();
                if RegQueryValueExW(
                    hkey,
                    PCWSTR(val_name.as_ptr()),
                    None,
                    Some(&mut vtype),
                    Some(buf.as_mut_ptr()),
                    Some(&mut cb),
                )
                .is_ok()
                    && (vtype == REG_SZ || vtype == REG_EXPAND_SZ)
                    && cb >= 2
                {
                    let words =
                        std::slice::from_raw_parts(buf.as_ptr() as *const u16, (cb as usize) / 2);
                    let end = words.iter().position(|&c| c == 0).unwrap_or(words.len());
                    let s = String::from_utf16_lossy(&words[..end]);
                    let p = PathBuf::from(s);
                    if p.is_dir() {
                        out.push(p);
                    }
                }
                let _ = RegCloseKey(hkey);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_single_instance_mutex_exclusivity() {
        let name = format!("Local\\lcu-auto-accept-test-{}", std::process::id());
        let (h1, first1) = create_named_mutex(&name);
        assert!(first1);
        let (h2, first2) = create_named_mutex(&name);
        assert!(!first2);

        unsafe {
            if let Some(h) = h2 {
                let _ = CloseHandle(h);
            }
            if let Some(h) = h1 {
                let _ = CloseHandle(h);
            }
        }
        let (h3, first3) = create_named_mutex(&name);
        assert!(first3, "关闭全部句柄后应能重新获取互斥锁");
        unsafe {
            if let Some(h) = h3 {
                let _ = CloseHandle(h);
            }
        }
    }
}
