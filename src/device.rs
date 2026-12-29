//! Devices, and how they are told apart.

use std::fmt::{self, Display, Write as _};
use std::str::FromStr;

/// The longest text a device or a device argument may carry.
pub const MAX_TEXT: usize = 255;

/// What tells one device from another: vendor, product and serial number.
///
/// Two devices with the same identity cannot be told apart, and a device can
/// be built to carry the identity of another one.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Identity {
    pub vendor: u16,
    pub product: u16,
    pub serial: Option<String>,
}

/// Why a vendor, product and serial number are not an identity.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct IdentityError(String);

impl Identity {
    /// A device that states an empty serial number states none. Longer texts are cut.
    pub fn new(vendor: u16, product: u16, serial: Option<&str>) -> Self {
        Self {
            vendor,
            product,
            serial: serial.filter(|serial| !serial.is_empty()).map(clip),
        }
    }

    /// The same checks for what a file says as for what a device says.
    pub fn checked(
        vendor: u16,
        product: u16,
        serial: Option<String>,
    ) -> Result<Self, IdentityError> {
        match serial {
            Some(serial) if serial.is_empty() => Err(IdentityError(
                "a serial number is empty: leave it out when the device has none".into(),
            )),
            Some(serial) if serial.chars().count() > MAX_TEXT => Err(IdentityError(format!(
                "a serial number is longer than {MAX_TEXT} characters"
            ))),
            serial => Ok(Self {
                vendor,
                product,
                serial,
            }),
        }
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

    /// The same vendor, product and serial number.
    pub fn is(&self, other: &Identity) -> bool {
        self == other
    }
}

/// Shown with the serial number after a `#`, in the form that `FromStr` reads back.
impl Display for Identity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:04x}:{:04x}", self.vendor, self.product)?;
        if let Some(serial) = &self.serial {
            write!(formatter, "#{}", escape_word(serial))?;
        }
        Ok(())
    }
}

impl FromStr for Identity {
    type Err = IdentityError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let wrong = || {
            IdentityError(format!(
                "{} is not a device: write the vendor and the product in hexadecimal as 046d:c077, and a serial number after a #, as list shows it",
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
            None => None,
            Some("") => return Err(wrong()),
            Some(written) => Some(unescape(written).ok_or_else(wrong)?),
        };
        Self::checked(number(vendor)?, number(product)?, serial).map_err(|_| wrong())
    }
}

/// What a device is for, by the class that it or its first functions state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// The root hub of a controller: the computer's own.
    Controller,
    Hub,
    Device,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Self::Controller => "controller",
            Self::Hub => "hub",
            Self::Device => "device",
        }
    }
}

/// One plugged in device, read completely.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// Tells devices that are plugged in at the same time apart. It is reused.
    pub slot: String,
    /// Where it is plugged in, for people to read.
    pub place: String,
    pub identity: Identity,
    pub manufacturer: Option<String>,
    pub name: Option<String>,
    /// The USB classes of the device and of all its functions, sorted, each once.
    pub classes: Vec<u8>,
    pub role: Role,
}

impl Device {
    /// The names the device gives itself, written out safely and in quotes.
    pub fn label(&self) -> String {
        let parts: Vec<&str> = [&self.manufacturer, &self.name]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        if parts.is_empty() {
            String::new()
        } else {
            quote(&parts.join(" "))
        }
    }

    /// Every function of the device, as a person would say it.
    pub fn kinds(&self) -> String {
        kinds(&self.classes, self.role)
    }
}

/// Class numbers as words, each word once, in the order of the numbers.
pub fn kinds(classes: &[u8], role: Role) -> String {
    match role {
        Role::Controller => return "controller".into(),
        Role::Hub => return "hub".into(),
        Role::Device => {}
    }
    let mut sorted = classes.to_vec();
    sorted.sort_unstable();
    let mut names: Vec<&str> = Vec::new();
    for class in sorted {
        let name = match class {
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
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    if names.is_empty() {
        "other".into()
    } else {
        names.join(", ")
    }
}

/// Whether a place is the root hub of a controller: the computer's own, named `usb1`, `usb2`.
pub fn is_controller_place(slot: &str) -> bool {
    slot.strip_prefix("usb")
        .is_some_and(|bus| !bus.is_empty() && bus.bytes().all(|byte| byte.is_ascii_digit()))
}

/// Cuts a text at the longest a device may carry, on a character.
pub fn clip(text: impl AsRef<str>) -> String {
    text.as_ref().chars().take(MAX_TEXT).collect()
}

/// Writes control characters, characters that turn the direction of text, invisible ones
/// and every blank that is not a plain space as `\u{..}`, so a name cannot hide, rewrite or
/// widen a line. A backslash is doubled.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        if character == '\\' {
            out.push_str("\\\\");
        } else if needs_writing(character) {
            let _ = write!(out, "\\u{{{:x}}}", u32::from(character));
        } else {
            out.push(character);
        }
    }
    out
}

