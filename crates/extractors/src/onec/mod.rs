//! Адаптер 1С для выгрузки Конфигуратора: `Configuration.xml` + каталоги типов метаданных.
//! Единица компиляции — основная конфигурация или расширение (`ConfigurationExtensionPurpose`).

pub mod bind;
pub mod bsl;
pub mod edt;
pub mod layout;
pub mod query;
pub mod xml;

use crate::model::FormArtifact;
use crate::*;
use serde_json::json;

pub const ADAPTER_NAME: &str = "onec";
pub const ADAPTER_VERSION: &str = "0.4.0";
pub const HASH_SCHEME_BSL: &str = "bsl-n1n2-v1";
pub const HASH_SCHEME_XML: &str = "onec-xml-n1-v1";

pub fn capabilities() -> serde_json::Value {
    json!({
        "definitions": "exact",
        "references": "heuristic",
        "calls": "mixed",
        "types": "inferred",
        "inheritance": "not_applicable",
        "overloads": "not_applicable",
        "build_context": "project_aware",
        "metadata_edges": "platform_specific",
        "dynamic_constructs": "flagged",
        "incremental_parse": "unsupported"
    })
}

pub struct OnecAdapter {
    manifest: AdapterManifest,
}

impl OnecAdapter {
    pub fn new() -> Self {
        Self {
            manifest: AdapterManifest {
                name: ADAPTER_NAME,
                version: ADAPTER_VERSION,
                component_kind: ComponentKind::Syntax,
                grammar_version: "tree-sitter-bsl-0.1.7+onec-xml-3",
                hash_scheme: HASH_SCHEME_BSL,
                ontology_version: ONTOLOGY_VERSION,
                capabilities: capabilities(),
            },
        }
    }
}

/// Путь внутри единицы, разобранный относительно объекта метаданных.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectPath {
    pub meta: &'static layout::MetaType,
    /// Имя объекта; у вложенных подсистем — через точку: `Продажи.Оптовые`.
    pub name: String,
    /// Остаток пути после каталога объекта; `""` — основной XML объекта.
    pub rel: String,
}

pub fn object_path(path: &str) -> Option<ObjectPath> {
    let segs: Vec<&str> = path.split('/').collect();
    let meta = layout::by_dir(segs.first()?)?;
    if meta.type_en == "Subsystem" {
        let mut names = Vec::new();
        let mut i = 0;
        while i + 1 < segs.len() && segs[i] == "Subsystems" {
            let seg = segs[i + 1];
            if i + 2 == segs.len() {
                let stem = seg.strip_suffix(".xml")?;
                names.push(stem.to_string());
                return Some(ObjectPath { meta, name: names.join("."), rel: String::new() });
            }
            names.push(seg.to_string());
            i += 2;
        }
        if names.is_empty() || i >= segs.len() {
            return None;
        }
        return Some(ObjectPath { meta, name: names.join("."), rel: segs[i..].join("/") });
    }
    match segs.len() {
        2 => {
            let stem = segs[1].strip_suffix(".xml").or_else(|| segs[1].strip_suffix(".mdo"))?;
            Some(ObjectPath { meta, name: stem.to_string(), rel: String::new() })
        }
        3 if segs[2].eq_ignore_ascii_case(&format!("{}.mdo", segs[1])) => {
            Some(ObjectPath { meta, name: segs[1].to_string(), rel: String::new() })
        }
        n if n >= 3 => Some(ObjectPath { meta, name: segs[1].to_string(), rel: segs[2..].join("/") }),
        _ => None,
    }
}

fn extension(path: &str) -> &str {
    path.rsplit_once('.').map_or("", |(_, e)| e)
}

fn plain_format(path: &str) -> &'static str {
    match extension(path).to_ascii_lowercase().as_str() {
        "xml" => "xml",
        "bin" => "bin",
        "html" | "htm" => "html",
        "txt" => "txt",
        _ => "other",
    }
}

/// Файл внутри объекта или корня конфигурации → (формат, роль, разбирать ли).
fn classify_rel(rel: &str) -> (&'static str, &'static str, bool) {
    let segs: Vec<&str> = rel.split('/').collect();
    if rel.is_empty() {
        return ("onec_xml", "metadata_xml", true);
    }
    if rel.ends_with(".bsl") {
        return ("bsl", "source", true);
    }
    if segs.len() == 2 && matches!(segs[0], "Forms" | "Templates" | "Commands") && rel.ends_with(".xml") {
        return ("onec_xml", "metadata_xml", true);
    }
    if rel.ends_with("Ext/Form.xml") || rel.ends_with("Form.form") {
        return ("onec_form", "form_data", true);
    }
    if rel == "Ext/Predefined.xml" || rel == "Predefined.xml" {
        return ("onec_predefined", "metadata_xml", true);
    }
    if rel == "Ext/Rights.xml" || rel == "Rights.rights" {
        return ("onec_rights", "metadata_xml", true);
    }
    if segs.first() == Some(&"Templates") || rel.starts_with("Ext/Template") {
        return (plain_format(rel), if rel.ends_with(".bin") { "template_bin" } else { "other" }, false);
    }
    (plain_format(rel), "other", false)
}

