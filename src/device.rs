//! Devices, and how they are told apart.

use std::fmt::{self, Display, Write as _};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// The longest text a device or a device argument may carry.
pub const MAX_TEXT: usize = 255;

/// What tells one device from another: vendor, product and serial number.
///
/// Two devices with the same identity cannot be told apart, and a device can
/// be built to carry the identity of another one.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Identity {
    pub vendor: u16,
    pub product: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
}

impl Identity {
    pub fn new(vendor: u16, product: u16, serial: Option<&str>) -> Self {
        Self {
            vendor,
            product,
            serial: serial.filter(|serial| !serial.is_empty()).map(clip),
        }
    }

    /// Whether a device with `other` is the one that this names. A name without a
    /// serial number covers every serial number of that vendor and product.
    pub fn covers(&self, other: &Identity) -> bool {
        self.vendor == other.vendor
            && self.product == other.product
            && (self.serial.is_none() || self.serial == other.serial)
    }

    /// The vendor, product and serial number as `046d:c077#serial`, exact.
    pub fn spec(&self) -> String {
        self.serial.as_ref().map_or_else(
            || self.model(),
            |serial| format!("{}#{serial}", self.model()),
        )
    }

    /// The vendor and product as in `046d:c077`, without the serial number.
    pub fn model(&self) -> String {
        format!("{:04x}:{:04x}", self.vendor, self.product)
    }
}

/// Shown with the serial number after a `#`, written out safely.
impl Display for Identity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:04x}:{:04x}", self.vendor, self.product)?;
        if let Some(serial) = &self.serial {
            write!(formatter, "#{}", escape(serial))?;
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct IdentityError(String);

impl FromStr for Identity {
    type Err = IdentityError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let wrong = || {
            IdentityError(format!(
                "{} is not a device: write the vendor and the product in hexadecimal as 046d:c077, and a serial number after a #",
                escape(&text.chars().take(40).collect::<String>())
            ))
        };
        let (model, serial) = match text.split_once('#') {
            Some((model, serial)) => (model, Some(serial)),
            None => (text, None),
        };
        let (vendor, product) = model.split_once(':').ok_or_else(wrong)?;
        let number = |digits: &str| {
            if (1..=4).contains(&digits.len())
                && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                u16::from_str_radix(digits, 16).map_err(|_| wrong())
            } else {
                Err(wrong())
            }
        };
        let serial = match serial {
            Some("") => return Err(wrong()),
            Some(serial)
                if serial.chars().count() > MAX_TEXT || serial.chars().any(char::is_control) =>
            {
                return Err(wrong());
            }
            serial => serial,
        };
        Ok(Self::new(number(vendor)?, number(product)?, serial))
    }
}

/// One plugged in device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// Tells devices that are plugged in at the same time apart. It is reused.
    pub slot: String,
    /// Where it is plugged in, for people to read.
    pub place: String,
    pub identity: Identity,
    pub manufacturer: Option<String>,
    pub name: Option<String>,
    /// The USB class of the device, or of its first interface.
    pub class: u8,
}

impl Device {
    /// The names the device gives itself, written out safely.
    pub fn label(&self) -> String {
        let parts: Vec<&str> = [&self.manufacturer, &self.name]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        escape(&parts.join(" "))
    }

    pub fn kind(&self) -> &'static str {
        match self.class {
            0x01 => "audio",
            0x03 => "keyboard or mouse",
            0x06 => "camera",
            0x07 => "printer",
            0x08 => "storage",
            0x09 => "hub",
            0x0b => "card reader",
            0x0e => "video",
            0xe0 => "wireless",
            0xff => "vendor",
            _ => "other",
        }
    }
}

/// Cuts a text at the longest a device may carry, on a character.
pub fn clip(text: impl AsRef<str>) -> String {
    text.as_ref().chars().take(MAX_TEXT).collect()
}

/// Writes control characters, characters that change the direction of text and
/// other invisible ones as `\u{..}`, so a name cannot hide or rewrite a line.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        if character == '\\' {
            out.push_str("\\\\");
        } else if character.is_control() || is_invisible(character) {
            let _ = write!(out, "\\u{{{:x}}}", u32::from(character));
        } else {
            out.push(character);
        }
    }
    out
}

