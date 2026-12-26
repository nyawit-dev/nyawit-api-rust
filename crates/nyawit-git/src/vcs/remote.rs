//! The system `git`, for everything that talks to a remote. It runs without
//! a terminal: prompts fail instead of waiting for input nobody can type,
//! and a stalled transfer is killed after [`TIMEOUT`].

use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use git2::{BranchType, Oid, Repository};

use super::error::GitError;
use super::open;

/// Generous: a first clone of a big repository can take minutes, and the
/// transfer limits below catch a dead connection much sooner.
const TIMEOUT: Duration = Duration::from_secs(10 * 60);
const POLL: Duration = Duration::from_millis(50);

pub(super) fn origin_url(repo: &Repository) -> Option<String> {
    repo.find_remote("origin")
        .ok()
        .and_then(|r| r.url().ok().map(str::to_owned))
}

/// The `origin` remote's URL.
pub fn remote_url(data_dir: &Path) -> Option<String> {
    origin_url(&open(data_dir).ok()?)
}

/// Points `origin` at `url`, adding it if missing. Nothing is contacted.
pub fn set_remote(data_dir: &Path, url: &str) -> Result<(), GitError> {
    let url = super::guard::validate_remote_url(url)?;
    let repo = open(data_dir)?;
    if repo.find_remote("origin").is_ok() {
        repo.remote_set_url("origin", url)?;
    } else {
        repo.remote("origin", url)?;
    }
    Ok(())
}

/// Clones `url` into `dest`, which must not exist yet or be empty.
pub fn clone_repo(url: &str, dest: &Path) -> Result<(), GitError> {
    let url = super::guard::validate_remote_url(url)?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut command = git();
    command.arg("clone").arg("--").arg(url).arg(dest);
    run(command).map(drop)
}

/// Every stored remote URL validated before git contacts any of
/// them: a cloned folder's `.git/config` can carry an `ext::`
/// transport planted by whoever shared it.
fn validate_stored_remotes(data_dir: &Path) -> Result<(), GitError> {
    let repo = open(data_dir)?;
    if let Ok(names) = repo.remotes() {
        for name in names.iter().filter_map(|name| name.ok().flatten()) {
            if let Ok(remote) = repo.find_remote(name) {
                if let Ok(url) = remote.url() {
                    super::guard::validate_remote_url(url)?;
                }
                if let Ok(Some(url)) = remote.pushurl() {
                    super::guard::validate_remote_url(url)?;
                }
            }
        }
    }
    Ok(())
}

/// `git fetch --all`.
pub fn fetch(data_dir: &Path) -> Result<(), GitError> {
    validate_stored_remotes(data_dir)?;
    run_in(data_dir, &["fetch", "--all"]).map(drop)
}

/// `git push -u origin HEAD`.
pub fn push(data_dir: &Path) -> Result<(), GitError> {
    validate_stored_remotes(data_dir)?;
    run_in(data_dir, &["push", "-u", "origin", "HEAD"]).map(drop)
}

