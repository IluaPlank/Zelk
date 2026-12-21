//! Источник «каталог»: чтение файлов через один интерфейс.

use std::path::{Path, PathBuf};

pub trait SourceProvider {
    fn files(&self) -> Result<Vec<PathBuf>, String>;
}

pub struct DirectorySource {
    pub root: PathBuf,
}

impl SourceProvider for DirectorySource {
    fn files(&self) -> Result<Vec<PathBuf>, String> {
        let mut out = Vec::new();
        walk(&self.root, &mut out)?;
        out.sort();
        Ok(out)
    }
}

/// Ссылки (симлинки и точки соединения Windows) не разыменовываются и в список не попадают:
/// иначе обход уходит за корень проекта или зацикливается.
fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            walk(&entry.path(), out)?;
        } else if kind.is_file() {
            out.push(entry.path());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_lists_the_same_files_as_a_walk() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/python_small");
        let listed = DirectorySource { root: root.clone() }.files().unwrap();
        assert!(listed.iter().any(|p| p.ends_with("shop/service.py")));
        assert!(listed.len() >= 3);
    }

    #[cfg(unix)]
    #[test]
    fn links_outside_the_root_are_not_followed() {
        let base = std::env::temp_dir().join(format!("zelk-source-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("own.py"), "x = 1\n").unwrap();
        std::fs::write(outside.join("secret.py"), "y = 2\n").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linked_dir")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.py"), root.join("linked.py")).unwrap();
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
        let listed = DirectorySource { root: root.clone() }.files().unwrap();
        assert_eq!(listed, vec![root.join("own.py")]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn junctions_outside_the_root_are_not_followed() {
        let base = std::env::temp_dir().join(format!("zelk-source-junction-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("own.py"), "x = 1\n").unwrap();
        std::fs::write(outside.join("secret.py"), "y = 2\n").unwrap();
        let made = std::process::Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(root.join("linked_dir"))
            .arg(&outside)
            .output()
            .unwrap();
        assert!(made.status.success());
        let listed = DirectorySource { root: root.clone() }.files().unwrap();
        assert_eq!(listed, vec![root.join("own.py")]);
        let _ = std::fs::remove_dir(root.join("linked_dir"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
