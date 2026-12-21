//! Каталог фраз панели, MCP, индексации и установщика.
//! Явный `ru`/`en` важнее языка интерфейса системы. Нет английского ключа — берётся русский.

use fluent_bundle::concurrent::FluentBundle;
use fluent_bundle::{FluentArgs, FluentError, FluentResource};
pub use fluent_bundle::FluentValue;
#[cfg(test)]
use fluent_syntax::ast::Entry;
use fluent_syntax::parser::ParserError;
use std::borrow::Cow;
use std::sync::OnceLock;
use unic_langid::LanguageIdentifier;

const RU: &str = include_str!("../locales/ru.ftl");
const EN: &str = include_str!("../locales/en.ftl");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Ru,
    En,
}

impl Default for Lang {
    fn default() -> Self {
        Lang::Ru
    }
}

impl Lang {
    pub fn as_str(self) -> &'static str {
        match self {
            Lang::Ru => "ru",
            Lang::En => "en",
        }
    }
}

impl std::fmt::Display for Lang {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `ru` и `ru-RU` — русский, любая другая метка — английский.
pub fn lang_from_tag(tag: &str) -> Lang {
    let primary = tag.trim().split(['-', '_']).next().unwrap_or("");
    if primary.eq_ignore_ascii_case("ru") { Lang::Ru } else { Lang::En }
}

/// Язык интерфейса системы, не региональный формат даты и чисел.
pub fn system_lang() -> Lang {
    lang_from_tag(&system_tag())
}

/// Пустое, отсутствующее и неизвестное значение следуют за системой.
/// `ru` и `en` — явный выбор.
pub fn resolve(explicit: Option<&str>) -> Lang {
    match explicit.map(str::trim).filter(|value| !value.is_empty()) {
        Some("ru") => Lang::Ru,
        Some("en") => Lang::En,
        _ => system_lang(),
    }
}

pub fn reply_line(lang: Lang) -> Option<&'static str> {
    match lang {
        Lang::Ru => Some("Отвечай пользователю по-русски."),
        Lang::En => None,
    }
}

/// Процедура для агента всегда на английском. `lang` добавляет только строку про ответ человеку.
pub fn agent_rules(lang: Lang, stacks: &[String]) -> String {
    let prose = Lang::En;
    let mut text = format!("---\ndescription: {}\nalwaysApply: true\n---\n\n# {}\n\n{}\n\n{}\n\n", t(prose, "mcp.rules.description"), t(prose, "brand"), t(prose, "mcp.rules.intro"), t(prose, "mcp.rules.guard"));
    for id in [
        "mcp.rules.code",
        "mcp.rules.batch",
        "mcp.rules.source",
        "mcp.rules.fresh",
        "mcp.rules.empty",
        "mcp.rules.cut",
        "mcp.rules.brief",
        "mcp.rules.claims",
        "mcp.rules.pages",
        "mcp.rules.heuristic",
        "mcp.rules.partial",
        "mcp.rules.audit",
        "mcp.rules.cursor",
    ] {
        text.push_str("- ");
        text.push_str(&t(prose, id));
        text.push('\n');
    }
    if stacks.iter().any(|stack| stack == "1c") {
        text.push_str(&format!("\n# {}\n\n", t(prose, "mcp.rules.onec-title")));
        for id in ["mcp.rules.onec-meta", "mcp.rules.onec-query", "mcp.rules.onec-registers", "mcp.rules.onec-triggers", "mcp.rules.onec-sdk", "mcp.rules.onec-diagnostics", "mcp.rules.onec-hover", "mcp.rules.onec-actions", "mcp.rules.onec-signature"] {
            text.push_str("- ");
            text.push_str(&t(prose, id));
            text.push('\n');
        }
    }
    for stack in ["python", "go", "csharp", "rust", "java"] {
        if stacks.iter().any(|item| item == stack) {
            text.push_str(&format!("\n# {stack}\n\n"));
            for id in ["mcp.rules.lang-fqn", "mcp.rules.lang-impl", "mcp.rules.lang-sem"] {
                text.push_str("- ");
                text.push_str(&t(prose, id));
                text.push('\n');
            }
        }
    }
    if let Some(line) = reply_line(lang) {
        text.push('\n');
        text.push_str(line);
        text.push('\n');
    }
    text
}

pub fn t(lang: Lang, id: &str) -> String {
    tf(lang, id, &[])
}

pub fn tf<'a>(lang: Lang, id: &str, args: &[(&'a str, FluentValue<'a>)]) -> String {
    let (ru, en) = bundles();
    let primary = match lang {
        Lang::Ru => ru,
        Lang::En => en,
    };
    render(primary, ru, id, args).unwrap_or_else(|| id.to_string())
}

fn render<'a>(
    primary: &FluentBundle<FluentResource>,
    fallback: &FluentBundle<FluentResource>,
    id: &str,
    args: &[(&'a str, FluentValue<'a>)],
) -> Option<String> {
    format_in(primary, id, args).or_else(|| format_in(fallback, id, args))
}

fn format_in<'a>(bundle: &FluentBundle<FluentResource>, id: &str, args: &[(&'a str, FluentValue<'a>)]) -> Option<String> {
    let id = canonical(id);
    let message = bundle.get_message(id.as_ref())?;
    let pattern = message.value()?;
    let mut fluent_args = FluentArgs::new();
    for (name, value) in args {
        fluent_args.set(*name, copy_value(value));
    }
    let mut errors = Vec::new();
    let text = bundle.format_pattern(pattern, Some(&fluent_args), &mut errors);
    if errors.is_empty() { Some(text.into_owned()) } else { None }
}

