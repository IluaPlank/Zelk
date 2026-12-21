//! Слой привязан к ветке и коммиту, не к пользователю.

pub fn layer_key(repository: &str, branch: &str, commit: &str) -> String {
    format!("{repository}@{branch}@{commit}")
}

/// В слой попадают только пути, чей хеш отличается от базы.
pub fn delta<'a>(base: &[(&'a str, &'a str)], head: &[(&'a str, &'a str)]) -> Vec<&'a str> {
    let mut changed = Vec::new();
    for (path, hash) in head {
        let same = base.iter().any(|(p, h)| p == path && h == hash);
        if !same {
            changed.push(*path);
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_people_on_one_branch_share_the_layer() {
        let left = layer_key("shop", "feature", "abc");
        let right = layer_key("shop", "feature", "abc");
        assert_eq!(left, right);
        assert_ne!(left, layer_key("shop", "other", "abc"));
    }

    #[test]
    fn layer_keeps_only_changed_paths() {
        let base = [("a.bsl", "1"), ("b.bsl", "2")];
        let head = [("a.bsl", "1"), ("b.bsl", "9")];
        assert_eq!(delta(&base, &head), ["b.bsl"]);
    }
}
