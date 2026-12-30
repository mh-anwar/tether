//! Running helper programs and downloading files, shared by phone apps and updates. Downloads use
//! curl or wget from the system, so Tether needs no HTTP or TLS stack of its own.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::{anyhow, bail, Context, Result};
use sha2::{Digest, Sha256};
use tokio::process::Command;

/// Starts a program we don't wait for (the window, xdg-open, an installer) and reaps it on a thread.
/// A dropped `std::process::Child` is never waited on, so each one would stay a zombie under the
/// daemon until it exits.
pub fn spawn_detached(cmd: &mut std::process::Command) -> std::io::Result<()> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

pub fn which(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| is_executable(p))
}

/// Runs a helper to completion; returns whether it succeeded and stdout + stderr together.
pub async fn run(prog: &Path, args: &[&str], timeout: Duration) -> Result<(bool, String)> {
    run_input(prog, args, None, timeout).await
}

/// `run` with extra environment variables (scrcpy is told which adb to use this way).
pub async fn run_env(
    prog: &Path,
    args: &[&str],
    env: &[(&str, &std::ffi::OsStr)],
    timeout: Duration,
) -> Result<(bool, String)> {
    run_full(prog, args, env, None, timeout).await
}

/// `input` goes to the helper's stdin: secrets go there, never into arguments (visible in /proc).
pub async fn run_input(
    prog: &Path,
    args: &[&str],
    input: Option<&str>,
    timeout: Duration,
) -> Result<(bool, String)> {
    run_full(prog, args, &[], input, timeout).await
}

async fn run_full(
    prog: &Path,
    args: &[&str],
    env: &[(&str, &std::ffi::OsStr)],
    input: Option<&str>,
    timeout: Duration,
) -> Result<(bool, String)> {
    use tokio::io::AsyncWriteExt;
    let mut child = Command::new(prog)
        .args(args)
        .envs(env.iter().copied())
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("running {}", prog.display()))?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        let _ = stdin.write_all(format!("{text}\n").as_bytes()).await;
    }
    let out = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| anyhow!("{} took too long", prog.display()))?
        .with_context(|| format!("running {}", prog.display()))?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Ok((out.status.success(), text))
}

/// The command line that fetches `url` to `dest` (`-` for stdout), with curl or else wget.
fn fetch_cmd(url: &str, dest: &str) -> Result<(PathBuf, Vec<String>)> {
    if let Some(curl) = which("curl") {
        let args = ["-fsSL", "--globoff", "-o", dest, "--", url];
        return Ok((curl, args.map(String::from).to_vec()));
    }
    if let Some(wget) = which("wget") {
        let args = ["-q", "-O", dest, "--", url];
        return Ok((wget, args.map(String::from).to_vec()));
    }
    bail!("this computer has neither curl nor wget")
}

/// Keep downloads and unpacked files private and separate from earlier attempts.
pub fn work_dir(parent: &Path) -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::create_dir_all(parent)?;
    let path = parent.join(format!(".install-{}", uuid::Uuid::new_v4()));
    std::fs::DirBuilder::new().mode(0o700).create(&path)?;
    Ok(path)
}

/// Downloads `url` to `dest` and checks it against `sha256` (hex). On any failure, a timeout
/// included, no file is left behind.
pub async fn download(url: &str, dest: &Path, sha256: &str, timeout: Duration) -> Result<()> {
    let result = async {
        let (prog, args) = fetch_cmd(url, &dest.to_string_lossy())?;
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let (ok, _) = run(&prog, &args, timeout).await?;
        if !ok {
            bail!("check the internet connection");
        }
        // Hashing up to a few hundred MB stays off the async workers: there are two, and the
        // phone's packets and the window's calls wait on them.
        let file = dest.to_path_buf();
        let got = tokio::task::spawn_blocking(move || sha256_file(&file)).await??;
        if !got.eq_ignore_ascii_case(sha256) {
            bail!("the download was damaged on the way");
        }
        Ok(())
    }
    .await;
    if result.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    result
}

/// The file's SHA-256 in hex, read a piece at a time.
fn sha256_file(path: &Path) -> Result<String> {
    let mut hasher = Sha256::new();
    std::io::copy(&mut std::fs::File::open(path)?, &mut hasher)?;
    Ok(hex::encode(hasher.finalize()))
}

/// Unpacks a `.tar.gz` into `dir`.
pub async fn unpack(archive: &Path, dir: &Path) -> Result<()> {
    let tar = which("tar").ok_or_else(|| anyhow!("tar isn't installed"))?;
    std::fs::create_dir_all(dir)?;
    let (archive, dir) = (archive.to_string_lossy(), dir.to_string_lossy());
    let args = ["-xzf", &archive, "-C", &dir];
    let (ok, said) = run(&tar, &args, Duration::from_secs(120)).await?;
    if !ok {
        bail!("unpacking failed: {}", said.trim());
    }
    Ok(())
}

/// A word as a POSIX shell reads it back.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+=:,@".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// Fetches a small text document such as a JSON API reply. None when the server answers with an
/// error (404, for example a private repository); Err when it can't be reached at all.
pub async fn fetch_text(url: &str, timeout: Duration) -> Result<Option<String>> {
    let (prog, args) = fetch_cmd(url, "-")?;
    let out = tokio::time::timeout(
        timeout,
        Command::new(&prog)
            .args(&args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| anyhow!("{} took too long", prog.display()))??;
    if out.status.success() {
        return Ok(Some(String::from_utf8_lossy(&out.stdout).into_owned()));
    }
    // curl -f exits 22 and wget 8 when the server answered with an error status.
    let is_curl = prog.file_name().is_some_and(|n| n == "curl");
    match out.status.code() {
        Some(22) if is_curl => Ok(None),
        Some(8) if !is_curl => Ok(None),
        _ => bail!("check the internet connection"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_survive_the_shell() {
        assert_eq!(shell_quote("--command=tether"), "--command=tether");
        assert_eq!(shell_quote("/opt/My Apps/tether"), "'/opt/My Apps/tether'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote(""), "''");
    }

    #[tokio::test]
    async fn a_failed_download_leaves_nothing() {
        let dir = std::env::temp_dir().join(format!("tether-dl-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (from, to) = (dir.join("from"), dir.join("to"));
        std::fs::write(&from, "abc").unwrap();
        let url = format!("file://{}", from.display());
        const ABC: &str = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD";
        let wait = Duration::from_secs(20);
        if which("curl").is_some() {
            download(&url, &to, ABC, wait).await.unwrap();
            assert_eq!(std::fs::read(&to).unwrap(), b"abc");
            let e = download(&url, &to, &"0".repeat(64), wait)
                .await
                .unwrap_err();
            assert!(e.to_string().contains("damaged"), "{e}");
            assert!(!to.exists());
        }
        // A missing file also fails before checksum verification.
        std::fs::remove_file(&from).unwrap();
        assert!(download(&url, &to, ABC, wait).await.is_err());
        assert!(!to.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
