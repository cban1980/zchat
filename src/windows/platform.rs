//! The Windows side of [`crate::platform`] (src/platform.rs is the Unix one;
//! lib.rs picks the file). Everything zchat stores is under the user's
//! profile, whose ACL already keeps other users out, so the "private file"
//! functions have nothing to add.

use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::net::{TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use windows_sys::Win32::Media::Audio::{
    PlaySoundW, SND_ALIAS, SND_ASYNC, SND_FILENAME, SND_NODEFAULT,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

pub fn create_private_dir(p: &Path) -> io::Result<()> {
    std::fs::create_dir_all(p)
}

pub fn set_private_dir(_: &Path) -> io::Result<()> {
    Ok(())
}

pub fn private_options(o: &mut OpenOptions) -> &mut OpenOptions {
    o
}

pub fn set_private_file(_: &File) -> io::Result<()> {
    Ok(())
}

/// Never known to be: the profile's ACL decides, not the file's mode.
pub fn readable_by_others(_: &Metadata) -> bool {
    false
}

/// No permission bits to compare.
pub fn mode(_: &Metadata) -> u32 {
    0
}

/// Start a console program (ssh, ruby) without flashing a console window.
pub fn no_console(c: &mut Command) -> &mut Command {
    c.creation_flags(CREATE_NO_WINDOW)
}

/// Where short-lived private files go: GLib's "runtime dir" on Windows is
/// the browser cache, so use our own folder.
pub fn runtime_base(glib_dir: PathBuf) -> PathBuf {
    dirs::data_local_dir().map_or(glib_dir, |d| d.join("zchat").join("run"))
}

/// Start `exe` anew; this process then ends by itself.
pub fn restart(exe: &Path) -> io::Error {
    match Command::new(exe).spawn() {
        Ok(_) => std::process::exit(0),
        Err(e) => e,
    }
}

// ------------------------------------------------------------ file names ----

/// `name` with what Windows can't store made harmless: device names
/// ("con", "nul.txt", "com1"…) and trailing dots or spaces.
pub fn file_name(name: String) -> String {
    let mut s = name.trim_end_matches(['.', ' ']).to_string();
    if s.is_empty() {
        s.push('_');
    }
    let stem = s.split('.').next().unwrap_or("").trim_end();
    let stem = stem.to_ascii_lowercase();
    let numbered = |p: &str| {
        stem.strip_prefix(p).is_some_and(|n| {
            n.chars().count() == 1 && n.chars().all(|c| "123456789¹²³".contains(c))
        })
    };
    if matches!(
        stem.as_str(),
        "con" | "prn" | "aux" | "nul" | "conin$" | "conout$"
    ) || numbered("com")
        || numbered("lpt")
    {
        s.insert(0, '_');
    }
    s
}

// --------------------------------------------------------------- askpass ----

// std has no Unix sockets here, so ssh's prompts come over loopback TCP.
// Every request must carry the random token that only reaches ssh (and so
// our helper) through its environment.
pub type AskListener = TcpListener;
pub type AskStream = TcpStream;

/// Loopback only; the "socket path" given to the helper is `127.0.0.1:port`.
pub fn bind_askpass(_dir: &Path) -> io::Result<(AskListener, PathBuf)> {
    let l = TcpListener::bind(("127.0.0.1", 0))?;
    let addr = l.local_addr()?.to_string();
    Ok((l, addr.into()))
}

// ------------------------------------------------------------------ ruby ----

/// The command that runs scripts: `cmd` split into words (leading
/// `NAME=value` words go to its environment). A plain `ruby` that isn't on
/// PATH is looked for where RubyInstaller puts it.
pub fn ruby_command(cmd: &str) -> Result<Command, String> {
    let words = crate::links::split_words(cmd)?;
    let mut words = words.into_iter().peekable();
    let mut env = Vec::new();
    while let Some((k, v)) = words.peek().and_then(|w| w.split_once('=')) {
        if k.is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            break;
        }
        env.push((k.to_string(), v.to_string()));
        words.next();
    }
    let prog = words.next().ok_or("no Ruby command set")?;
    let prog = if matches!(prog.as_str(), "ruby" | "ruby.exe") {
        find_ruby().unwrap_or_else(|| prog.into())
    } else {
        PathBuf::from(crate::util::expand_tilde(&prog))
    };
    let mut c = Command::new(prog);
    c.args(words).envs(env);
    no_console(&mut c);
    Ok(c)
}

fn find_ruby() -> Option<PathBuf> {
    let on_path = std::env::var_os("PATH").and_then(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join("ruby.exe"))
            .find(|f| f.is_file())
    });
    on_path.or_else(|| {
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        newest_ruby(Path::new(&format!("{drive}\\")))
    })
}

/// The newest `Ruby<version>…\bin\ruby.exe` directly under `root`.
fn newest_ruby(root: &Path) -> Option<PathBuf> {
    let version = |p: &Path| -> Option<u32> {
        let n = p.file_name()?.to_str()?.strip_prefix("Ruby")?;
        let digits: String = n.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    };
    std::fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter_map(|p| Some((version(&p)?, p.join("bin").join("ruby.exe"))))
        .filter(|(_, exe)| exe.is_file())
        .max()
        .map(|(_, exe)| exe)
}

// ----------------------------------------------------------------- sound ----

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Play a .wav file, or the system's notification sound.
pub fn play_sound(file: Option<&str>) {
    let (name, kind) = match file {
        Some(f) => (wide(f), SND_FILENAME),
        None => (wide("SystemNotification"), SND_ALIAS),
    };
    // SAFETY: `name` is NUL-terminated; for SND_ASYNC the system copies it
    // before returning.
    unsafe {
        PlaySoundW(
            name.as_ptr(),
            std::ptr::null_mut(),
            kind | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_names_and_trailing_dots() {
        let f = |s: &str| file_name(s.to_string());
        assert_eq!(f("con"), "_con");
        assert_eq!(f("NUL.txt"), "_NUL.txt");
        assert_eq!(f("com1.log"), "_com1.log");
        assert_eq!(f("com10"), "com10");
        assert_eq!(f("console"), "console");
        assert_eq!(f("a. ."), "a");
        assert_eq!(f("..."), "_");
        assert_eq!(f("#rust.log"), "#rust.log");
    }

    #[test]
    fn ruby_command_line() {
        let c = ruby_command(r#"A=1 "C:\Program Files\Ruby\ruby.exe" -W0"#).unwrap();
        assert_eq!(c.get_program(), r"C:\Program Files\Ruby\ruby.exe");
        assert_eq!(c.get_args().collect::<Vec<_>>(), ["-W0"]);
        assert_eq!(c.get_envs().count(), 1);
        assert!(ruby_command("  ").is_err());
    }

    #[test]
    fn finds_the_newest_ruby() {
        let root = std::env::temp_dir().join(format!("zchat-ruby-{}", std::process::id()));
        for v in ["Ruby33-x64", "Ruby34-x64", "Rubbish"] {
            let bin = root.join(v).join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("ruby.exe"), "").unwrap();
        }
        let got = newest_ruby(&root).unwrap();
        assert!(got.starts_with(root.join("Ruby34-x64")), "{got:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
