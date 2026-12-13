use std::{
    env,
    fs::{self, OpenOptions},
    io::{self, Write},
    process::Command,
};

use rand::Rng;

/// Opens `initial` in `$EDITOR` (vim when unset) and returns the saved text,
/// without the trailing line break that editors add.
///
/// The text goes through a temporary file that only the current user can read
/// and that is removed when the editor closes.
pub fn edit_text(initial: &str, extension: &str) -> io::Result<String> {
    let suffix: String = rand::thread_rng()
        .sample_iter(rand::distributions::Alphanumeric)
        .take(12)
        .map(char::from)
        .collect();
    let path = env::temp_dir().join(format!("ssm-tui-{suffix}.{extension}"));

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let written = options
        .open(&path)
        .and_then(|mut file| file.write_all(initial.as_bytes()));

    let edited = written.and_then(|_| {
        // `$EDITOR` may carry arguments, for example `code --wait`.
        let editor = env::var("EDITOR").unwrap_or_else(|_| String::from("vim"));
        let mut parts = editor.split_whitespace();
        let program = parts.next().unwrap_or("vim");

        Command::new(program).args(parts).arg(&path).status()?;
        fs::read_to_string(&path)
    });

    let _ = fs::remove_file(&path);

    Ok(edited?.trim_end_matches(['\n', '\r']).to_string())
}
