use std::path::Path;

#[cfg(target_os = "windows")]
const FLAG_VERSION: &str = "configured-v5-rust-tls-local-subnet";

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(target_os = "windows")]
fn netsh_command() -> std::process::Command {
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new("netsh");
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(target_os = "windows")]
fn rule_name(port: u16) -> String {
    format!("POS System - SSL Port {port}")
}

/// Configures Windows Firewall to allow inbound LAN HTTPS only from `LocalSubnet`
/// on trusted (`private,domain`) network profiles. Graceful no-op on non-Windows.
pub fn configure_lan_firewall(config_dir: &Path, port: u16) -> Result<bool, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (config_dir, port);
        Ok(true)
    }

    #[cfg(target_os = "windows")]
    {
        let flag_path = config_dir.join("firewall-configured.flag");
        let expected = format!("{FLAG_VERSION}:{port}");
        if let Ok(existing) = std::fs::read_to_string(&flag_path) {
            if existing.trim() == expected {
                return Ok(true);
            }
        }

        let name = rule_name(port);
        let _ = netsh_command()
            .args([
                "advfirewall",
                "firewall",
                "delete",
                "rule",
                &format!("name={name}"),
            ])
            .status();

        let status = netsh_command()
            .args([
                "advfirewall",
                "firewall",
                "add",
                "rule",
                &format!("name={name}"),
                "dir=in",
                "action=allow",
                "protocol=TCP",
                &format!("localport={port}"),
                "remoteip=LocalSubnet",
                "enable=yes",
                "profile=private,domain",
                "edge=no",
            ])
            .status()
            .map_err(|err| format!("تعذر تنفيذ netsh: {err}"))?;

        if status.success() {
            let _ = std::fs::write(&flag_path, expected);
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

/// Removes the inbound LAN HTTPS rule from Windows Firewall. Graceful no-op on non-Windows.
pub fn remove_lan_firewall(config_dir: &Path, port: u16) -> Result<bool, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (config_dir, port);
        Ok(true)
    }

    #[cfg(target_os = "windows")]
    {
        let flag_path = config_dir.join("firewall-configured.flag");
        let name = rule_name(port);
        let status = netsh_command()
            .args([
                "advfirewall",
                "firewall",
                "delete",
                "rule",
                &format!("name={name}"),
            ])
            .status()
            .map_err(|err| format!("تعذر حذف قاعدة جدار الحماية: {err}"))?;

        let _ = std::fs::remove_file(&flag_path);
        Ok(status.success())
    }
}
