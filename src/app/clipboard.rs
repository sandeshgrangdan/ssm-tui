//! Copies text to the system clipboard.
//!
//! A clipboard program is used when one is installed (`wl-copy`, `xclip`,
//! `xsel`, `pbcopy`, `clip`). Without one, the text is sent to the terminal
//! with the OSC 52 escape sequence, which most modern terminals put on the
//! clipboard, also over SSH.

use std::{
    io::{self, Write},
    process::{Command, Stdio},
};

/// How the text reached the clipboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// A clipboard program took it.
    Program(&'static str),
    /// It was sent to the terminal, which may or may not support it.
    Terminal,
}

type Candidate = (&'static str, &'static [&'static str]);

/// The clipboard programs worth trying on this system, best first.
/// `has_env` says whether an environment variable is set.
pub fn candidates(os: &str, has_env: impl Fn(&str) -> bool) -> Vec<Candidate> {
    let mut list: Vec<Candidate> = vec![];
    match os {
        "macos" => list.push(("pbcopy", &[])),
        "windows" => list.push(("clip", &[])),
        _ => {
            if has_env("WAYLAND_DISPLAY") {
                list.push(("wl-copy", &[]));
            }
            if has_env("DISPLAY") {
                list.push(("xclip", &["-selection", "clipboard"]));
                list.push(("xsel", &["--clipboard", "--input"]));
            }
            // Windows Subsystem for Linux.
            if has_env("WSL_DISTRO_NAME") {
                list.push(("clip.exe", &[]));
            }
        }
    }
    list
}

/// Pipes `text` into a clipboard program. False when the program is missing
/// or fails.
fn run(program: &str, args: &[&str], text: &str) -> bool {
    let child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return false;
    };

    let written = child
        .stdin
        .take()
        .map(|mut stdin| stdin.write_all(text.as_bytes()).is_ok())
        .unwrap_or(false);

    written && child.wait().map(|status| status.success()).unwrap_or(false)
}

pub fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);

    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        out.push(TABLE[(b[0] >> 2) as usize] as char);
        out.push(TABLE[(((b[0] & 0x03) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((b[1] & 0x0f) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(b[2] & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// The escape sequence that asks the terminal to put `text` on the clipboard.
pub fn osc52(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", base64(text.as_bytes()))
}

/// Copies `text` to the clipboard.
#[cfg(not(test))]
pub fn copy(text: &str) -> io::Result<Method> {
    let has_env = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());

    for (program, args) in candidates(std::env::consts::OS, has_env) {
        if run(program, args, text) {
            return Ok(Method::Program(program));
        }
    }

    let mut stdout = io::stdout();
    stdout.write_all(osc52(text).as_bytes())?;
    stdout.flush()?;
    Ok(Method::Terminal)
}

#[cfg(test)]
thread_local! {
    /// What the running test copied, oldest first.
    pub static COPIED: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(vec![]) };
}

/// In a test nothing is copied for real: a test must not replace what the
/// developer has on the clipboard. The text is kept in `COPIED` to look at.
#[cfg(test)]
pub fn copy(text: &str) -> io::Result<Method> {
    COPIED.with(|copied| copied.borrow_mut().push(text.to_string()));
    Ok(Method::Program("test"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard_examples() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64("DB=é\n".as_bytes()), "REI9w6kK");
        assert_eq!(base64(&[0xfb, 0xff]), "+/8=");
    }

    #[test]
    fn osc52_wraps_the_encoded_text() {
        assert_eq!(osc52("foo"), "\x1b]52;c;Zm9v\x07");
    }

    fn names(os: &str, set: &[&str]) -> Vec<&'static str> {
        candidates(os, |name| set.contains(&name))
            .into_iter()
            .map(|(program, _)| program)
            .collect()
    }

    #[test]
    fn linux_prefers_wayland_then_x11() {
        assert_eq!(
            names("linux", &["WAYLAND_DISPLAY", "DISPLAY"]),
            vec!["wl-copy", "xclip", "xsel"]
        );
        assert_eq!(names("linux", &["DISPLAY"]), vec!["xclip", "xsel"]);
        assert_eq!(names("linux", &["WSL_DISTRO_NAME"]), vec!["clip.exe"]);
    }

    #[test]
    fn a_bare_ssh_session_has_no_program_and_falls_back_to_the_terminal() {
        assert!(names("linux", &[]).is_empty());
    }

    #[test]
    fn mac_and_windows_use_their_own_tools() {
        assert_eq!(names("macos", &["DISPLAY"]), vec!["pbcopy"]);
        assert_eq!(names("windows", &[]), vec!["clip"]);
    }

    #[test]
    fn a_missing_program_is_reported_as_not_run() {
        assert!(!run("ssm-tui-no-such-clipboard-program", &[], "text"));
    }

    #[test]
    fn a_test_keeps_what_it_copies_instead_of_using_the_clipboard() {
        COPIED.with(|copied| copied.borrow_mut().clear());
        assert_eq!(copy("A=1").unwrap(), Method::Program("test"));
        copy("B=2").unwrap();
        COPIED.with(|copied| assert_eq!(*copied.borrow(), ["A=1", "B=2"]));
    }
}
