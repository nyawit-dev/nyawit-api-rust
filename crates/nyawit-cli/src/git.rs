//! `nyawit-cli git …`: the repository actions of a workspace or
//! collection folder, through `nyawit-git` — the same operations the
//! app's git panel offers, for scripts and CI.

use std::io::{self, Write};
use std::path::Path;

use nyawit_git::vcs::{self, Checkout, Folder, RefKind};

use crate::args::{GitOptions, GitVerb};

/// Runs one git action, printing its result. An error is the message to
/// show; `main` gives it exit status 2.
pub(crate) fn run(options: &GitOptions) -> Result<(), String> {
    let target = options.target(std::path::Path::is_dir)?;
    let dir = target.path.as_path();
    let mut out = io::stdout().lock();
    if options.verb == GitVerb::Init {
        return init(&mut out, dir);
    }
    require_repo(dir)?;
    match options.verb {
        GitVerb::Status => status(&mut out, dir, options.json),
        GitVerb::Diff => diff(&mut out, dir, target.names.first().map(String::as_str)),
        GitVerb::Stage => stage(&mut out, dir, &target.names),
        GitVerb::Unstage => unstage(&mut out, dir, &target.names),
        GitVerb::Discard => discard(&mut out, dir, &target.names),
        GitVerb::Commit => commit(&mut out, dir, options),
        GitVerb::Log => log(&mut out, dir, options),
        GitVerb::Branch => branch(&mut out, dir, target.names.first().map(String::as_str)),
        GitVerb::Switch => switch(&mut out, dir, &target.names),
        GitVerb::Fetch => {
            vcs::fetch(dir).map_err(|e| e.to_string())?;
            line(&mut out, "Fetch complete.")
        }
        GitVerb::Pull => {
            let summary = vcs::pull(dir).map_err(|e| e.to_string())?;
            line(&mut out, summary.trim_end())
        }
        GitVerb::Push => {
            vcs::push(dir).map_err(|e| e.to_string())?;
            line(&mut out, "Push complete.")
        }
        GitVerb::Init => unreachable!("handled above"),
    }?;
    out.flush().map_err(|e| output_error(&e))
}

fn output_error(e: &io::Error) -> String {
    format!("cannot write the results: {e}")
}

fn line(out: &mut impl Write, text: &str) -> Result<(), String> {
    writeln!(out, "{text}").map_err(|e| output_error(&e))
}

/// PATH is a repository root, or an error saying what it is instead.
/// `nyawit-git` works on the root exactly, so a folder inside a
/// repository is named with the root to pass instead.
fn require_repo(dir: &Path) -> Result<(), String> {
    match vcs::probe(dir) {
        Folder::Repository => Ok(()),
        Folder::Missing => Err(format!("{} does not exist", dir.display())),
        Folder::Plain {
            enclosing: Some(root),
            ..
        } => Err(format!(
            "{} is not a git repository root (it is inside {}); pass that folder as PATH",
            dir.display(),
            root.display()
        )),
        Folder::Plain { .. } => Err(format!(
            "{} is not a git repository; run 'nyawit-cli git init {}' first",
            dir.display(),
            dir.display()
        )),
    }
}

fn init(out: &mut impl Write, dir: &Path) -> Result<(), String> {
    if vcs::probe(dir) == Folder::Repository {
        return line(out, &format!("Already a git repository: {}", dir.display()));
    }
    vcs::init(dir).map_err(|e| e.to_string())?;
    line(
        out,
        &format!("Initialized git repository in {}", dir.display()),
    )
}

fn status(out: &mut impl Write, dir: &Path, json: bool) -> Result<(), String> {
    let status = vcs::status(dir).map_err(|e| e.to_string())?;
    if json {
        let report = serde_json::json!({
            "branch": status.branch,
            "remote_url": status.remote_url,
            "ahead": status.ahead,
            "behind": status.behind,
            "changes": status.changes.iter().map(|change| serde_json::json!({
                "path": change.path,
                "state": change.state,
                "staged": change.staged,
                "unstaged": change.unstaged,
                "conflicted": change.conflicted,
            })).collect::<Vec<_>>(),
        });
        return line(
            out,
            &serde_json::to_string_pretty(&report).unwrap_or_default(),
        );
    }
    line(out, &format!("Branch: {}", status.branch))?;
    if let Some(remote) = &status.remote_url {
        line(out, &format!("Remote: {remote}"))?;
        line(
            out,
            &format!("Ahead: {}, behind: {}", status.ahead, status.behind),
        )?;
    } else if status.ahead > 0 || status.behind > 0 {
        line(
            out,
            &format!("Ahead: {}, behind: {}", status.ahead, status.behind),
        )?;
    }
    if status.changes.is_empty() {
        return line(out, "No changes.");
    }
    line(out, "Changes:")?;
    for change in &status.changes {
        let mut flags = Vec::new();
        if change.staged {
            flags.push("staged");
        }
        if change.unstaged {
            flags.push("unstaged");
        }
        if change.conflicted {
            flags.push("conflicted");
        }
        let flags = if flags.is_empty() {
            "-".to_owned()
        } else {
            flags.join(",")
        };
        line(
            out,
            &format!("  {:<10} {:<24} {}", change.state, flags, change.path),
        )?;
    }
    Ok(())
}

