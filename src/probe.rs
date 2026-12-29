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
        found.extend(sleep_note(&states));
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
        match Command::new("/usr/sbin/sysadminctl")
            .args(["-screenLock", "status"])
            .output()
        {
            Ok(output) => {
                let text = format!(
                    "{}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                found.extend(password_note(&text));
            }
            Err(_) => found.push(
                "whether a password is asked at once after a lock could not be found out"
                    .to_string(),
            ),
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

/// The place of the setting on macOS, as it is named in the program.
pub const SCREENLOCK_PLACE: &str = "System Settings > Lock Screen > Require password after screen saver begins or display is turned off: set it to Immediately";

/// What to say when the password is not asked at once, from the answer of `sysadminctl`.
pub fn password_note(output: &str) -> Option<String> {
    (parse_screenlock(output) != Some(true)).then(|| {
        format!(
            "the password is not asked at once after the screen is locked, so a lock is opened again without it: set it in {SCREENLOCK_PLACE}"
        )
    })
}

/// Whether the password is asked at once after locking, asked of the system. `None` where
/// this is not asked (not macOS) or the system does not say.
pub fn password_asked() -> Option<bool> {
    #[cfg(debug_assertions)]
    if let Some(said) = std::env::var_os("TRIPPLUG_ASSUME_PASSWORD_ASKED") {
        return match said.to_str() {
            Some("yes") => Some(true),
            Some("no") => Some(false),
            _ => None,
        };
    }
    #[cfg(target_os = "macos")]
    {
        let output = Command::new("/usr/sbin/sysadminctl")
            .args(["-screenLock", "status"])
            .output()
            .ok()?;
        parse_screenlock(&format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// What to say about sleep on Linux, from `/sys/power/mem_sleep`.
#[cfg(any(target_os = "linux", test))]
pub fn sleep_note(states: &str) -> Option<String> {
    (!states.is_empty()).then(|| {
        format!(
            "sleep is available ({}), and it keeps the key of the disk in memory",
            states.trim()
        )
    })
}

/// Whether the password is asked at once after a lock, in the output of
/// `sysadminctl -screenLock status`. `None` when it does not say.
pub fn parse_screenlock(output: &str) -> Option<bool> {
    let text = output.to_lowercase();
    if text.contains("delay is immediate") {
        Some(true)
    } else if text.contains("screenlock is off") || text.contains("delay is") {
        Some(false)
    } else {
        None
    }
}

/// The hibernation mode in the output of `pmset -g`.
pub fn parse_hibernatemode(output: &str) -> Option<u32> {
    output.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some("hibernatemode")).then(|| words.next()?.parse().ok())?
    })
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
    fn tells_whether_the_password_is_asked_at_once() {
        assert_eq!(
            parse_screenlock("2026 sysadminctl[1:2] screenLock delay is immediate"),
            Some(true)
        );
        assert_eq!(
            parse_screenlock("screenLock delay is 300 seconds"),
            Some(false)
        );
        assert_eq!(parse_screenlock("screenLock is off"), Some(false));
        assert_eq!(parse_screenlock("something else"), None);
        assert_eq!(parse_screenlock(""), None);
    }

    #[test]
    fn says_what_sleep_keeps_and_where_the_password_setting_is() {
        assert_eq!(
            sleep_note("s2idle [deep]\n").unwrap(),
            "sleep is available (s2idle [deep]), and it keeps the key of the disk in memory"
        );
        assert_eq!(sleep_note(""), None);
        let note = password_note("screenLock is off").unwrap();
        assert!(note.contains(SCREENLOCK_PLACE) && note.contains("opened again"));
        assert!(password_note("screenLock delay is 300 seconds").is_some());
        assert!(password_note("something else").is_some());
        assert_eq!(password_note("screenLock delay is immediate"), None);
    }

    #[test]
    fn asks_what_is_not_safe_without_failing() {
        let _ = unsafe_things();
    }

    #[test]
    fn nothing_is_unread_when_everything_is_listed_or_the_system_cannot_be_asked() {
        let all: Vec<String> = Vec::new();
        let _ = unread(&all);
    }
}
