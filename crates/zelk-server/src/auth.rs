//! Пользователь, роль и право на проект. Токены независимы: выпуск нового не гасит остальные.

use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Admin,
    Developer,
    ReadOnly,
}

#[derive(Debug, Clone)]
pub struct Access {
    pub user: String,
    pub role: Role,
    pub projects: Vec<Uuid>,
    pub revoked: bool,
}

pub fn allow(access: &Access, project: Uuid, write: bool) -> bool {
    if access.revoked {
        return false;
    }
    if !access.projects.contains(&project) && access.role != Role::Admin {
        return false;
    }
    if write {
        matches!(access.role, Role::Admin | Role::Developer)
    } else {
        true
    }
}

/// Новый токен добавляется к списку, прежние не помечаются отозванными.
pub fn issue_alongside(existing: &[String], fresh: String) -> Vec<String> {
    let mut all = existing.to_vec();
    all.push(fresh);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revoked_token_is_refused_and_foreign_project_is_hidden() {
        let project = Uuid::new_v4();
        let other = Uuid::new_v4();
        let dev = Access {
            user: "dev".into(),
            role: Role::Developer,
            projects: vec![project],
            revoked: false,
        };
        assert!(allow(&dev, project, true));
        assert!(!allow(&dev, other, false));
        let mut dead = dev.clone();
        dead.revoked = true;
        assert!(!allow(&dead, project, false));
        let reader = Access { role: Role::ReadOnly, ..dev };
        assert!(allow(&reader, project, false));
        assert!(!allow(&reader, project, true));
    }

    #[test]
    fn second_token_keeps_the_first() {
        let live = issue_alongside(&["a".into()], "b".into());
        assert_eq!(live, ["a", "b"]);
    }
}