impl LanguageAdapter for OnecAdapter {
    fn manifest(&self) -> &AdapterManifest {
        &self.manifest
    }

    fn detect_compilation_units(&self, layout: &ProjectLayout) -> Vec<CompilationUnitSpec> {
        let mut roots: Vec<(&str, bool)> = layout
            .files
            .iter()
            .filter_map(|f| {
                if let Some(root) = f.strip_suffix("Configuration.xml") {
                    Some((root, false))
                } else {
                    f.strip_suffix("Configuration/Configuration.mdo").or_else(|| f.strip_suffix("Configuration.mdo")).map(|root| (root, true))
                }
            })
            .filter(|(root, _)| root.is_empty() || root.ends_with('/'))
            .collect();
        roots.sort_by_key(|(r, _)| (r.matches('/').count(), r.to_string()));

        let mut out = Vec::new();
        let mut main_key: Option<String> = None;
        for (root, edt) in roots {
            let file = if edt { format!("{root}Configuration/Configuration.mdo") } else { format!("{root}Configuration.xml") };
            let alt = format!("{root}Configuration.mdo");
            let bytes = (layout.read)(&file).or_else(|| (layout.read)(&alt));
            let Some(bytes) = bytes else { continue };
            let text = String::from_utf8_lossy(&bytes);
            let meta = if edt { edt::parse_mdo(&text) } else { xml::parse_metadata(&text) };
            let Ok(meta) = meta else { continue };
            if meta.root_type != "Configuration" {
                continue;
            }
            let item = &meta.items[0];
            let name = item.name.clone();
            let compat = item.props.get("CompatibilityMode").cloned();
            let purpose = item.props.get("ConfigurationExtensionPurpose").cloned();
            let is_extension = purpose.is_some();
            let cu_key = if is_extension {
                format!("1c:ext:{name}")
            } else if main_key.is_none() {
                "1c:main".to_string()
            } else {
                format!("1c:cfg:{name}")
            };
            let platform_version = compat.as_deref().and_then(hbk_version);
            let profile = json!({
                "kind": if is_extension { "extension" } else { "configuration" },
                "name": name,
                "synonym": item.synonym,
                "compatibility_mode": compat,
                "platform_version": platform_version,
                "extension_purpose": purpose,
                "name_prefix": item.props.get("NamePrefix"),
                "base_cu": if is_extension { main_key.clone() } else { None },
                "format": if edt { "edt" } else { "designer_xml" },
            });
            if !is_extension && main_key.is_none() {
                main_key = Some(cu_key.clone());
            }
            out.push(CompilationUnitSpec {
                cu_key,
                language: "1c",
                root: root.to_string(),
                build_profile: profile,
                adapter: ADAPTER_NAME,
                semantic_provider: crate::semantic::ONEC_NATIVE,
            });
        }
        // Расширения, найденные раньше основной конфигурации, получают её ключ задним числом.
        if let Some(main) = &main_key {
            for cu in &mut out {
                if cu.build_profile["kind"] == "extension" && cu.build_profile["base_cu"].is_null() {
                    cu.build_profile["base_cu"] = json!(main);
                }
            }
        }
        out
    }

    fn classify(&self, _cu: &CompilationUnitSpec, path: &str) -> Option<FileClass> {
        if path == "Configuration.xml" || path == "Configuration.mdo" || path == "Configuration/Configuration.mdo" {
            let format = if path.ends_with(".mdo") { "onec_mdo" } else { "onec_xml" };
            let role = if path.ends_with(".mdo") { "edt_mdo" } else { "metadata_xml" };
            return Some(FileClass { format, role, group: "Configuration".into(), parse: true });
        }
        if path == "ConfigDumpInfo.xml" {
            return Some(FileClass { format: "xml", role: "other", group: "ConfigDumpInfo".into(), parse: false });
        }
        if let Some(file) = path.strip_prefix("Ext/") {
            let (format, role, parse) = if layout::application_module(file).is_some() {
                ("bsl", "source", true)
            } else {
                (plain_format(path), "other", false)
            };
            return Some(FileClass { format, role, group: "Configuration".into(), parse });
        }
        let obj = object_path(path)?;
        let (format, role, parse) = classify_rel(&obj.rel);
        let (format, role) = if obj.rel.is_empty() && path.ends_with(".mdo") { ("onec_mdo", "edt_mdo") } else { (format, role) };
        Some(FileClass { format, role, group: format!("{}.{}", obj.meta.type_en, obj.name), parse })
    }

