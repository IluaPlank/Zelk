//! Серверные правила Zelk 2.0, которые проверяются без панели 1.x.
//! Индексация каталога по-прежнему идёт через `graph-indexer`.

pub mod auth;
pub mod desktop;
pub mod dossier;
pub mod gitlab;
pub mod language;
pub mod layer;
pub mod mcp;
pub mod pgadmin;
pub mod setup;
pub mod source;
pub mod storage;

pub use auth::{allow, Access, Role};
pub use dossier::{brief, Dossier};
pub use gitlab::{Inbox, Mirror, SecretStore, Webhook};
pub use language::{link_step, SemanticStatus};
pub use layer::layer_key;
pub use mcp::{authorize, freshness, jail, over_budget, read_share, summarize, Freshness};
pub use pgadmin::{decide_write, TableClass};
pub use setup::{client_profile, sensitive_profile};
pub use source::DirectorySource;
pub use storage::plan_groups;
