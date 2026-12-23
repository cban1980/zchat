//! Example scripts bundled into the binary (`data/scripts/`). The Script
//! Manager lists them and installs one into the scripts directory on
//! request; nothing is installed or enabled by default.

use std::path::{Path, PathBuf};

pub struct Example {
    /// File name, e.g. "slap.rb".
    pub file: &'static str,
    pub source: &'static str,
}

macro_rules! example {
    ($f:literal) => {
        Example {
            file: $f,
            source: include_str!(concat!("../../data/scripts/", $f)),
        }
    };
}

pub const EXAMPLES: &[Example] = &[
    example!("autogreet.rb"),
    example!("autoreplace.rb"),
    example!("ctcp_extras.rb"),
    example!("dalnet.rb"),
    example!("highlights.rb"),
    example!("ignore_bots.rb"),
    example!("nowplaying.rb"),
    example!("slap.rb"),
    example!("url_titles.rb"),
];

impl Example {
    /// Script name (file name without `.rb`).
    pub fn name(&self) -> &'static str {
        self.file.trim_end_matches(".rb")
    }

    /// The text after "—" on the first comment line.
    pub fn description(&self) -> String {
        let first = self.source.lines().next().unwrap_or("");
        let first = first.trim_start_matches('#').trim();
        match first.split_once('—') {
            Some((_, d)) => d.trim().to_string(),
            None => first.to_string(),
        }
    }
}

/// Copy example `name` (with or without `.rb`) into `dir`. Refuses to
/// overwrite an existing file.
pub fn install_example(dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    let name = name.trim_end_matches(".rb");
    let ex = EXAMPLES.iter().find(|e| e.name() == name).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("no example named {name}"),
        )
    })?;
    std::fs::create_dir_all(dir)?;
    let path = dir.join(ex.file);
    if path.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("{} already exists", path.display()),
        ));
    }
    std::fs::write(&path, ex.source)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn examples_have_descriptions_and_register() {
        for e in EXAMPLES {
            assert!(!e.description().is_empty(), "{}", e.file);
            assert!(e.source.contains("Zchat.register("), "{}", e.file);
        }
        assert_eq!(
            EXAMPLES
                .iter()
                .find(|e| e.name() == "slap")
                .unwrap()
                .description(),
            "/slap <nick> and a \"Fun\" right-click menu for nicks."
        );
    }

    #[test]
    fn installs_without_overwriting() {
        let dir = std::env::temp_dir().join(format!("zchat-ex-{}", std::process::id()));
        let p = install_example(&dir, "slap").unwrap();
        assert!(p.ends_with("slap.rb"));
        assert!(install_example(&dir, "slap.rb").is_err());
        assert!(install_example(&dir, "nope").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
