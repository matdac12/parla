//! Copies each Shot to another machine over SSH (PARLA-129), for agents that
//! run there and cannot open a Windows path: `draw\<session>\<N>.png` here is
//! `~/.parla/draw/<session>/<N>.png` there. Off unless `shot_copy_host` is set.
//!
//! Windows' own `ssh.exe` does the work, with the user's keys and config; the
//! remote side needs only a POSIX shell. One thread a session runs the jobs in
//! order, so a deleted Shot's copy always goes after it arrived. The session
//! never waits for it, and a failed copy is only logged.
use crate::log::log_error;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
};

enum Job {
    Copy(PathBuf),
    Delete(PathBuf),
}

/// One session's copies. Dropping it lets the queued jobs finish.
pub struct Copier(mpsc::Sender<Job>);

impl Copier {
    /// `None` when `host` is empty (off) or no host ssh could take.
    pub fn start(host: &str) -> Option<Self> {
        if host.is_empty() {
            return None;
        }
        if let Err(error) = crate::settings::validate_shot_copy_host(host) {
            log_error!("Shots are not copied: {error}");
            return None;
        }
        let host = host.to_owned();
        let (jobs, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("parla-draw-copy".into())
            .spawn(move || {
                for job in receiver {
                    if let Err(error) = run(&host, &job) {
                        let (what, shot) = match &job {
                            Job::Copy(shot) => ("copy", shot),
                            Job::Delete(shot) => ("delete the copy of", shot),
                        };
                        log_error!("Cannot {what} {} on {host}: {error}", shot.display());
                    }
                }
            })
            .map_err(|error| log_error!("Shots are not copied: {error}"))
            .ok()?;
        Some(Self(jobs))
    }

    pub fn copy(&self, shot: &Path) {
        let _ = self.0.send(Job::Copy(shot.into()));
    }

    pub fn delete(&self, shot: &Path) {
        let _ = self.0.send(Job::Delete(shot.into()));
    }
}

fn run(host: &str, job: &Job) -> Result<(), String> {
    match job {
        Job::Copy(shot) => match std::fs::File::open(shot) {
            Ok(file) => ssh(host, &copy_script(shot)?, file.into()),
            // Its Point was deleted before its turn.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        },
        Job::Delete(shot) => {
            let (session, number) = names(shot)?;
            let script = format!("rm -f ~/.parla/draw/'{session}'/'{number}.png'");
            ssh(host, &script, Stdio::null())
        }
    }
}

/// Saves stdin as the Shot, under its final name only once complete, then
/// removes the sessions older than `shot::KEEP` (`+2`: three full days).
fn copy_script(shot: &Path) -> Result<String, String> {
    let (session, number) = names(shot)?;
    let dir = format!("~/.parla/draw/'{session}'");
    Ok(format!(
        "umask 077 && mkdir -p {dir} && cat > {dir}/'{number}.part' \
         && mv {dir}/'{number}.part' {dir}/'{number}.png' \
         && find ~/.parla/draw -mindepth 1 -maxdepth 1 -type d -mtime +2 -exec rm -rf '{{}}' +"
    ))
}

/// A Shot's session folder and number. Parla makes both names, so anything
/// a shell could read as more than a name is an error.
fn names(shot: &Path) -> Result<(&str, &str), String> {
    let session = plain(shot.parent().and_then(Path::file_name));
    session
        .zip(plain(shot.file_stem()))
        .ok_or_else(|| "unexpected Shot path".into())
}

fn plain(name: Option<&std::ffi::OsStr>) -> Option<&str> {
    name?.to_str().filter(|name| {
        name.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    })
}

fn ssh(host: &str, script: &str, stdin: Stdio) -> Result<(), String> {
    let mut command = Command::new(program());
    command
        // Never prompt, and give up on a host that is off or went away.
        .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=5"])
        .args(["-o", "ServerAliveInterval=5", "-o", "ServerAliveCountMax=2"])
        .args(["-T", "--", host, script])
        .stdin(stdin)
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command
        .output()
        .map_err(|error| format!("cannot run ssh: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reason = stderr.lines().rev().find(|line| !line.trim().is_empty());
    Err(reason.map_or_else(|| output.status.to_string(), |line| line.trim().into()))
}

/// Windows' OpenSSH client, not one a dev tool put first on the PATH: it is
/// the one that uses the Windows ssh-agent.
fn program() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(|root| Path::new(&root).join(r"System32\OpenSSH\ssh.exe"))
        .filter(|path| path.exists())
        .unwrap_or_else(|| "ssh".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shot_keeps_its_session_and_number_on_the_other_machine() {
        let dir = Path::new("draw").join("2026-12-21_10-44-08_2");
        let script = copy_script(&dir.join("3.png")).unwrap();
        assert!(
            script.contains("mv ~/.parla/draw/'2026-12-21_10-44-08_2'/'3.part' ~/.parla/draw/'2026-12-21_10-44-08_2'/'3.png'"),
            "{script}"
        );
        assert!(copy_script(&Path::new("draw").join("a'b").join("1.png")).is_err());
        assert!(copy_script(&dir.join("$(x).png")).is_err());
    }

    #[test]
    fn no_host_or_a_bad_one_starts_nothing() {
        assert!(Copier::start("").is_none());
        assert!(Copier::start("-oProxyCommand=calc").is_none());
    }

    /// Against a real host: `PARLA_TEST_SSH_HOST=<host> cargo test --
    /// --ignored copies_and_deletes_over_ssh`. It leaves an empty session folder.
    #[test]
    #[ignore = "needs an SSH host"]
    fn copies_and_deletes_over_ssh() {
        let host = std::env::var("PARLA_TEST_SSH_HOST").expect("PARLA_TEST_SSH_HOST");
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("parla-live-test");
        std::fs::create_dir(&dir).unwrap();
        let shot = dir.join("1.png");
        // Every byte value, past any pipe buffer: a text-mode stdin would show.
        let bytes: Vec<u8> = (0..3_000_000u32).map(|i| (i % 256) as u8).collect();
        std::fs::write(&shot, &bytes).unwrap();
        let remote = "~/.parla/draw/parla-live-test/1.png";

        run(&host, &Job::Copy(shot.clone())).unwrap();
        let sum = "$(cksum < ~/.parla/draw/parla-live-test/1.png)";
        let same = format!("test \"{sum}\" = \"$(cat | cksum)\"");
        let local = std::fs::File::open(&shot).unwrap();
        ssh(&host, &same, local.into()).expect("the copy has the same bytes");

        run(&host, &Job::Delete(shot.clone())).unwrap();
        ssh(&host, &format!("test ! -e {remote}"), Stdio::null()).expect("the copy is gone");

        std::fs::remove_file(&shot).unwrap();
        run(&host, &Job::Copy(shot)).expect("a Shot deleted first is no error");
        assert!(ssh("parla-no-such-host.invalid", "true", Stdio::null()).is_err());
    }
}
