//! Шаблоны запросов из каталога `sql`. Место подстановки в файле пишется как `{{имя}}`.
//! Подставляются только фрагменты SQL и проверенные имена; значения идут параметрами `$n`.

/// Подставляет фрагменты в шаблон за один проход: текст подставленного значения повторно не разбирается.
/// Место без значения — ошибка в коде вызова.
pub(crate) fn fill(template: &str, parts: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len() + parts.iter().map(|(_, value)| value.len()).sum::<usize>());
    let mut rest = template;
    while let Some(open) = rest.find("{{") {
        let Some(close) = rest[open + 2..].find("}}") else { break };
        let name = &rest[open + 2..open + 2 + close];
        let value = parts.iter().find(|(key, _)| *key == name).map(|(_, value)| *value);
        assert!(value.is_some(), "в шаблоне нет значения для {{{{{name}}}}}");
        out.push_str(&rest[..open]);
        out.push_str(value.unwrap_or_default());
        rest = &rest[open + 2 + close + 2..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mark_is_replaced_once() {
        let sql = fill("SELECT {{columns}} FROM t WHERE x = '{}'::jsonb LIMIT {{limit}}", &[("columns", "a, b"), ("limit", "5")]);
        assert_eq!(sql, "SELECT a, b FROM t WHERE x = '{}'::jsonb LIMIT 5");
        let sql = fill("ALTER ROLE {{role}} PASSWORD {{password}}", &[("role", "r"), ("password", "'{{role}}'")]);
        assert_eq!(sql, "ALTER ROLE r PASSWORD '{{role}}'");
    }

    #[test]
    #[should_panic]
    fn missing_value_is_a_bug() {
        fill("SELECT {{columns}}", &[]);
    }
}
