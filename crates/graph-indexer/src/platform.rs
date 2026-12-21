//! Словарь платформы 1С: загрузка `.hbk` в `platform_symbols` и выбор версии под проект.

use anyhow::{Context, Result};
use extractors::platform::{PlatformIndex, PlatformRow};
use graph_db::Database;
use graph_db::ingest::{self, PlatformSymbolRow};
use hbk_platform::InstalledPlatform;

/// Читает `.hbk` установленной платформы и заменяет её словарь в БД. Возвращает число символов.
pub async fn load_hbk(db: &Database, platform: &InstalledPlatform) -> Result<u64> {
    let bin = platform.bin_dir.clone();
    let symbols = tokio::task::spawn_blocking(move || hbk_platform::read_platform(&bin))
        .await?
        .with_context(|| format!("чтение .hbk из {}", platform.bin_dir.display()))?;
    let rows: Vec<PlatformSymbolRow> = symbols
        .into_iter()
        .map(|s| PlatformSymbolRow {
            category: s.category.code().to_string(),
            name_ru: s.name_ru,
            name_en: s.name_en,
            owner_type_ru: s.owner_type_ru,
            signature_info: s.signature_info,
            available_contexts: s.available_contexts,
        })
        .collect();
    let mut client = db.writer().await?;
    Ok(ingest::replace_platform_symbols(&mut client, &platform.version, &rows).await?)
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct PlatformChoice {
    pub wanted: Option<String>,
    pub version: Option<String>,
    pub loaded_now: bool,
    pub symbols: usize,
    pub note: String,
}

fn same_branch(version: &str, wanted: &str) -> bool {
    version == wanted || version.starts_with(&format!("{wanted}."))
}

/// Подбирает словарь под версию из `CompatibilityMode`: загруженный той же ветки, иначе
/// загружает установленную платформу, иначе ближайший загруженный.
pub async fn resolve(db: &Database, wanted: Option<&str>, auto_load: bool) -> Result<(PlatformIndex, PlatformChoice)> {
    let client = db.writer().await?;
    let loaded: Vec<String> = ingest::platform_versions(&**client).await?.into_iter().map(|(v, _)| v).collect();
    drop(client);
    let mut choice = PlatformChoice { wanted: wanted.map(str::to_string), ..PlatformChoice::default() };

    let mut version = match wanted {
        Some(w) => hbk_platform::pick_version(&loaded, Some(w)).filter(|v| same_branch(v, w)).cloned(),
        None => hbk_platform::pick_version(&loaded, None).cloned(),
    };
    if version.is_none() && auto_load {
        let installed = hbk_platform::discover_installed();
        let names: Vec<String> = installed.iter().map(|p| p.version.clone()).collect();
        if let Some(pick) = hbk_platform::pick_version(&names, wanted) {
            let platform = installed.iter().find(|p| &p.version == pick).expect("версия из списка установленных");
            load_hbk(db, platform).await?;
            choice.loaded_now = true;
            version = Some(pick.clone());
        }
    }
    if version.is_none() {
        version = hbk_platform::pick_version(&loaded, wanted).cloned();
    }
    let Some(version) = version else {
        choice.note = "Словарь платформы не загружен и платформа 1С не найдена: обращения к платформе получат pending_semantic".into();
        return Ok((PlatformIndex::default(), choice));
    };
    let client = db.writer().await?;
    let names = ingest::platform_names(&**client, &version).await?;
    let index = PlatformIndex::from_rows(
        Some(version.clone()),
        names.iter().map(|(c, ru, en)| PlatformRow { category: c, name_ru: ru, name_en: en.as_deref() }),
    );
    choice.symbols = names.len();
    choice.note = match wanted {
        Some(w) if !same_branch(&version, w) => format!("Режим совместимости {w}: точного словаря нет, использован {version}"),
        _ => format!("Словарь {version}"),
    };
    choice.version = Some(version);
    Ok((index, choice))
}
