//! The remote branch that a local branch tracks.

use crate::git::{Git, Result};

pub struct Upstream {
    /// For example `origin/main`.
    pub name: String,
    /// The remote branch does not exist now.
    pub gone: bool,
    /// The number of commits that only the local branch has.
    pub ahead: usize,
    /// The number of commits that only the remote branch has.
    pub behind: usize,
}

impl Upstream {
    /// `None` if the branch tracks nothing, or a local branch.
    pub fn of(git: &Git, branch: &str) -> Result<Option<Upstream>> {
        let reference = format!("refs/heads/{branch}");
        let format = "--format=%(upstream) %(upstream:track,nobracket)";
        let text = git.run(&["for-each-ref", format, &reference])?;
        let Some((name, track)) = text
            .strip_prefix("refs/remotes/")
            .and_then(|text| text.split_once(' '))
        else {
            return Ok(None);
        };
        // Git writes `gone`, or for example `ahead 1, behind 2`.
        let number = |word: &str| {
            let mut parts = track.split(", ").filter_map(|part| part.split_once(' '));
            parts
                .find(|(name, _)| *name == word)
                .and_then(|(_, number)| number.parse().ok())
                .unwrap_or(0)
        };
        Ok(Some(Upstream {
            name: name.to_string(),
            gone: track == "gone",
            ahead: number("ahead"),
            behind: number("behind"),
        }))
    }
}
