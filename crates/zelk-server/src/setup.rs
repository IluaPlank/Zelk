//! Установка клиента и пакет «всё на одной машине».

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientProfile {
    pub server_url: String,
    pub mcp_port: u16,
    pub needs_local_database: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SensitiveProfile {
    pub bind: String,
    pub keep_versions: u32,
    pub shared_buffers: String,
    pub same_directory: bool,
}

pub fn client_profile(server_url: &str, mcp_port: u16) -> ClientProfile {
    ClientProfile { server_url: server_url.to_string(), mcp_port, needs_local_database: false }
}

pub fn sensitive_profile() -> SensitiveProfile {
    SensitiveProfile {
        bind: "127.0.0.1".into(),
        keep_versions: 3,
        shared_buffers: "128MB".into(),
        same_directory: true,
    }
}

/// Четвёртая версия снимает самую старую незакреплённую.
pub fn retain(versions: &[u32], pinned: &[u32], keep: u32) -> Vec<u32> {
    let mut kept: Vec<u32> = versions.iter().copied().filter(|v| pinned.contains(v)).collect();
    for version in versions.iter().rev() {
        if kept.len() as u32 >= keep {
            break;
        }
        if !kept.contains(version) {
            kept.push(*version);
        }
    }
    kept.sort_unstable();
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_does_not_bring_a_database_and_sensitive_stays_on_loopback() {
        let client = client_profile("https://zelk.example", 9021);
        assert!(!client.needs_local_database);
        let local = sensitive_profile();
        assert_eq!(local.bind, "127.0.0.1");
        assert_eq!(local.keep_versions, 3);
        assert!(local.same_directory);
        let kept = retain(&[1, 2, 3, 4], &[1], 3);
        assert_eq!(kept, vec![1, 3, 4]);
    }
}