fn diff(out: &mut impl Write, dir: &Path, file: Option<&str>) -> Result<(), String> {
    let patch = match file {
        Some(file) => vcs::file_diff(dir, file),
        None => vcs::working_diff(dir),
    }
    .map_err(|e| e.to_string())?;
    // The patch as it is, nothing when there is none, as `git diff` does.
    write!(out, "{patch}").map_err(|e| output_error(&e))
}

fn stage(out: &mut impl Write, dir: &Path, files: &[String]) -> Result<(), String> {
    vcs::stage_paths(dir, files).map_err(|e| e.to_string())?;
    line(
        out,
        &format!("Staged {} file(s): {}", files.len(), files.join(", ")),
    )
}

fn unstage(out: &mut impl Write, dir: &Path, files: &[String]) -> Result<(), String> {
    vcs::unstage_paths(dir, files).map_err(|e| e.to_string())?;
    line(
        out,
        &format!("Unstaged {} file(s): {}", files.len(), files.join(", ")),
    )
}

fn discard(out: &mut impl Write, dir: &Path, files: &[String]) -> Result<(), String> {
    vcs::discard_paths(dir, files).map_err(|e| e.to_string())?;
    line(
        out,
        &format!("Discarded {} file(s): {}", files.len(), files.join(", ")),
    )
}

/// Commits the staged files, or everything with `--all`. The identity is
/// git's own for the folder; without one the error says how to set it,
/// rather than committing under a made-up name.
fn commit(out: &mut impl Write, dir: &Path, options: &GitOptions) -> Result<(), String> {
    let message = options.message.as_deref().unwrap_or_default();
    let status = vcs::status(dir).map_err(|e| e.to_string())?;
    if status.changes.is_empty() {
        return Err(format!("nothing to commit in {}", dir.display()));
    }
    if !options.all && !status.changes.iter().any(|change| change.staged) {
        return Err(
            "nothing is staged; stage files with 'nyawit-cli git stage' first, \
             or commit everything with --all"
                .to_owned(),
        );
    }
    let identity = vcs::resolve_identity(dir).ok_or_else(|| {
        format!(
            "no git identity is set for {}; set one with \
             'git -C {} config user.name \"Your Name\"' and \
             'git -C {} config user.email \"you@example.com\"', then try again",
            dir.display(),
            dir.display(),
            dir.display()
        )
    })?;
    let id = if options.all {
        vcs::commit(dir, &identity, message)
    } else {
        vcs::commit_staged(dir, &identity, message)
    }
    .map_err(|e| e.to_string())?;
    line(
        out,
        &format!("Committed {}: {}", short_id(&id), subject(message)),
    )
}

fn log(out: &mut impl Write, dir: &Path, options: &GitOptions) -> Result<(), String> {
    let commits = vcs::full_log(dir, options.limit);
    if options.json {
        let report: Vec<_> = commits
            .iter()
            .map(|commit| {
                serde_json::json!({
                    "id": commit.id,
                    "author": commit.author,
                    "timestamp": commit.timestamp,
                    "message": commit.message,
                    "is_head": commit.is_head,
                    "refs": commit.refs.iter().map(|r| serde_json::json!({
                        "name": r.name,
                        "kind": match r.kind {
                            RefKind::LocalBranch => "local_branch",
                            RefKind::RemoteBranch => "remote_branch",
                            RefKind::Tag => "tag",
                        },
                        "is_current": r.is_current,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        return line(
            out,
            &serde_json::to_string_pretty(&report).unwrap_or_default(),
        );
    }
    if commits.is_empty() {
        return line(out, "No commits yet.");
    }
    for commit in &commits {
        // Decorations as `git log --decorate` writes them, so a commit
        // that only another branch reaches says which branch that is.
        let mut decorations: Vec<String> = commit
            .refs
            .iter()
            .map(|r| match (r.is_current, r.kind) {
                (true, _) => format!("HEAD -> {}", r.name),
                (_, RefKind::Tag) => format!("tag: {}", r.name),
                _ => r.name.clone(),
            })
            .collect();
        if commit.is_head && !commit.refs.iter().any(|r| r.is_current) {
            decorations.insert(0, "HEAD".to_owned());
        }
        let decorations = if decorations.is_empty() {
            String::new()
        } else {
            format!(" ({})", decorations.join(", "))
        };
        line(
            out,
            &format!(
                "{} {}{} {}",
                short_id(&commit.id),
                commit.author,
                decorations,
                subject(&commit.message)
            ),
        )?;
    }
    Ok(())
}

fn branch(out: &mut impl Write, dir: &Path, name: Option<&str>) -> Result<(), String> {
    if let Some(name) = name {
        vcs::create_branch(dir, name).map_err(|e| e.to_string())?;
        return line(out, &format!("Created branch {name}."));
    }
    let branches = vcs::branches(dir).map_err(|e| e.to_string())?;
    if branches.is_empty() {
        return line(out, "No branches yet.");
    }
    for branch in &branches {
        let mark = if branch.is_head { "*" } else { " " };
        line(out, &format!("{mark} {}", branch.name))?;
    }
    Ok(())
}

fn switch(out: &mut impl Write, dir: &Path, names: &[String]) -> Result<(), String> {
    let name = names.first().map_or_default(String::as_str);
    vcs::checkout_branch(dir, name, Checkout::Safe).map_err(|e| e.to_string())?;
    line(out, &format!("Switched to branch {name}."))
}

/// A commit id as `git log --oneline` shortens it.
fn short_id(id: &str) -> String {
    id.chars().take(7).collect()
}

/// A commit message's first line.
fn subject(message: &str) -> &str {
    message.lines().next().unwrap_or_default()
}