    fn parse_syntax(&self, format: &str, bytes: &[u8]) -> ParseOutcome {
        let text = || crate::tokens::decode_source(bytes);
        let from = |r: Result<SyntaxArtifact, String>| match r {
            Ok(a) => ParseOutcome { status: ParseStatus::Ok, error: None, artifact: Some(a) },
            Err(e) => ParseOutcome { status: ParseStatus::SyntaxError, error: Some(e), artifact: None },
        };
        match format {
            "bsl" => match bsl::parse_bsl(bytes) {
                Ok(m) => ParseOutcome {
                    status: if m.has_error { ParseStatus::SyntaxError } else { ParseStatus::Ok },
                    error: m.has_error.then(|| "tree-sitter-bsl: в модуле есть синтаксические ошибки".into()),
                    artifact: Some(SyntaxArtifact::Code(m.artifact)),
                },
                Err(e) => ParseOutcome { status: ParseStatus::SyntaxError, error: Some(e), artifact: None },
            },
            "onec_xml" => from(xml::parse_metadata(&text()).map(SyntaxArtifact::OnecMetadata)),
            "onec_mdo" => from(edt::parse_mdo(&text()).map(SyntaxArtifact::OnecMetadata)),
            "onec_form" => from(parse_form_any(&text()).map(SyntaxArtifact::OnecForm)),
            "onec_predefined" => from(xml::parse_predefined(&text()).map(SyntaxArtifact::OnecMetadata)),
            "onec_rights" => from(xml::parse_rights(&text()).map(SyntaxArtifact::OnecMetadata)),
            _ => ParseOutcome { status: ParseStatus::Unsupported, error: None, artifact: None },
        }
    }

    fn bind_group(&self, cu: &CompilationUnitSpec, group: &str, files: &[GroupFile]) -> BoundGroup {
        bind::bind_group(cu, group, files)
    }
}

fn parse_form_any(text: &str) -> Result<FormArtifact, String> {
    if text.contains("g5.1c.ru/v8/dt/form") || text.contains("<form:") {
        edt::parse_form(text)
    } else {
        xml::parse_form(text)
    }
}

/// `Version8_3_24` → `8.3.24`.
fn hbk_version(compat: &str) -> Option<String> {
    let rest = compat.strip_prefix("Version")?;
    let parts: Vec<&str> = rest.split('_').collect();
    (parts.len() >= 3 && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_digit()))).then(|| parts.join("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_paths() {
        let p = object_path("Documents/Заказ/Forms/ФормаДокумента/Ext/Form/Module.bsl").unwrap();
        assert_eq!((p.meta.type_en, p.name.as_str(), p.rel.as_str()), ("Document", "Заказ", "Forms/ФормаДокумента/Ext/Form/Module.bsl"));
        let p = object_path("Documents/Заказ.xml").unwrap();
        assert_eq!((p.name.as_str(), p.rel.as_str()), ("Заказ", ""));
        let p = object_path("Subsystems/Продажи/Subsystems/Опт.xml").unwrap();
        assert_eq!((p.name.as_str(), p.rel.as_str()), ("Продажи.Опт", ""));
        let p = object_path("Subsystems/Продажи/Ext/CommandInterface.xml").unwrap();
        assert_eq!((p.name.as_str(), p.rel.as_str()), ("Продажи", "Ext/CommandInterface.xml"));
        assert!(object_path("Unknown/X.xml").is_none());
    }

    #[test]
    fn classification() {
        let a = OnecAdapter::new();
        let cu = CompilationUnitSpec {
            cu_key: "1c:main".into(),
            language: "1c",
            root: String::new(),
            build_profile: json!({}),
            adapter: ADAPTER_NAME,
            semantic_provider: "onec-native",
        };
        let c = a.classify(&cu, "CommonModules/ОбщегоНазначения/Ext/Module.bsl").unwrap();
        assert_eq!((c.format, c.role, c.group.as_str(), c.parse), ("bsl", "source", "CommonModule.ОбщегоНазначения", true));
        let c = a.classify(&cu, "Documents/Заказ/Forms/Ф/Ext/Form.xml").unwrap();
        assert_eq!((c.format, c.role), ("onec_form", "form_data"));
        let c = a.classify(&cu, "Documents/Заказ/Заказ.mdo").unwrap();
        assert_eq!((c.format, c.role, c.group.as_str()), ("onec_mdo", "edt_mdo", "Document.Заказ"));
        let c = a.classify(&cu, "Roles/Менеджер/Rights.rights").unwrap();
        assert_eq!((c.format, c.group.as_str()), ("onec_rights", "Role.Менеджер"));
        let c = a.classify(&cu, "Reports/Р/Templates/Схема/Ext/Template.xml").unwrap();
        assert!(!c.parse);
        let c = a.classify(&cu, "Ext/ManagedApplicationModule.bsl").unwrap();
        assert_eq!(c.group, "Configuration");
        assert_eq!(hbk_version("Version8_3_27").as_deref(), Some("8.3.27"));
    }
}
