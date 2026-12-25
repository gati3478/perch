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

#[cfg(test)]
mod tests {
    use super::sanitize;

    #[test]
    fn keeps_tab_newline_and_printable_ascii() {
        assert_eq!(sanitize(b"a\tb c~\n"), "a\tb c~\n");
    }

    #[test]
    fn drops_controls_and_non_ascii() {
        assert_eq!(sanitize("x\u{1b}[31my\r\u{7f}é\0z".as_bytes()), "x[31myz");
    }
}
