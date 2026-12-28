//! The copy of the program that takes Sharecrab off, and how it goes after that.

use std::path::Path;

/// The installed program can't remove itself while it runs: a copy in the temp folder does the
/// work, and is removed a moment after it ends.
pub fn uninstall_from_temp(args: &[String]) -> bool {
    let Ok(me) = std::env::current_exe() else { return false };
    let tmp = std::env::temp_dir().join(format!("Sharecrab-uninstall-{}.exe", crate::naming::random_u64() % 1_000_000));
    // (A copy that isn't used goes: later nobody would remove it.)
    let unused = || {
        let _ = std::fs::remove_file(&tmp);
        false
    };
    if std::fs::copy(&me, &tmp).is_err() {
        return unused();
    }
    let mut cmd = std::process::Command::new(&tmp);
    cmd.arg("--uninstall-now");
    for a in args.iter().filter(|a| *a == "--quiet") {
        cmd.arg(a);
    }
    cmd.spawn().is_ok() || unused()
}

/// After the temp copy is done: remove it once it has ended.
pub fn remove_self_later() {
    let Ok(me) = std::env::current_exe() else { return };
    use std::os::windows::process::CommandExt;
    let cmd = crate::os::files::system_program("cmd.exe");
    // (In Windows' own folder: the command line starts `ping` from the folder it is in, if there is one.)
    let _ = std::process::Command::new(&cmd)
        .current_dir(cmd.parent().unwrap_or(&cmd))
        .raw_arg(deletes(&me))
        .creation_flags(0x0800_0000)
        .spawn();
}

/// What the command line does to delete a program two seconds later. (Of more than two quotation marks it takes off
/// the first and the last one. A path with a space needs its own.)
fn deletes(program: &Path) -> String {
    format!("/d /c \"ping -n 3 127.0.0.1 >nul & del /f /q \"{}\"\"", program.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_goes_later_from_any_folder() {
        use std::os::windows::process::CommandExt;
        let dir = std::env::temp_dir().join(format!("sharecrab later & {}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("one.exe");
        std::fs::write(&file, "").unwrap();
        assert!(std::process::Command::new("cmd").raw_arg(deletes(&file)).creation_flags(0x0800_0000).status().is_ok());
        assert!(!file.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
