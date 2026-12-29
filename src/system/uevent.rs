//! Reads the notices that the kernel sends about devices. Those of udev are not read: they
//! come later, after its rules ran, and the kernel's own say the same sooner.

use crate::monitor::Notice;

/// The group of the kernel's own notices.
pub(super) const KERNEL_GROUP: u32 = 1;

/// A notice about a USB device, from the bytes of a message and the group it came by.
/// A message from another group, or about anything but a USB device, gives none.
pub(super) fn parse(bytes: &[u8], group: u32) -> Option<Notice> {
    if group != KERNEL_GROUP {
        return None;
    }
    let properties = kernel_properties(bytes)?;
    let mut action = None;
    let mut path = None;
    let mut product = None;
    for (key, value) in split(properties) {
        match key {
            "SUBSYSTEM" if value != "usb" => return None,
            "DEVTYPE" if value != "usb_device" => return None,
            "ACTION" => action = Some(value),
            "DEVPATH" => path = Some(value),
            "PRODUCT" => product = Some(value),
            _ => {}
        }
    }
    let slot = path?.rsplit('/').next().filter(|slot| !slot.is_empty())?;
    let mut numbers = product.unwrap_or_default().split('/');
    let mut hex = || {
        numbers
            .next()
            .and_then(|digits| u16::from_str_radix(digits, 16).ok())
    };
    let (vendor, product) = (hex(), hex());
    Some(Notice {
        added: action? == "add",
        slot: Some(slot.to_string()),
        vendor,
        product,
    })
}

/// `add@/devices/...` and then `KEY=value` pairs, each ended by a zero byte.
fn kernel_properties(bytes: &[u8]) -> Option<&[u8]> {
    let end = bytes.iter().position(|byte| *byte == 0)?;
    bytes[..end].contains(&b'@').then(|| &bytes[end + 1..])
}

fn split(properties: &[u8]) -> impl Iterator<Item = (&str, &str)> {
    properties
        .split(|byte| *byte == 0)
        .filter_map(|pair| std::str::from_utf8(pair).ok()?.split_once('='))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::system) fn kernel_message(properties: &[&str]) -> Vec<u8> {
        let mut message = b"add@/devices/x\0".to_vec();
        for pair in properties {
            message.extend_from_slice(pair.as_bytes());
            message.push(0);
        }
        message
    }

    const ADD: [&str; 5] = [
        "ACTION=add",
        "DEVPATH=/devices/pci0000:00/0000:00:14.0/usb1/1-2/1-2.3",
        "SUBSYSTEM=usb",
        "DEVTYPE=usb_device",
        "PRODUCT=46d/c077/100",
    ];

    #[test]
    fn reads_what_the_kernel_says_about_a_device() {
        let notice = parse(&kernel_message(&ADD), KERNEL_GROUP).unwrap();
        assert!(notice.added);
        assert_eq!(notice.slot.as_deref(), Some("1-2.3"));
        assert_eq!((notice.vendor, notice.product), (Some(0x46d), Some(0xc077)));
    }

    #[test]
    fn a_removal_is_not_an_addition_and_a_missing_product_is_allowed() {
        let message = kernel_message(&[
            "ACTION=remove",
            "DEVPATH=/devices/usb1/1-1",
            "SUBSYSTEM=usb",
            "DEVTYPE=usb_device",
        ]);
        let notice = parse(&message, KERNEL_GROUP).unwrap();
        assert!(!notice.added);
        assert_eq!((notice.vendor, notice.product), (None, None));
    }

    #[test]
    fn root_hubs_are_notices_too_and_the_list_decides_what_they_are() {
        let message = kernel_message(&[
            "ACTION=add",
            "DEVPATH=/devices/pci0/usb5",
            "SUBSYSTEM=usb",
            "DEVTYPE=usb_device",
        ]);
        assert_eq!(
            parse(&message, KERNEL_GROUP).unwrap().slot.as_deref(),
            Some("usb5")
        );
    }

    #[test]
    fn other_subsystems_and_interfaces_give_nothing() {
        for properties in [
            [
                "ACTION=add",
                "DEVPATH=/devices/x/1-1:1.0",
                "SUBSYSTEM=usb",
                "DEVTYPE=usb_interface",
            ],
            [
                "ACTION=add",
                "DEVPATH=/devices/x/y",
                "SUBSYSTEM=block",
                "DEVTYPE=disk",
            ],
        ] {
            assert_eq!(parse(&kernel_message(&properties), KERNEL_GROUP), None);
        }
    }

    #[test]
    fn a_message_from_the_wrong_group_or_in_the_wrong_form_gives_nothing() {
        assert_eq!(parse(&kernel_message(&ADD), 2), None);
        assert_eq!(parse(&kernel_message(&ADD), 0), None);
        assert_eq!(parse(&kernel_message(&ADD), 4), None);
    }

    #[test]
    fn damaged_messages_give_nothing() {
        for message in [vec![], vec![0; 10], b"add@/x".to_vec(), b"@\0".to_vec()] {
            assert_eq!(parse(&message, KERNEL_GROUP), None);
        }
        assert_eq!(parse(b"nonsense", KERNEL_GROUP), None);
        assert_eq!(parse(&[], KERNEL_GROUP), None);
        let no_action = kernel_message(&[
            "DEVPATH=/devices/x/1-1",
            "SUBSYSTEM=usb",
            "DEVTYPE=usb_device",
        ]);
        assert_eq!(parse(&no_action, KERNEL_GROUP), None);
        let no_path = kernel_message(&["ACTION=add", "SUBSYSTEM=usb", "DEVTYPE=usb_device"]);
        assert_eq!(parse(&no_path, KERNEL_GROUP), None);
        let bad_utf8 = [
            &b"add@/x\0ACTION=add\0DEVPATH=/d/1-1\0SUBSYSTEM=usb\0DEVTYPE=usb_device\0"[..],
            b"\xff\xfe=\xff\0",
        ]
        .concat();
        assert!(parse(&bad_utf8, KERNEL_GROUP).is_some());
        let trailing_slash = kernel_message(&[
            "ACTION=add",
            "DEVPATH=/devices/x/",
            "SUBSYSTEM=usb",
            "DEVTYPE=usb_device",
        ]);
        assert_eq!(parse(&trailing_slash, KERNEL_GROUP), None);
    }
}
