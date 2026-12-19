//! Bruno tag semantics, shared by formats, CLI, docs and the runner.
//!
//! Bruno normalizes tags by trimming, dropping empties and duplicates
//! (keeping first-seen order), matches them case-sensitively, and a
//! request's effective tags are its own plus every ancestor folder's.
//! An include filter passes when it is empty or any tag matches; an
//! exclude filter drops the request when any tag matches.

/// Trims, drops empties and duplicates, preserving order.
pub fn normalize_tags<I, S>(tags: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out: Vec<String> = Vec::new();
    for tag in tags {
        let tag = tag.as_ref().trim();
        if !tag.is_empty() && !out.iter().any(|seen| seen == tag) {
            out.push(tag.to_owned());
        }
    }
    out
}

/// A request's own tags plus its ancestor folders' (outermost first).
pub fn effective_tags(own: &[String], ancestors: &[&[String]]) -> Vec<String> {
    let mut all: Vec<&str> = Vec::new();
    for tags in ancestors {
        all.extend(tags.iter().map(String::as_str));
    }
    all.extend(own.iter().map(String::as_str));
    normalize_tags(all)
}

/// Bruno's include/exclude test over effective tags.
pub fn tags_match(effective: &[String], include: &[String], exclude: &[String]) -> bool {
    let include = normalize_tags(include.iter().map(String::as_str));
    let exclude = normalize_tags(exclude.iter().map(String::as_str));
    (include.is_empty() || include.iter().any(|tag| effective.contains(tag)))
        && !exclude.iter().any(|tag| effective.contains(tag))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(tags: &[&str]) -> Vec<String> {
        tags.iter().map(|t| (*t).to_owned()).collect()
    }

    #[test]
    fn normalization_and_matching_follow_bruno() {
        assert_eq!(
            normalize_tags([" smoke ", "", "smoke", "regression"]),
            v(&["smoke", "regression"])
        );
        let eff = effective_tags(&v(&["smoke", "regression"]), &[&v(&["folder-tag"])]);
        assert_eq!(eff, v(&["folder-tag", "smoke", "regression"]));
        assert!(tags_match(&eff, &v(&["folder-tag"]), &[]));
        assert!(tags_match(&eff, &[], &[]));
        assert!(!tags_match(&eff, &v(&["SMOKE"]), &[]));
        assert!(!tags_match(&eff, &v(&["smoke"]), &v(&["regression"])));
        assert!(!tags_match(&eff, &v(&["nope"]), &[]));
    }
}