/// Pulls the current branch's upstream, returning git's summary or
/// "Up to date".
///
/// Fetch first, then look at where the branch stands: behind only is a
/// fast-forward; diverged is a merge (`git pull --no-rebase --no-edit`),
/// never the dead end `--ff-only` used to report. A merge that conflicts
/// is left standing for the conflicts panel, and the error names the
/// conflicted files and says to resolve them there. Anything else git
/// refuses — a dirty working tree in the way, no identity for the merge
/// commit — comes back as git's own message.
pub fn pull(data_dir: &Path) -> Result<String, GitError> {
    validate_stored_remotes(data_dir)?;
    let repo = open(data_dir)?;
    if repo.index().is_ok_and(|index| index.has_conflicts()) {
        return Err(GitError::Command(
            "unresolved conflicts; resolve them in the conflicts panel before pulling".to_owned(),
        ));
    }
    let upstream = match upstream_of(&repo) {
        Some(upstream) => {
            run_in(data_dir, &["fetch", &upstream.remote])?;
            // The fetch moved the refs; read the position again.
            upstream_of(&open(data_dir)?)
        }
        None => {
            // No tracking branch: `origin/<branch>` may still appear
            // once fetched. If it doesn't, plain `git pull` below says
            // why in git's own words.
            let _ = run_in(data_dir, &["fetch", "origin"]);
            upstream_of(&open(data_dir)?)
        }
    };
    let Some(upstream) = upstream else {
        return Ok(summary(&run_in(data_dir, &["pull", "--ff-only"])?));
    };

    let repo = open(data_dir)?;
    let local = repo.head()?.peel_to_commit()?.id();
    let (ahead, behind) = repo.graph_ahead_behind(local, upstream.oid)?;
    if behind == 0 {
        return Ok(if ahead == 0 {
            "Up to date".to_owned()
        } else {
            format!("Up to date — {ahead} local commit(s) not pushed yet")
        });
    }
    if ahead == 0 {
        // Fast-forward the fetched ref directly: it works the same with
        // or without tracking configured, and fetches nothing twice.
        return Ok(summary(&run_in(
            data_dir,
            &["merge", "--ff-only", &upstream.name],
        )?));
    }

    // Diverged. With tracking configured this is exactly a merge pull;
    // without it, merging the fetched ref is the same merge.
    let finished = if upstream.tracked {
        run_in_finished(data_dir, &["pull", "--no-rebase", "--no-edit"])?
    } else {
        run_in_finished(data_dir, &["merge", "--no-edit", &upstream.name])?
    };
    match finished.status {
        Some(status) if status.success() => Ok(summary(&finished.stdout)),
        Some(_) => {
            let conflicts = conflicted_files(data_dir);
            if conflicts.is_empty() {
                Err(command_error(&finished))
            } else {
                Err(GitError::Command(format!(
                    "Pull stopped with merge conflicts in {}. Resolve them in the \
                     conflicts panel, then commit to finish the merge.",
                    conflicts.join(", ")
                )))
            }
        }
        None => Err(command_error(&finished)),
    }
}

/// Where the current branch pulls from.
struct Upstream {
    /// The remote to fetch, usually `origin`.
    remote: String,
    /// The remote-tracking branch, as `origin/main`.
    name: String,
    oid: Oid,
    /// Whether tracking is configured for the branch, so `git pull`
    /// knows where to pull from on its own.
    tracked: bool,
}

/// The current branch's upstream: its configured tracking branch, or
/// `origin/<branch>` when that ref exists without tracking. `None` on a
/// detached HEAD, an unborn branch, or when neither exists.
fn upstream_of(repo: &Repository) -> Option<Upstream> {
    let head = repo.head().ok()?;
    let branch_name = head.shorthand().ok()?;
    let branch = repo.find_branch(branch_name, BranchType::Local).ok()?;
    if let Ok(tracking) = branch.upstream()
        && let Ok(Some(name)) = tracking.name()
        && let Ok(commit) = tracking.get().peel_to_commit()
    {
        let remote = repo
            .config()
            .ok()
            .and_then(|config| {
                config
                    .get_string(&format!("branch.{branch_name}.remote"))
                    .ok()
            })
            .filter(|remote| !remote.is_empty())
            .unwrap_or_else(|| name.split('/').next().unwrap_or("origin").to_owned());
        return Some(Upstream {
            remote,
            name: name.to_owned(),
            oid: commit.id(),
            tracked: true,
        });
    }
    let name = format!("origin/{branch_name}");
    let oid = repo.refname_to_id(&format!("refs/remotes/{name}")).ok()?;
    Some(Upstream {
        remote: "origin".to_owned(),
        name,
        oid,
        tracked: false,
    })
}

/// The files the index holds conflict stages for, by path.
fn conflicted_files(data_dir: &Path) -> Vec<String> {
    let Ok(repo) = open(data_dir) else {
        return Vec::new();
    };
    let Ok(index) = repo.index() else {
        return Vec::new();
    };
    let mut files = BTreeSet::new();
    if index.has_conflicts()
        && let Ok(conflicts) = index.conflicts()
    {
        for conflict in conflicts.flatten() {
            if let Some(entry) = conflict
                .our
                .as_ref()
                .or(conflict.their.as_ref())
                .or(conflict.ancestor.as_ref())
            {
                files.insert(String::from_utf8_lossy(&entry.path).replace('\\', "/"));
            }
        }
    }
    files.into_iter().collect()
}

/// Git's output as a one-message summary.
fn summary(output: &str) -> String {
    let summary = output.trim();
    if summary.is_empty() {
        "Up to date".to_owned()
    } else {
        summary.to_owned()
    }
}

