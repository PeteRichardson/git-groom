//! Compares the tags here with the tags on origin.

use std::collections::HashMap;

use crate::git::{Git, Result};

/// The tags that are not the same on origin, the newest first.
#[derive(Default)]
pub struct Tags {
    /// The names of the tags that origin does not have.
    pub only_here: Vec<String>,
    /// The tags that have a different object on origin, in words.
    pub different: Vec<String>,
}

impl Tags {
    pub fn compare(git: &Git) -> Result<Tags> {
        let remote = git.run(&["ls-remote", "--tags", "origin"])?;
        let remote: HashMap<&str, &str> = remote
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(id, name)| (name, id))
            .collect();
        let format = "--format=%(objectname) %(refname)";
        let local = git.run(&["for-each-ref", "--sort=-creatordate", format, "refs/tags"])?;
        let mut tags = Tags::default();
        for (here, reference) in local.lines().filter_map(|line| line.split_once(' ')) {
            let name = reference.trim_start_matches("refs/tags/");
            match remote.get(reference) {
                None => tags.only_here.push(name.to_string()),
                Some(there) if *there != here => tags.different.push(format!(
                    "tag {name}: {} here, {} on origin",
                    &here[..7],
                    &there[..7]
                )),
                Some(_) => {}
            }
        }
        Ok(tags)
    }
}
