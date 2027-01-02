//! The power plan in force, as the program that keeps it names it in a file.

use super::first_line;
use crate::config::PlanEntry;
use crate::text::drop_controls;

/// The file's first line, else the entry's name for no file.
pub fn read(entry: &PlanEntry) -> String {
    first_line(&entry.file)
        .map(|line| drop_controls(&line).trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| entry.without.clone())
}

#[cfg(test)]
mod tests {
    use super::read;
    use crate::config::PlanEntry;

    fn named(content: Option<&[u8]>) -> String {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("plan");
        if let Some(content) = content {
            std::fs::write(&file, content).expect("write");
        }

        read(&PlanEntry {
            key: 'p',
            file,
            without: "daily".to_owned(),
        })
    }

    #[test]
    fn the_first_line_is_the_name() {
        assert_eq!(named(Some(b"long haul\n")), "long haul");
        assert_eq!(named(Some(b"  long haul \nmore\n")), "long haul");
    }

    #[test]
    fn no_file_and_no_name_in_it_are_the_entrys_own_name() {
        for content in [
            None,
            Some(&b""[..]),
            Some(b"\n"),
            Some(b"  \n"),
            Some(b"\xff\n"),
        ] {
            assert_eq!(named(content), "daily", "{content:?}");
        }
    }

    #[test]
    fn a_control_character_never_reaches_the_terminal() {
        assert_eq!(named(Some(b"long\x1b[31m haul\x07\n")), "long[31m haul");
    }
}
