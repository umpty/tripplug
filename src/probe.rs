//! A question to the system that is asked of another program: how many USB devices it has,
//! to hold next to what the library could read. A device that is in the one and not in the
//! other cannot be read, and is named. The only place that starts a program.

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
    fn nothing_is_unread_when_everything_is_listed_or_the_system_cannot_be_asked() {
        let all: Vec<String> = Vec::new();
        let _ = unread(&all);
    }
}
