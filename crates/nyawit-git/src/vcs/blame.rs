//! Per-line authorship of a tracked request file.

use std::path::{Component, Path};

use git2::{BlameOptions, ErrorCode};

use super::error::GitError;
use super::open;

/// One line of a committed file and the commit that last changed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameLine {
    /// 1-based line number in the committed file.
    pub line_no: usize,
    /// Full object id of the commit that last changed the line.
    pub commit_id: String,
    /// First 8 characters of [`Self::commit_id`], for compact display.
    pub short_id: String,
    /// Author name from that commit.
    pub author: String,
    /// Author time of that commit, seconds since the Unix epoch.
    pub timestamp: i64,
    /// The line's text, without its trailing newline.
    pub text: String,
}

/// Who last changed every line of `path` in HEAD, as a list of
/// [`BlameLine`]s in file order. `path` is workspace-relative.
///
/// Blame reads the committed version: uncommitted edits are deliberately
/// ignored, just as they are by the request's commit history. A repository
/// with no commits, or a file that was never committed, is reported as a
/// friendly error rather than a libgit2 message.
pub fn blame_file(data_dir: &Path, path: &str) -> Result<Vec<BlameLine>, GitError> {
    if Path::new(path).components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return Err(GitError::Command(format!(
            "{path} points outside the workspace"
        )));
    }
    let repo = open(data_dir)?;
    if repo
        .head()
        .is_err_and(|e| e.code() == ErrorCode::UnbornBranch)
    {
        return Err(GitError::Command(
            "Nothing to blame yet: commit the workspace first.".to_owned(),
        ));
    }

    let relative = Path::new(path);
    let head = repo.head()?;
    let tree = head.peel_to_tree()?;
    let entry = tree.get_path(relative).map_err(|_| {
        GitError::Command(format!(
            "'{path}' has not been committed yet; commit the workspace first."
        ))
    })?;
    let blob = repo.find_blob(entry.id())?;
    let content = String::from_utf8_lossy(blob.content()).into_owned();

    let mut opts = BlameOptions::new();
    opts.track_copies_same_file(true);
    let blame = repo.blame_file(relative, Some(&mut opts)).map_err(|e| {
        if e.code() == ErrorCode::NotFound {
            GitError::Command(format!(
                "'{path}' has not been committed yet; commit the workspace first."
            ))
        } else {
            GitError::from(e)
        }
    })?;

    let lines: Vec<&str> = content.lines().collect();
    let mut out = Vec::new();
    for hunk in blame.iter() {
        let commit_id = hunk.final_commit_id().to_string();
        let short_id = commit_id.chars().take(8).collect::<String>();
        let (author, timestamp) = hunk.final_signature().map_or_else(
            || ("Unknown".to_owned(), 0),
            |signature| {
                (
                    signature.name().unwrap_or("Unknown").to_owned(),
                    signature.when().seconds(),
                )
            },
        );
        let start = hunk.final_start_line();
        for offset in 0..hunk.lines_in_hunk() {
            let line_no = start + offset;
            let Some(text) = lines.get(line_no.saturating_sub(1)) else {
                break;
            };
            out.push(BlameLine {
                line_no,
                commit_id: commit_id.clone(),
                short_id: short_id.clone(),
                author: author.clone(),
                timestamp,
                text: (*text).to_owned(),
            });
        }
    }
    Ok(out)
}