/// `git <args>` in the existing repository at `repo`, returning its stdout.
pub(super) fn run_in(repo: &Path, args: &[&str]) -> Result<String, GitError> {
    run_in_finished(repo, args).and_then(finished_result)
}

/// `git <args>` in the existing repository at `repo`, however it ends:
/// for callers that read the repository's state after a failure before
/// deciding what the failure means.
fn run_in_finished(repo: &Path, args: &[&str]) -> Result<Finished, GitError> {
    open(repo)?;
    let mut command = git();
    command.arg("-C").arg(repo).args(args);
    execute(command)
}

/// A `git` command that can't stop to ask for anything.
fn git() -> Command {
    let mut command = Command::new("git");
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_HTTP_LOW_SPEED_LIMIT", "1000")
        .env("GIT_HTTP_LOW_SPEED_TIME", "60")
        // Defence in depth beside URL validation: git itself
        // refuses ext::/fd:: transports for anything it spawns,
        // submodules included.
        .env("GIT_ALLOW_PROTOCOL", "https:http:ssh:git:file");
    if uses_default_ssh() {
        command.env(
            "GIT_SSH_COMMAND",
            "ssh -o BatchMode=yes -o ConnectTimeout=30 -o ServerAliveInterval=15",
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Own process group, so a timeout kills git's children
        // (ssh, credential helpers, hooks) with it.
        command.process_group(0);
    }
    command
}

/// Whether the user left git's ssh command alone; a configured one is kept.
fn uses_default_ssh() -> bool {
    let configured = git2::Config::open_default()
        .ok()
        .is_some_and(|config| config.get_string("core.sshCommand").is_ok());
    !configured
        && std::env::var_os("GIT_SSH_COMMAND").is_none()
        && std::env::var_os("GIT_SSH").is_none()
}

/// Runs `command` to completion within [`TIMEOUT`], returning its stdout.
fn run(command: Command) -> Result<String, GitError> {
    finished_result(execute(command)?)
}

/// A finished command's stdout, or git's own error message.
fn finished_result(finished: Finished) -> Result<String, GitError> {
    match finished.status {
        Some(status) if status.success() => Ok(finished.stdout),
        _ => Err(command_error(&finished)),
    }
}

/// Why a finished command failed, in git's words where it gave any.
fn command_error(finished: &Finished) -> GitError {
    match finished.status {
        Some(status) if finished.stderr.trim().is_empty() => {
            GitError::Command(format!("git failed ({status})"))
        }
        Some(_) => GitError::Command(redact_credentials(finished.stderr.trim())),
        None => GitError::Command(format!(
            "git took longer than {} minutes and was stopped",
            TIMEOUT.as_secs() / 60
        )),
    }
}

/// `git config --get <key>` as it resolves in `repo`, or outside any
/// repository; `None` when the key is unset. Asking git itself, rather than
/// reading the files, applies every rule it would, conditional includes
/// included.
pub(super) fn config_value(repo: Option<&Path>, key: &str) -> Result<Option<String>, GitError> {
    let Some(repo) = repo else {
        // The user's config wins over the machine's. Naming a file turns
        // includes off unless asked for.
        return match config_get(&["--global", "--includes"], key)? {
            Some(value) => Ok(Some(value)),
            None => config_get(&["--system", "--includes"], key),
        };
    };
    let mut command = git();
    command.arg("-C").arg(repo).args(["config", "--get", key]);
    config_output(command)
}

/// `git config <scope…> --get <key>`.
fn config_get(scope: &[&str], key: &str) -> Result<Option<String>, GitError> {
    let mut command = git();
    command.arg("config").args(scope).args(["--get", key]);
    config_output(command)
}

fn config_output(command: Command) -> Result<Option<String>, GitError> {
    let finished = execute(command)?;
    match finished.status {
        Some(status) if status.success() => {
            Ok(Some(finished.stdout.trim().to_owned()).filter(|v| !v.is_empty()))
        }
        Some(status) if status.code() == Some(1) => Ok(None),
        _ => Err(GitError::Command(finished.stderr.trim().to_owned())),
    }
}

struct Finished {
    /// `None` when the command ran past [`TIMEOUT`] and was killed.
    status: Option<std::process::ExitStatus>,
    stdout: String,
    stderr: String,
}

fn execute(mut command: Command) -> Result<Finished, GitError> {
    let mut child = command.spawn().map_err(GitError::Spawn)?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let status = wait(&mut child)?;
    Ok(Finished {
        status,
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    })
}

/// The exit status, or `None` once [`TIMEOUT`] passed and the child was killed.
fn wait(child: &mut Child) -> Result<Option<std::process::ExitStatus>, GitError> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            kill_process_tree(child);
            child.wait()?;
            return Ok(None);
        }
        std::thread::sleep(POLL);
    }
}

