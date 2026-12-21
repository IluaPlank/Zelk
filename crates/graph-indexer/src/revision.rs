//! Ревизия исходников (`source_revisions`): git через командную строку, иначе `vcs_kind = 'none'`.

use graph_db::ingest::RevisionRow;
use std::path::Path;
use std::process::Command;

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(root).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `git merge-base HEAD <ветка>`.
pub fn merge_base(root: &Path, branch: &str) -> Option<String> {
    let commit = git(root, &["merge-base", "HEAD", branch])?;
    (!commit.is_empty()).then_some(commit)
}

/// `commit` — предок `HEAD`.
pub fn is_ancestor(root: &Path, commit: &str) -> bool {
    git(root, &["merge-base", "--is-ancestor", commit, "HEAD"]).is_some()
}

/// Каталог — рабочая копия git.
pub fn is_git(root: &Path) -> bool {
    git(root, &["rev-parse", "HEAD"]).is_some()
}

/// Снимок ревизии. `worktree_fingerprint` при грязном дереве дописывает индексатор
/// после хеширования файлов (Этап 3, раздел 4, шаг 1).
pub fn capture(root: &Path) -> RevisionRow {
    let Some(commit) = git(root, &["rev-parse", "HEAD"]) else {
        return RevisionRow { vcs_kind: "none".into(), ..RevisionRow::default() };
    };
    let parents = git(root, &["log", "-1", "--format=%P"])
        .map(|p| p.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default();
    let branch = git(root, &["rev-parse", "--abbrev-ref", "HEAD"]).filter(|b| b != "HEAD");
    let dirty = git(root, &["status", "--porcelain", "--untracked-files=normal"]).is_some_and(|s| !s.is_empty());
    RevisionRow {
        vcs_kind: "git".into(),
        commit_hash: Some(commit),
        parent_commit_hashes: parents,
        tree_hash: git(root, &["rev-parse", "HEAD^{tree}"]),
        branch_name: branch,
        dirty_worktree: dirty,
        worktree_fingerprint: None,
    }
}
