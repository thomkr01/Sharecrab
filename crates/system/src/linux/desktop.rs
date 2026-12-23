//! `.desktop` files, which tell the desktop about a program.

use std::{fs, path::Path};

use anyhow::{Context, Result};

/// A program or an argument as it stands in an `Exec` line.
pub fn quote(part: &str) -> String {
    let mut quoted = String::from('"');
    for letter in part.chars() {
        match letter {
            // Once for the quotes, and once more because the file reads `\\` as `\`.
            '"' | '`' | '$' => quoted.extend(['\\', '\\', letter]),
            '\\' => quoted.push_str(r"\\\\"),
            '%' => quoted.push_str("%%"),
            '\n' => quoted.push_str(r"\n"),
            _ => quoted.push(letter),
        }
    }
    quoted.push('"');
    quoted
}

/// The `Exec` line that starts `program` with `arguments`.
pub fn exec(program: &Path, arguments: &[&str]) -> Result<String> {
    let program = program
        .to_str()
        .context("the path of the program is not text")?;
    let mut line = quote(program);
    for argument in arguments {
        line.push(' ');
        line.push_str(argument);
    }
    Ok(line)
}

/// Writes a file in one step: a reader sees the old file or the new one.
pub fn write(file: &Path, content: &[u8]) -> Result<()> {
    let folder = file.parent().context("a file needs a folder")?;
    fs::create_dir_all(folder)?;
    let mut new = file.as_os_str().to_owned();
    new.push(".new");
    fs::write(&new, content)?;
    fs::File::open(&new)?.sync_all()?;
    fs::rename(&new, file)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::quote;

    #[test]
    fn a_path_with_special_letters_stays_one_part() {
        assert_eq!(quote("/home/a b/sharecrab"), r#""/home/a b/sharecrab""#);
        assert_eq!(quote(r#"a"b$c\d%e"#), r#""a\\"b\\$c\\\\d%%e""#);
    }
}
