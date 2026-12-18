use std::env;
use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

pub fn run(root: &Path) -> Result<(), String> {
    private_data_check(root)?;
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    for args in [
        vec!["fmt", "--all", "--", "--check"],
        vec![
            "clippy",
            "--locked",
            "--workspace",
            "--all-targets",
            "--all-features",
            "--",
            "-D",
            "warnings",
        ],
        vec!["test", "--locked", "--workspace", "--all-features"],
    ] {
        run_command(root, &cargo, args)?;
    }
    // The standalone guest probe is compiled by the VM harness, not Cargo.
    run_command(
        root,
        "rustfmt",
        ["--edition=2024", "--check", "xtask/src/vm_guest.rs"],
    )?;
    run_command(root, "git", ["diff", "--check"])
}

// Inspect the index, including files added with `git add -f`. Never print matches.
fn private_data_check(root: &Path) -> Result<(), String> {
    let ignored = Command::new("git")
        .current_dir(root)
        .args([
            "ls-files",
            "--cached",
            "--ignored",
            "--exclude-per-directory=.gitignore",
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !ignored.status.success() || !ignored.stdout.is_empty() {
        return Err("Check tracked private artifacts with git ls-files -ci --exclude-per-directory=.gitignore".into());
    }
    let status = Command::new("git")
        .current_dir(root)
        .args([
            "grep",
            "--cached",
            "-qE",
            "-e",
            "^-----BEGIN ([A-Z0-9]+ )?PRIVATE KEY-----",
            "-e",
            "(ssh-|ecdsa-|sk-)[[:alnum:]@._-]+[[:blank:]]+AAAA[[:alnum:]+/]{32,}",
            "-e",
            "(github_pat_|gh[pousr]_|glpat-)[[:alnum:]_-]{20,}",
            "--",
        ])
        .status()
        .map_err(|e| e.to_string())?;
    match status.code() {
        Some(1) => Ok(()),
        Some(0) => Err("Remove private keys, SSH public keys or tokens from the index".into()),
        _ => Err("Cannot check the Git index for sensitive data".into()),
    }
}

fn run_command<I, S>(root: &Path, program: impl AsRef<OsStr>, args: I) -> Result<(), String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut command = Command::new(program);
    command.current_dir(root).args(args);
    println!("Checking {command:?}");
    let status = command.status().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "check failed: {command:?} (status {:?})",
            status.code()
        ))
    }
}