/// Like `escape`, and a space is written out too: for a word in a line of columns.
pub fn escape_word(text: &str) -> String {
    escape(text).replace(' ', "\\u{20}")
}

/// Like `escape`, and every run of spaces after the first is written out: a name cannot
/// widen a line into another column.
pub fn escape_spaces(text: &str) -> String {
    let mut out = String::new();
    let mut spaces = 0;
    for character in escape(text).chars() {
        if character == ' ' {
            spaces += 1;
            out.push_str(if spaces == 1 { " " } else { "\\u{20}" });
        } else {
            spaces = 0;
            out.push(character);
        }
    }
    out
}

/// A name in quotes, with every quote and every run of spaces written out.
pub fn quote(text: &str) -> String {
    format!("\"{}\"", escape_spaces(text).replace('"', "\\u{22}"))
}

fn needs_writing(character: char) -> bool {
    character.is_control()
        || is_invisible(character)
        || (character.is_whitespace() && character != ' ')
}

/// Whether JSON that goes to a terminal has to write this character as `\uXXXX`.
pub fn is_unsafe_for_terminal(character: char) -> bool {
    character == '\u{7f}'
        || (character.is_control() && character != '\n')
        || is_invisible(character)
}

fn is_invisible(character: char) -> bool {
    matches!(character,
        '\u{ad}' | '\u{34f}' | '\u{2800}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
        | '\u{3164}' | '\u{feff}' | '\u{fe00}'..='\u{fe0f}' | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}'
        | '\u{e0000}'..='\u{e0fff}')
}

