const TAB: u8 = b'\t';
const NEWLINE: u8 = b'\n';
const PRINTABLE: std::ops::RangeInclusive<u8> = 0x20..=0x7E;

/// Keeps only tab, newline and printable ASCII. Anything a program prints is
/// drawn on a terminal, which would obey an escape sequence in it.
pub(crate) fn sanitize(bytes: &[u8]) -> String {
    bytes
        .iter()
        .filter(|byte| **byte == TAB || **byte == NEWLINE || PRINTABLE.contains(byte))
        .map(|byte| char::from(*byte))
        .collect()
}

/// Drops every control character and keeps the rest, `·` and `←` among them:
/// for text from the config, which is drawn on a terminal too.
pub(crate) fn drop_controls(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

#[cfg(test)]
mod tests {
    use super::{drop_controls, sanitize};

    #[test]
    fn keeps_tab_newline_and_printable_ascii() {
        assert_eq!(sanitize(b"a\tb c~\n"), "a\tb c~\n");
    }

    #[test]
    fn drops_controls_and_non_ascii() {
        assert_eq!(sanitize("x\u{1b}[31my\r\u{7f}é\0z".as_bytes()), "x[31myz");
    }

    #[test]
    fn drop_controls_keeps_non_ascii_and_drops_every_control() {
        assert_eq!(
            drop_controls("Y home\u{1b}]0;x\u{7} · B ←/→\t\r\n\u{7f}\u{85}é"),
            "Y home]0;x · B ←/→é"
        );
    }
}