/// В файлах Fluent точка в идентификаторе запрещена, в вызовах зоны пишутся через точку.
fn canonical(id: &str) -> Cow<'_, str> {
    if id.contains('.') { Cow::Owned(id.replace('.', "-")) } else { Cow::Borrowed(id) }
}

fn copy_value<'a>(value: &FluentValue<'a>) -> FluentValue<'a> {
    match value {
        FluentValue::String(text) => FluentValue::String(Cow::Owned(text.to_string())),
        FluentValue::Number(number) => FluentValue::Number(number.clone()),
        FluentValue::None => FluentValue::None,
        FluentValue::Error => FluentValue::Error,
        FluentValue::Custom(_) => FluentValue::None,
    }
}

fn bundles() -> &'static (FluentBundle<FluentResource>, FluentBundle<FluentResource>) {
    static BUNDLES: OnceLock<(FluentBundle<FluentResource>, FluentBundle<FluentResource>)> = OnceLock::new();
    BUNDLES.get_or_init(|| (load("ru", RU), load("en", EN)))
}

fn load(tag: &str, source: &str) -> FluentBundle<FluentResource> {
    let langid: LanguageIdentifier = tag.parse().expect("метка языка");
    let mut bundle = FluentBundle::new_concurrent(vec![langid]);
    bundle.set_use_isolating(false);
    let resource = FluentResource::try_new(source.to_string()).unwrap_or_else(|(_, errors)| {
        panic!("каталог {tag} не разобран: {}", parser_lines(&errors));
    });
    bundle.add_resource(resource).unwrap_or_else(|errors| {
        panic!("каталог {tag} не принят: {}", fluent_lines(&errors));
    });
    bundle
}

fn fluent_lines(errors: &[FluentError]) -> String {
    errors.iter().map(|error| error.to_string()).collect::<Vec<_>>().join("; ")
}

fn parser_lines(errors: &[ParserError]) -> String {
    errors.iter().map(|error| error.to_string()).collect::<Vec<_>>().join("; ")
}

#[cfg(test)]
fn message_ids(source: &str) -> Result<Vec<String>, String> {
    let resource = fluent_syntax::parser::parse(source).map_err(|(_, errors)| parser_lines(&errors))?;
    let mut ids = Vec::new();
    for entry in resource.body {
        match entry {
            Entry::Message(message) => ids.push(message.id.name.to_string()),
            Entry::Junk { content } => return Err(format!("обрывок каталога: {content}")),
            _ => {}
        }
    }
    ids.sort();
    let mut previous = "";
    for id in &ids {
        if id == previous {
            return Err(format!("повтор ключа {id}"));
        }
        previous = id;
    }
    Ok(ids)
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetUserDefaultUILanguage() -> u16;
}

#[cfg(windows)]
fn system_tag() -> String {
    let primary = unsafe { GetUserDefaultUILanguage() } & 0x3ff;
    if primary == 0x19 { "ru".to_string() } else { "en".to_string() }
}

#[cfg(not(windows))]
fn system_tag() -> String {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(key) {
            let value = value.trim();
            if !value.is_empty() && value != "C" && value != "POSIX" {
                return value.split('.').next().unwrap_or(value).to_string();
            }
        }
    }
    "en".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_ru_is_russian_and_the_rest_is_english() {
        assert_eq!(lang_from_tag("ru"), Lang::Ru);
        assert_eq!(lang_from_tag("ru-RU"), Lang::Ru);
        assert_eq!(lang_from_tag("ru_RU"), Lang::Ru);
        assert_eq!(lang_from_tag(" RU "), Lang::Ru);
        assert_eq!(lang_from_tag("en-US"), Lang::En);
        assert_eq!(lang_from_tag("de"), Lang::En);
        assert_eq!(lang_from_tag(""), Lang::En);
    }

    #[test]
    fn explicit_choice_beats_system_and_unknown_follows_it() {
        assert_eq!(resolve(Some("ru")), Lang::Ru);
        assert_eq!(resolve(Some("en")), Lang::En);
        assert_eq!(resolve(Some("  en  ")), Lang::En);
        assert_eq!(resolve(Some("")), system_lang());
        assert_eq!(resolve(None), system_lang());
        assert_eq!(resolve(Some("de")), system_lang());
    }

    #[test]
    fn catalogs_have_the_same_keys() {
        let ru = message_ids(RU).expect("ru.ftl");
        let en = message_ids(EN).expect("en.ftl");
        assert_eq!(ru, en);
        assert!(!ru.is_empty());
    }

    #[test]
    fn missing_english_key_uses_russian_and_unknown_key_is_the_id() {
        let ru = mini("ru", "only = Только русский\nshared = Общее { $n }\n");
        let en = mini("en", "shared = Shared { $n }\n");
        let args = [("n", FluentValue::from(2))];
        assert_eq!(render(&en, &ru, "only", &[]).as_deref(), Some("Только русский"));
        assert_eq!(render(&en, &ru, "shared", &args).as_deref(), Some("Shared 2"));
        assert_eq!(render(&en, &ru, "absent", &[]), None);
        assert_eq!(tf(Lang::En, "no-such-key", &[]), "no-such-key");
    }

    #[test]
    fn shipped_placeholder_formats() {
        let text = tf(Lang::Ru, "lang-label", &[]);
        assert_eq!(text, "Язык");
        assert_eq!(t(Lang::En, "lang-ru"), "Russian");
    }

    fn mini(tag: &str, source: &str) -> FluentBundle<FluentResource> {
        load(tag, source)
    }
}
