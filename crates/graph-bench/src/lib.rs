//! Метрики определений и вызовов на размеченных фикстурах (Этап 7, раздел 5).

use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Score {
    pub expected: usize,
    pub actual: usize,
    pub hit: usize,
}

impl Score {
    pub fn precision(self) -> f64 {
        if self.actual == 0 { 1.0 } else { self.hit as f64 / self.actual as f64 }
    }

    pub fn recall(self) -> f64 {
        if self.expected == 0 { 1.0 } else { self.hit as f64 / self.expected as f64 }
    }
}

pub fn score(expected: &HashSet<String>, actual: &HashSet<String>) -> Score {
    let hit = expected.intersection(actual).count();
    Score { expected: expected.len(), actual: actual.len(), hit }
}

#[cfg(test)]
mod tests {
    use super::*;
    use extractors::semantic::{self, LinkGroup, LinkInput};
    use extractors::{GroupFile, ProjectLayout, adapters};
    use std::path::Path;

    #[test]
    fn python_syntax_basic_matches_hand_labels() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/python_small");
        let mut files = Vec::new();
        for entry in walk(&root) {
            let rel = entry.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
            files.push(rel);
        }
        files.sort();
        let read_root = root.clone();
        let read = move |p: &str| std::fs::read(read_root.join(p)).ok();
        let layout = ProjectLayout { files: &files, read: &read };
        let adapters = adapters();
        let py = adapters.iter().find(|a| a.manifest().name == "python").unwrap();
        let cus = py.detect_compilation_units(&layout);
        assert_eq!(cus.len(), 1);
        let mut groups = Vec::new();
        let mut bounds = Vec::new();
        for rel in files.iter().filter(|f| f.ends_with(".py")) {
            let bytes = std::fs::read(root.join(rel)).unwrap();
            let parsed = py.parse_syntax("python", &bytes);
            let artifact = parsed.artifact.unwrap();
            bounds.push((rel.clone(), artifact));
        }
        let bound_refs: Vec<_> = bounds
            .iter()
            .map(|(rel, artifact)| (rel.clone(), py.bind_group(&cus[0], rel, &[GroupFile { path: rel, format: "python", artifact: Some(artifact) }])))
            .collect();
        for (rel, bound) in &bound_refs {
            groups.push(LinkGroup { cu: 0, key: rel, files: std::slice::from_ref(rel), bound });
        }
        let platform = extractors::platform::PlatformIndex::default();
        let input = LinkInput { cus: &cus, groups: &groups, platform: &platform, scip: &[] };
        let out = semantic::link(&input);
        let actual: HashSet<String> = out
            .edges
            .iter()
            .filter(|e| matches!(e.edge_kind, "CALLS" | "INSTANTIATES" | "INHERITS" | "IMPORTS"))
            .map(|e| {
                let src = &groups[e.src.group as usize].bound.symbols[e.src.symbol as usize].fqn;
                let dst = &groups[e.dst.group as usize].bound.symbols[e.dst.symbol as usize].fqn;
                format!("{} {src} {dst}", e.edge_kind)
            })
            .collect();
        let expected: HashSet<String> = [
            "CALLS shop.models.Order.total shop.models.Order.discount",
            "INHERITS shop.models.SpecialOrder shop.models.Order",
            "IMPORTS shop.service shop.models.Order",
            "INSTANTIATES shop.service.place shop.models.Order",
            "CALLS shop.service.place shop.service.notify",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        let score = score(&expected, &actual);
        assert_eq!(score.recall(), 1.0, "recall {:.3}, не хватает {:?}", score.recall(), expected.difference(&actual).collect::<Vec<_>>());
        assert_eq!(score.precision(), 1.0, "precision {:.3}, лишние {:?}", score.precision(), actual.difference(&expected).collect::<Vec<_>>());
    }

    fn walk(root: &Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for entry in rd.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    out.push(path);
                }
            }
        }
        out
    }
}