fn is_invisible(character: char) -> bool {
    matches!(character,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
        | '\u{3164}' | '\u{feff}' | '\u{fe00}'..='\u{fe0f}' | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}'
        | '\u{e0000}'..='\u{e0fff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(text: &str) -> Identity {
        text.parse().unwrap()
    }

    #[test]
    fn parses_a_model_with_and_without_a_serial_number() {
        assert_eq!(identity("046d:c077"), Identity::new(0x046d, 0xc077, None));
        assert_eq!(
            identity("46D:C#a b"),
            Identity::new(0x46d, 0xc, Some("a b"))
        );
    }

    #[test]
    fn rejects_what_is_not_a_device() {
        for text in [
            "",
            ":",
            "046d",
            "046d:",
            ":c077",
            "046d:c0777",
            "0x46d:c077",
            "zz:c077",
            "046d:c077#",
            "046d:c077#a\nb",
            "046d:c077 ",
            "+46d:c077",
            "046d:c077:1",
        ] {
            assert!(text.parse::<Identity>().is_err(), "{text:?}");
        }
        let long = format!("046d:c077#{}", "a".repeat(MAX_TEXT + 1));
        assert!(long.parse::<Identity>().is_err());
        let longest = format!("046d:c077#{}", "a".repeat(MAX_TEXT));
        assert!(longest.parse::<Identity>().is_ok());
    }

    #[test]
    fn the_error_does_not_repeat_hidden_characters() {
        let error = "\u{1b}[2J\u{202e}x"
            .parse::<Identity>()
            .unwrap_err()
            .to_string();
        assert!(
            !error.contains('\u{1b}') && !error.contains('\u{202e}'),
            "{error}"
        );
    }

    #[test]
    fn an_empty_serial_number_is_no_serial_number() {
        assert_eq!(Identity::new(1, 2, Some("")), Identity::new(1, 2, None));
    }

    #[test]
    fn a_name_without_serial_covers_every_serial() {
        let model = identity("1:2");
        assert!(model.covers(&identity("1:2")));
        assert!(model.covers(&identity("1:2#x")));
        assert!(!model.covers(&identity("1:3#x")));
        assert!(!identity("1:2#y").covers(&identity("1:2#x")));
        assert!(!identity("1:2#y").covers(&identity("1:2")));
        assert!(identity("1:2#x").covers(&identity("1:2#x")));
    }

    #[test]
    fn shows_the_serial_number_written_out() {
        assert_eq!(identity("46d:c077#x").to_string(), "046d:c077#x");
        let weird = Identity::new(1, 2, Some("a\nb\u{202e}\\"));
        assert_eq!(weird.to_string(), "0001:0002#a\\u{a}b\\u{202e}\\\\");
    }

    #[test]
    fn escapes_control_and_invisible_characters_only() {
        assert_eq!(
            escape("\u{e9}t\u{e9} \u{1f600} \u{65e5}"),
            "\u{e9}t\u{e9} \u{1f600} \u{65e5}"
        );
        for hidden in [
            '\n',
            '\u{1b}',
            '\u{7f}',
            '\u{85}',
            '\u{200b}',
            '\u{202e}',
            '\u{2066}',
            '\u{feff}',
            '\u{e0041}',
        ] {
            let escaped = escape(&hidden.to_string());
            assert!(
                escaped.starts_with("\\u{") && escaped.is_ascii(),
                "{hidden:?}"
            );
        }
    }

    #[test]
    fn labels_join_the_names_the_device_gives() {
        let mut device = Device {
            slot: String::new(),
            place: String::new(),
            identity: identity("1:2"),
            manufacturer: Some("Acme".into()),
            name: Some("Mouse\n".into()),
            class: 3,
        };
        assert_eq!(device.label(), "Acme Mouse\\u{a}");
        device.manufacturer = None;
        device.name = None;
        assert_eq!(device.label(), "");
    }

    #[test]
    fn names_the_kind_of_device() {
        let kind = |class| {
            Device {
                slot: String::new(),
                place: String::new(),
                identity: identity("1:2"),
                manufacturer: None,
                name: None,
                class,
            }
            .kind()
        };
        assert_eq!(kind(9), "hub");
        assert_eq!(kind(8), "storage");
        assert_eq!(kind(3), "keyboard or mouse");
        assert_eq!(kind(0x42), "other");
    }

    #[test]
    fn clips_on_a_character() {
        let long = "\u{e9}".repeat(MAX_TEXT + 10);
        assert_eq!(clip(&long).chars().count(), MAX_TEXT);
    }
}
