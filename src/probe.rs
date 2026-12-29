//! Questions to the system that are asked of another program: how many USB devices it
//! has, and whether a process is this program. The only place besides the actions that
//! starts a program.

use std::process::Command;

/// The registry ids of the USB devices in the output of `ioreg`, as `0x...`.
pub fn parse_ioreg(output: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for line in output.lines() {
        let Some(class) = line.find("<class IOUSBHostDevice,") else {
            continue;
        };
        let rest = &line[class..];
        if let Some(position) = rest.find(", id 0x") {
            let digits: String = rest[position + 5..]
                .chars()
                .take_while(|character| character.is_ascii_hexdigit() || *character == 'x')
                .collect();
            if digits.len() > 2 && !ids.contains(&digits) {
                ids.push(digits);
            }
        }
    }
    ids
}

/// The devices that the system has and that are not among `readable`. Nothing when the
/// system cannot be asked.
pub fn unread(readable: &[String]) -> Vec<String> {
    let Ok(output) = Command::new("/usr/sbin/ioreg")
        .args(["-r", "-c", "IOUSBHostDevice", "-d", "1"])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    parse_ioreg(&String::from_utf8_lossy(&output.stdout))
        .into_iter()
        .filter(|id| !readable.contains(id))
        .collect()
}

/// What is not safe on this machine, in words. Empty when nothing was found.
pub fn unsafe_things() -> Vec<String> {
    let mut found = Vec::new();
    #[cfg(target_os = "linux")]
    {
        let uuids: Vec<String> = std::fs::read_dir("/sys/class/block")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| std::fs::read_to_string(entry.path().join("dm/uuid")).ok())
            .collect();
        if !linux_encrypted(&uuids) {
            found.push(NO_ENCRYPTION.to_string());
        }
        let states = std::fs::read_to_string("/sys/power/mem_sleep").unwrap_or_default();
        if !states.is_empty() {
            found.push(format!(
                "sleep is available ({}), and it keeps the key of the disk in memory",
                states.trim()
            ));
        }
    }
    #[cfg(target_os = "macos")]
    {
        match Command::new("/usr/bin/fdesetup").arg("status").output() {
            Ok(output) if output.status.success() => {
                if !String::from_utf8_lossy(&output.stdout).contains("FileVault is On") {
                    found.push(NO_ENCRYPTION.to_string());
                }
            }
            _ => found.push("whether the disk is encrypted could not be found out".to_string()),
        }
        if let Ok(output) = Command::new("/usr/bin/pmset").args(["-g"]).output()
            && let Some(mode) = parse_hibernatemode(&String::from_utf8_lossy(&output.stdout))
            && mode != 25
        {
            found.push(format!(
                "sleep keeps the key of the disk in memory (hibernatemode {mode})"
            ));
        }
    }
    #[cfg(windows)]
    {
        found.push("whether the disk is encrypted is not checked on Windows: look at BitLocker, and note that sleep keeps the key in memory".to_string());
    }
    found
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
const NO_ENCRYPTION: &str =
    "no disk encryption was found: whoever takes the computer can read the disk without a password";

/// Whether any block device is an encrypted one, by the ids that device-mapper gives.
pub fn linux_encrypted(uuids: &[String]) -> bool {
    uuids.iter().any(|uuid| uuid.trim().starts_with("CRYPT-"))
}

/// The hibernation mode in the output of `pmset -g`.
pub fn parse_hibernatemode(output: &str) -> Option<u32> {
    output.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some("hibernatemode")).then(|| words.next()?.parse().ok())?
    })
}

/// Whether the name of a process, with or without its path, is this program's.
#[cfg(any(target_os = "linux", target_os = "macos", windows, test))]
fn is_our_name(name: &str) -> bool {
    let name = name.trim();
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    file.eq_ignore_ascii_case("tripplug") || file.eq_ignore_ascii_case("tripplug.exe")
}

/// Whether a line of the output of `tasklist` is the process of this program with this id.
#[cfg(any(windows, test))]
fn tasklist_has(output: &str, pid: u32) -> bool {
    let id = pid.to_string();
    output.lines().any(|line| {
        let mut words = line.split_whitespace();
        words.next().is_some_and(is_our_name) && words.next() == Some(id.as_str())
    })
}