/// Reads what `escape` writes. `None` for anything else that is not plain text.
pub fn unescape(written: &str) -> Option<String> {
    let mut out = String::new();
    let mut characters = written.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            if character.is_control() {
                return None;
            }
            out.push(character);
            continue;
        }
        match characters.next()? {
            '\\' => out.push('\\'),
            'u' => {
                if characters.next()? != '{' {
                    return None;
                }
                let mut digits = String::new();
                loop {
                    match characters.next()? {
                        '}' => break,
                        digit if digit.is_ascii_hexdigit() && digits.len() < 6 => {
                            digits.push(digit);
                        }
                        _ => return None,
                    }
                }
                out.push(char::from_u32(u32::from_str_radix(&digits, 16).ok()?)?);
            }
            _ => return None,
        }
    }
    Some(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn identity(text: &str) -> Identity {
        text.parse().unwrap()
    }

    pub(crate) fn device(slot: &str, spec: &str) -> Device {
        Device {
            slot: slot.into(),
            place: format!("place {slot}"),
            identity: identity(spec),
            manufacturer: None,
            name: None,
            classes: vec![3],
            role: Role::Device,
        }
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
            "1:2#\\x",
            "1:2#\\u{zz}",
            "1:2#\\u{110000}",
            "1:2#\\u{1",
            "1:2#\\",
            "1:2#\\u{1234567}",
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
    fn an_empty_serial_number_is_no_serial_number_from_a_device_and_wrong_from_a_file() {
        assert_eq!(Identity::new(1, 2, Some("")), Identity::new(1, 2, None));
        assert!(Identity::checked(1, 2, Some(String::new())).is_err());
        assert!(Identity::checked(1, 2, Some("a".repeat(MAX_TEXT + 1))).is_err());
        assert!(Identity::checked(1, 2, Some("a\n".into())).is_ok());
    }

    #[test]
    fn what_is_shown_is_what_is_read_back() {
        for serial in [
            "plain",
            "a b",
            "a  b",
            "a\\b",
            "a\tb",
            "a\u{200b}b",
            "\u{202e}x",
            "x\u{2003}y",
            "q\"r",
            "\u{7f}",
            "\u{9b}2J",
            "#hash",
            "a\u{1f600}",
            "\\u{41}",
        ] {
            let original = Identity::new(0x1234, 0x5678, Some(serial));
            let shown = original.to_string();
            assert!(!shown.contains("  "), "{shown}");
            assert!(
                shown.chars().all(|c| !c.is_control() && !is_invisible(c)),
                "{shown}"
            );
            assert_eq!(shown.parse::<Identity>().unwrap(), original, "{shown}");
        }
    }

    #[test]
    fn the_exact_text_is_not_the_written_one() {
        let weird = Identity::new(1, 2, Some("a\nb\u{202e}\\"));
        assert_eq!(weird.to_string(), "0001:0002#a\\u{a}b\\u{202e}\\\\");
        assert_eq!(weird.spec(), "0001:0002#a\nb\u{202e}\\");
    }

    #[test]
    fn escapes_control_invisible_and_wide_blank_characters_only() {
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
            '\u{2003}',
            '\u{2800}',
            '\u{a0}',
            '\u{3000}',
        ] {
            let escaped = escape(&format!("a{hidden}b"));
            assert!(
                escaped.contains("\\u{") && escaped.is_ascii(),
                "{hidden:?} {escaped}"
            );
        }
    }

    #[test]
    fn a_quoted_name_cannot_imitate_a_column_or_end_its_quote() {
        assert_eq!(quote("Stick  known"), "\"Stick \\u{20}known\"");
        assert_eq!(quote("a\"b"), "\"a\\u{22}b\"");
        assert_eq!(
            quote("x\u{2003}\u{2003}known"),
            "\"x\\u{2003}\\u{2003}known\""
        );
        assert_eq!(quote("a   b"), "\"a \\u{20}\\u{20}b\"");
    }

    #[test]
    fn labels_join_the_names_the_device_gives_in_quotes() {
        let mut one = device("a", "1:2");
        one.manufacturer = Some("Acme".into());
        one.name = Some("Mouse\n".into());
        assert_eq!(one.label(), "\"Acme Mouse\\u{a}\"");
        one.manufacturer = None;
        one.name = None;
        assert_eq!(one.label(), "");
    }

    #[test]
    fn names_every_kind_of_function_once() {
        assert_eq!(kinds(&[8, 3], Role::Device), "keyboard or mouse, storage");
        assert_eq!(
            kinds(&[0xef, 0x0e, 0x01], Role::Device),
            "audio, video, other"
        );
        assert_eq!(kinds(&[], Role::Device), "other");
        assert_eq!(kinds(&[9], Role::Hub), "hub");
        assert_eq!(kinds(&[9], Role::Controller), "controller");
        assert_eq!(kinds(&[0x42, 0x43], Role::Device), "other");
        assert_eq!(Role::Device.name(), "device");
        assert_eq!(Role::Hub.name(), "hub");
        assert_eq!(Role::Controller.name(), "controller");
    }

    #[test]
    fn a_controller_is_known_by_the_name_of_its_place() {
        for place in ["usb1", "usb12"] {
            assert!(is_controller_place(place), "{place}");
        }
        for place in ["usb", "1-1", "usbx", "usb1-1", "xusb1", "", "usb 1", "USB1"] {
            assert!(!is_controller_place(place), "{place}");
        }
    }

    #[test]
    fn clips_on_a_character() {
        let long = "\u{e9}".repeat(MAX_TEXT + 10);
        assert_eq!(clip(&long).chars().count(), MAX_TEXT);
    }

    #[test]
    fn json_for_a_terminal_writes_these_out() {
        for character in [
            '\u{7f}', '\u{9b}', '\u{85}', '\u{202e}', '\u{200b}', '\u{1b}',
        ] {
            assert!(is_unsafe_for_terminal(character), "{character:?}");
        }
        for character in ['a', '\u{e9}', '\u{1f600}', ' '] {
            assert!(!is_unsafe_for_terminal(character));
        }
    }

    #[test]
    fn model_and_equality() {
        assert_eq!(identity("1:2#x").model(), "0001:0002");
        assert!(identity("1:2#x").is(&identity("1:2#x")));
        assert!(!identity("1:2#x").is(&identity("1:2")));
    }
}
