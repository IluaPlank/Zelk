//! Версия ссылается на неизменённые группы и копирует только изменившиеся.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupPlan {
    pub key: String,
    pub referenced: bool,
}

pub fn plan_groups(previous: &[(&str, &str)], next: &[(&str, &str)]) -> Vec<GroupPlan> {
    next.iter()
        .map(|(key, hash)| {
            let referenced = previous.iter().any(|(prev, prev_hash)| prev == key && prev_hash == hash);
            GroupPlan { key: (*key).to_string(), referenced }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_group_is_a_reference() {
        let previous = [("shop", "aaa"), ("pay", "bbb")];
        let next = [("shop", "aaa"), ("pay", "ccc")];
        let plan = plan_groups(&previous, &next);
        assert!(plan.iter().any(|g| g.key == "shop" && g.referenced));
        assert!(plan.iter().any(|g| g.key == "pay" && !g.referenced));
    }
}