/// Kills the child and everything it spawned: the whole process
/// group on Unix, the process tree on Windows. A plain
/// `child.kill()` left ssh/hook grandchildren running (and
/// holding the repository lock) after a timeout.
fn kill_process_tree(child: &mut Child) {
    let pid = child.id();
    #[cfg(unix)]
    {
        // Negative pid = the process group `git()` created.
        let _ = Command::new("kill")
            .args(["-KILL", &format!("-{pid}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
}

/// Output kept per stream: a runaway hook or a huge fetch log
/// cannot grow memory without bound. The head and the tail are
/// kept, with the cut named.
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;

/// Reads a pipe to its end on its own thread, so a chatty child can't fill
/// one pipe and block while the other is waited on.
fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut truncated = false;
        if let Some(mut pipe) = pipe {
            let mut chunk = [0u8; 8192];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(read) => {
                        if bytes.len() + read <= MAX_OUTPUT_BYTES {
                            bytes.extend_from_slice(&chunk[..read]);
                        } else {
                            // Keep draining so the child never
                            // blocks on a full pipe; keep the tail.
                            truncated = true;
                            let keep = MAX_OUTPUT_BYTES / 2;
                            if bytes.len() > keep {
                                bytes.drain(..bytes.len() - keep);
                            }
                            let room = MAX_OUTPUT_BYTES - bytes.len();
                            let start = read.saturating_sub(room);
                            bytes.extend_from_slice(&chunk[start..read]);
                        }
                    }
                    Err(e) => {
                        log::warn!("reading git's output failed: {e}");
                        break;
                    }
                }
            }
        }
        let mut text = String::from_utf8_lossy(&bytes).into_owned();
        if truncated {
            text.push_str("\n… git output truncated at 1 MiB\n");
        }
        text
    })
}

/// `text` with the user info of every `scheme://user:token@host` URL
/// masked, so an error can be shown without leaking a token. A token may be
/// the user name alone (`https://TOKEN@host`), so all of it goes.
fn redact_credentials(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let authority_end = tail
            .find(|c: char| c == '/' || c.is_whitespace() || c == '\'' || c == '"')
            .unwrap_or(tail.len());
        match tail[..authority_end].rfind('@') {
            Some(userinfo_end) => {
                out.push_str("***");
                rest = &tail[userinfo_end..];
            }
            None => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_in_urls_are_redacted() {
        assert_eq!(
            redact_credentials(
                "fatal: Authentication failed for 'https://ada:ghp_s3cret@github.com/team/api.git/'"
            ),
            "fatal: Authentication failed for 'https://***@github.com/team/api.git/'"
        );
        assert_eq!(
            redact_credentials("https://tok3n@host/a and http://u:p@h"),
            "https://***@host/a and http://***@h"
        );
        let plain = "fatal: repository 'https://github.com/team/api.git/' not found";
        assert_eq!(redact_credentials(plain), plain);
        assert_eq!(
            redact_credentials("git@github.com: denied"),
            "git@github.com: denied"
        );
    }

    #[test]
    fn git_never_waits_for_a_terminal() {
        use std::ffi::OsStr;
        let command = git();
        let prompt = command
            .get_envs()
            .find(|(key, _)| *key == OsStr::new("GIT_TERMINAL_PROMPT"));
        assert_eq!(
            prompt,
            Some((OsStr::new("GIT_TERMINAL_PROMPT"), Some(OsStr::new("0"))))
        );
    }

    #[test]
    fn an_option_shaped_url_is_not_an_option() {
        let dir = nyawit_testkit::TempDir::new("clone-option");
        let marker = dir.path().join("pwned");
        let url = format!("--upload-pack=touch {}", marker.display());
        let result = clone_repo(&url, &dir.path().join("dest"));
        assert!(result.is_err());
        assert!(!marker.exists(), "the URL was passed as an option");
    }
}
