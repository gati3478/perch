//! The panel: lit or off, as the kernel's backlight says.

use std::path::PathBuf;

const BL_POWER: &str = "bl_power";
/// `bl_power`'s value for a lit panel; the power key writes 4 for off.
const LIT: &str = "0";

/// Says whether the panel is lit; a platform without sysfs gets its own.
pub trait Panel: Send + Sync {
    fn lit(&self) -> bool;
}

/// Reads the first `*/bl_power` under a backlight directory.
pub struct SysfsPanel {
    backlight: PathBuf,
}

impl SysfsPanel {
    pub fn new(backlight: PathBuf) -> Self {
        Self { backlight }
    }

    /// The first `*/bl_power`, by its directory's name.
    fn bl_power(&self) -> Option<PathBuf> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&self.backlight)
            .ok()?
            .filter_map(Result::ok)
            .map(|entry| entry.path().join(BL_POWER))
            .filter(|path| path.exists())
            .collect();
        files.sort();
        files.into_iter().next()
    }
}

impl Panel for SysfsPanel {
    /// Lit when it cannot be read: taken for off, it would stop every read.
    fn lit(&self) -> bool {
        self.bl_power()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .is_none_or(|text| text.trim() == LIT)
    }
}

#[cfg(test)]
mod tests {
    use super::{Panel, SysfsPanel};
    use std::path::Path;
    use tempfile::TempDir;

    fn backlight(entries: &[(&str, &str)]) -> TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        for (name, bl_power) in entries {
            let device = dir.path().join(name);
            std::fs::create_dir_all(&device).expect("mkdir");
            std::fs::write(device.join("bl_power"), bl_power).expect("write");
        }
        dir
    }

    fn lit(path: &Path) -> bool {
        SysfsPanel::new(path.to_owned()).lit()
    }

    #[test]
    fn zero_is_lit() {
        assert!(lit(backlight(&[("panel", "0\n")]).path()));
    }

    #[test]
    fn anything_else_is_off() {
        for bl_power in ["4\n", "1\n", "", "lit\n"] {
            assert!(
                !lit(backlight(&[("panel", bl_power)]).path()),
                "{bl_power:?}"
            );
        }
    }

    #[test]
    fn the_first_by_name_decides() {
        let dir = backlight(&[("b-panel", "0\n"), ("a-panel", "4\n")]);

        assert!(!lit(dir.path()));
    }

    #[test]
    fn what_cannot_be_read_is_lit() {
        let empty = tempfile::tempdir().expect("tempdir");
        assert!(lit(empty.path()), "no backlight");
        assert!(lit(&empty.path().join("missing")), "no directory");

        std::fs::create_dir(empty.path().join("panel")).expect("mkdir");
        assert!(lit(empty.path()), "no bl_power");

        std::fs::create_dir(empty.path().join("panel/bl_power")).expect("mkdir");
        assert!(lit(empty.path()), "an unreadable bl_power");
    }
}