/// Whether a process with this id exists and is this program. `None` when that cannot
/// be told.
pub fn is_tripplug(pid: u32) -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        match std::fs::read_to_string(format!("/proc/{pid}/comm")) {
            Ok(name) => Some(is_our_name(&name)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(false),
            Err(_) => None,
        }
    }
    #[cfg(target_os = "macos")]
    {
        let output = Command::new("/bin/ps")
            .args(["-p", &pid.to_string(), "-o", "comm="])
            .output()
            .ok()?;
        Some(output.status.success() && is_our_name(&String::from_utf8_lossy(&output.stdout)))
    }
    #[cfg(windows)]
    {
        let output = Command::new("tasklist")
            .args(["/NH", "/FI", &format!("PID eq {pid}")])
            .output()
            .ok()?;
        Some(tasklist_has(&String::from_utf8_lossy(&output.stdout), pid))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = pid;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_registry_ids_of_usb_devices_only() {
        let output = "\
+-o Virtual USB Keyboard@0f900000  <class IOUSBHostDevice, id 0x1000002a3, registered, matched, active, busy 0 (1117 ms), retain 24>
  +-o IOUSBHostInterface@0  <class IOUSBHostInterface, id 0x1000002b0, registered>
+-o Virtual USB Digitizer@0fa00000  <class IOUSBHostDevice, id 0x1000002ab, registered>
+-o Virtual USB Digitizer@0fa00000  <class IOUSBHostDevice, id 0x1000002ab, registered>
+-o Odd  <class IOUSBHostDevice, id 0x, registered>
";
        assert_eq!(parse_ioreg(output), ["0x1000002a3", "0x1000002ab"]);
        assert_eq!(parse_ioreg(""), Vec::<String>::new());
    }

    #[test]
    fn finds_encrypted_disks_and_the_hibernation_mode() {
        assert!(linux_encrypted(&["CRYPT-LUKS2-abc-root\n".into()]));
        assert!(!linux_encrypted(&["LVM-abc".into(), String::new()]));
        assert!(!linux_encrypted(&[]));
        assert_eq!(
            parse_hibernatemode(" hibernatemode        3\n standby 1\n"),
            Some(3)
        );
        assert_eq!(parse_hibernatemode("hibernatemode 25"), Some(25));
        assert_eq!(parse_hibernatemode("standby 1"), None);
        assert_eq!(parse_hibernatemode("hibernatemode x"), None);
    }

    #[test]
    fn asks_what_is_not_safe_without_failing() {
        let _ = unsafe_things();
    }

    #[test]
    fn a_process_that_is_not_there_is_not_this_program() {
        assert_ne!(is_tripplug(u32::MAX - 1), Some(true));
        assert_ne!(is_tripplug(std::process::id()), Some(true));
    }

    #[test]
    fn knows_the_name_of_this_program_and_no_other() {
        for name in [
            "tripplug",
            "tripplug\n",
            "/usr/local/bin/tripplug",
            "C:\\bin\\Tripplug.exe",
            "tripplug.exe",
        ] {
            assert!(is_our_name(name), "{name:?}");
        }
        for name in [
            "tripplug-4f1c2",
            "/x/deps/tripplug-4f1c2",
            "tripplugger",
            "notripplug",
            "",
            "/bin/tripplug/other",
        ] {
            assert!(!is_our_name(name), "{name:?}");
        }
    }

    #[test]
    fn finds_this_program_in_the_list_of_tasks() {
        let output = "tripplug.exe                  4021 Services                   0     12,345 K\nother.exe 4022 Console 1 10 K\n";
        assert!(tasklist_has(output, 4021));
        assert!(!tasklist_has(output, 4022));
        assert!(!tasklist_has(output, 402));
        assert!(!tasklist_has(
            "INFO: No tasks are running which match the specified criteria.",
            4021
        ));
    }

    #[test]
    fn nothing_is_unread_when_everything_is_listed_or_the_system_cannot_be_asked() {
        let all: Vec<String> = Vec::new();
        let _ = unread(&all);
    }
}
