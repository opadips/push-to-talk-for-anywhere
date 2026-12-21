//! "Start automatically at login", per platform.
//!
//! Linux and macOS keep using the autostart plugin (a desktop entry and a
//! LaunchAgent). Windows needs a little more: the tray app restarts itself
//! elevated so the input hook can see keys over elevated windows, and a
//! plain `Run` registry entry would show a UAC prompt at every logon. A Task
//! Scheduler logon task registered with `/RL HIGHEST` starts the app with
//! the user's full token and without a prompt.

use tracing::{info, warn};

#[cfg(windows)]
const TASK_NAME: &str = "PushToTalkForAnywhere";

/// Install or remove the logon entry so it matches `enabled`. Logs, never
/// fails the caller: a broken autostart must not stop the app from running.
pub fn sync(app: &tauri::AppHandle, enabled: bool) {
    #[cfg(not(windows))]
    {
        use tauri_plugin_autostart::ManagerExt;
        let outcome = {
            let autolaunch = app.autolaunch();
            if enabled {
                autolaunch.enable()
            } else {
                autolaunch.disable()
            }
        };
        match outcome {
            Ok(()) => info!("start at login is {}", if enabled { "on" } else { "off" }),
            Err(error) => warn!("cannot update start at login: {error}"),
        }
    }

    #[cfg(windows)]
    {
        use tauri_plugin_autostart::ManagerExt;

        // Versions before this one used a per-user Run value. Remove it:
        // that entry would start the new executable at logon and Windows
        // would answer with a UAC prompt every time. The task below replaces
        // it. (Not fatal when it was never there.)
        if let Err(error) = app.autolaunch().disable() {
            tracing::debug!("could not remove the old Run-key autostart entry: {error}");
        }

        let outcome = if enabled {
            enable_logon_task()
        } else {
            remove_logon_task()
        };
        match outcome {
            Ok(()) => info!(
                "start at login is {} (logon task '{TASK_NAME}')",
                if enabled { "on" } else { "off" }
            ),
            Err(error) => warn!("cannot update start at login: {error}"),
        }
    }
}

#[cfg(windows)]
fn enable_logon_task() -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    let exe = std::env::current_exe()
        .map_err(|error| format!("cannot find this executable to register it: {error}"))?;
    let run = format!("\"{}\"", exe.display());
    let output = Command::new("schtasks")
        .args([
            "/Create", "/TN", TASK_NAME, "/TR", &run, "/SC", "ONLOGON", "/RL", "HIGHEST", "/F",
        ])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW: no console flash
        .output()
        .map_err(|error| format!("cannot run schtasks: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(schtasks_error(&output))
    }
}

#[cfg(windows)]
fn remove_logon_task() -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    // `schtasks /Delete` fails with the same non-zero exit code whether the
    // task is missing or the delete itself failed. Query first: nothing to
    // delete is success (the setting may simply never have been enabled).
    let exists = Command::new("schtasks")
        .args(["/Query", "/TN", TASK_NAME])
        .creation_flags(0x0800_0000)
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false);
    if !exists {
        return Ok(());
    }
    let output = Command::new("schtasks")
        .args(["/Delete", "/TN", TASK_NAME, "/F"])
        .creation_flags(0x0800_0000)
        .output()
        .map_err(|error| format!("cannot run schtasks: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(schtasks_error(&output))
    }
}

#[cfg(windows)]
fn schtasks_error(output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let text = if stderr.trim().is_empty() {
        stdout.trim()
    } else {
        stderr.trim()
    };
    if text.is_empty() {
        format!("schtasks exited with {}", output.status)
    } else {
        format!("schtasks failed ({}): {text}", output.status)
    }
}
