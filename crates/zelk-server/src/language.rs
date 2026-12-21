//! Статус семантики и связь шага Vanessa с процедурой BSL.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemanticStatus {
    Complete,
    Partial,
    Failed,
    Unavailable,
    Skipped,
}

pub fn status_for_tool(tool_present: bool, enabled: bool) -> SemanticStatus {
    if !enabled {
        SemanticStatus::Skipped
    } else if !tool_present {
        SemanticStatus::Unavailable
    } else {
        SemanticStatus::Complete
    }
}

/// Имя шага без кавычек сопоставляется с процедурой, если она объявлена.
pub fn link_step(step: &str, procedures: &[String]) -> Option<String> {
    procedures.iter().find(|proc| step.contains(proc.as_str())).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_indexer_does_not_fail_the_snapshot() {
        assert_eq!(status_for_tool(false, true), SemanticStatus::Unavailable);
        assert_eq!(status_for_tool(true, false), SemanticStatus::Skipped);
    }

    #[test]
    fn vanessa_step_links_to_a_procedure() {
        let procs = vec!["РассчитатьСкидку".into(), "ПередЗаписью".into()];
        assert_eq!(link_step("И я вызываю \"РассчитатьСкидку\"", &procs).as_deref(), Some("РассчитатьСкидку"));
    }
}
