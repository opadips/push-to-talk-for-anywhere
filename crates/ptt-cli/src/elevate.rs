//! Running the Windows input hook elevated.
//!
//! Windows' User Interface Privilege Isolation (UIPI) keeps a normal-process
//! `WH_KEYBOARD_LL` / `WH_MOUSE_LL` hook from seeing input while an elevated
//! (administrator) window has focus. The hook simply goes silent, so the
//! push-to-talk key/button "stops working" whenever Task Manager, an
//! administrator terminal or any other elevated app is in front. A low-level
//! hook installed by an elevated process is not filtered that way, so the
//! tray app and the interactive `ptt ptt` session restart themselves with
//! the `runas` verb (the usual UAC prompt) before installing the hook.
//!
//! Launching through the logon scheduled task (`/RL HIGHEST`, see
//! `src-tauri/src/autostart.rs`) starts the tray app elevated without a
//! prompt. When elevation is declined the caller keeps running without it —
//! push-to-talk still works for ordinary windows, just not over elevated
//! ones.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// What [`ensure_elevated`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Elevation {
    /// This process already holds an elevated token.
    AlreadyElevated,
    /// A fresh elevated copy of the executable was started; this process
    /// should exit now.
    Relaunched,
    /// Elevation was not possible (the UAC prompt was declined, the token
    /// could not be read, …). The caller should carry on non-elevated.
    Unavailable(String),
}

/// Read the token of this process and tell whether it is elevated.
pub fn is_elevated() -> Result<bool, String> {
    // SAFETY: every pointer is to a local that outlives the call and the
    // token handle is closed before returning.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|error| format!("cannot open this process's token: {error}"))?;
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0u32;
        let read = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut TOKEN_ELEVATION as *mut core::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        );
        let _ = CloseHandle(token);
        read.map_err(|error| format!("cannot read this process's elevation: {error}"))?;
        Ok(elevation.TokenIsElevated != 0)
    }
}

/// Check for elevation and, when missing, start an elevated copy (UAC) with
/// the same arguments. `Relaunched` means the caller must return at once:
/// the new copy does the work.
pub fn ensure_elevated() -> Elevation {
    match is_elevated() {
        Ok(true) => Elevation::AlreadyElevated,
        Ok(false) => match relaunch_elevated() {
            Ok(()) => Elevation::Relaunched,
            Err(error) => Elevation::Unavailable(error),
        },
        Err(error) => Elevation::Unavailable(error),
    }
}

/// Start this executable again with the `runas` verb (shows the UAC prompt).
fn relaunch_elevated() -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|error| format!("cannot find this executable to restart it: {error}"))?;
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let parameters = build_command_line(&arguments);
    let exe = wide(exe.as_os_str());
    let parameters = wide(OsStr::new(&parameters));
    let directory = std::env::current_dir()
        .ok()
        .map(|dir| wide(dir.as_os_str()));

    // SAFETY: all strings are NUL-terminated and outlive the call.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            PCWSTR(exe.as_ptr()),
            PCWSTR(parameters.as_ptr()),
            directory
                .as_ref()
                .map_or(PCWSTR::null(), |dir| PCWSTR(dir.as_ptr())),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW documents a return value above 32 as success; 1223 is
    // the user declining the UAC prompt.
    if result.0 as isize > 32 {
        Ok(())
    } else {
        Err(format!(
            "Windows did not start the elevated copy (ShellExecuteW returned {})",
            result.0 as isize
        ))
    }
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// Build the argument tail of the elevated copy's command line.
fn build_command_line(arguments: &[String]) -> String {
    arguments
        .iter()
        .map(|argument| quote_argument(argument))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Quote one argument for the `CommandLineToArgvW` / MSVC startup parser:
/// a backslash escapes the following quote, and backslashes before a quote
/// (including the closing one) have to be doubled.
fn quote_argument(argument: &str) -> String {
    if !argument.is_empty()
        && !argument
            .chars()
            .any(|c| matches!(c, ' ' | '\t' | '\n' | '\x0b' | '"'))
    {
        return argument.to_string();
    }
    let mut quoted = String::from("\"");
    let mut backslashes = 0usize;
    for c in argument.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                quoted.push_str(&"\\".repeat(backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                quoted.push_str(&"\\".repeat(backslashes));
                backslashes = 0;
                quoted.push(c);
            }
        }
    }
    quoted.push_str(&"\\".repeat(backslashes * 2));
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::{build_command_line, quote_argument};

    #[test]
    fn ordinary_arguments_travel_unchanged() {
        assert_eq!(quote_argument("--key"), "--key");
        assert_eq!(quote_argument("0x14"), "0x14");
        assert_eq!(quote_argument("C:\\tools\\ptt.exe"), "C:\\tools\\ptt.exe");
    }

    #[test]
    fn spaces_are_kept_inside_quotes() {
        assert_eq!(
            quote_argument("C:\\Program Files\\ptt"),
            "\"C:\\Program Files\\ptt\""
        );
        assert_eq!(quote_argument(""), "\"\"");
    }

    #[test]
    fn quotes_and_trailing_backslashes_follow_the_msvc_rules() {
        assert_eq!(quote_argument("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert_eq!(
            quote_argument("C:\\dir with space\\"),
            "\"C:\\dir with space\\\\\""
        );
        assert_eq!(
            build_command_line(&["ptt".into(), "--device".into(), "My Mic".into()]),
            "ptt --device \"My Mic\""
        );
    }
}
