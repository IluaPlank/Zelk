//! Синтаксический артефакт (контекстно-независимые факты, кэшируется в `parse_artifacts`)
//! и результат привязки (`bind`) к пути и единице компиляции.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Результат `parse_syntax`. Зависит только от байтов файла, формата и версии грамматики.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SyntaxArtifact {
    Code(CodeArtifact),
    OnecMetadata(MetaArtifact),
    OnecForm(FormArtifact),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParseStatus {
    Ok,
    SyntaxError,
    Unsupported,
}

impl ParseStatus {
    pub fn code(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::SyntaxError => "syntax_error",
            Self::Unsupported => "unsupported",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParseOutcome {
    pub status: ParseStatus,
    pub error: Option<String>,
    pub artifact: Option<SyntaxArtifact>,
}

/// Модуль кода (BSL, Python): объявления с локальными именами и сырые обращения.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CodeArtifact {
    pub decls: Vec<CodeDecl>,
    pub refs: Vec<CodeRef>,
    pub line_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CodeDecl {
    pub name: String,
    pub kind: String,
    pub subkind: String,
    /// Индекс объемлющего объявления в `decls`; `None` — уровень модуля.
    pub parent: Option<usize>,
    pub span: Span,
    pub signature: Option<String>,
    pub doc_comment: Option<String>,
    pub is_exported: bool,
    pub body_hash: Option<String>,
    pub fingerprint: Option<String>,
    /// Имена из тела, которых нет в имени символа. Попадают в поиск, в карточку символа не выводятся.
    #[serde(default)]
    pub search_extra: String,
    pub attributes: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub start_line: u32,
    pub start_col: u32,
    pub end_line: u32,
    pub end_col: u32,
}

impl Span {
    pub fn line(line: u32) -> Self {
        Self { start_line: line, start_col: 1, end_line: line, end_col: 1 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RefKind {
    /// Вызов: `Имя(...)`, `Модуль.Метод(...)`, `obj.method()`.
    Call,
    /// `Новый Тип(...)` / конструктор по имени класса.
    New,
    /// Обращение к объекту метаданных через менеджер: `Справочники.Номенклатура`.
    MetadataRef,
    /// `Движения.<Регистр>` в модуле документа.
    RecordSetWrite,
    /// Таблица в тексте запроса: `Справочник.Номенклатура`.
    QueryTable,
    /// Поле литерала: `raw` = `Документ.Заказ\tНоменклатура`.
    QueryField,
    /// Колонка временной таблицы: тот же `raw`, источник — символ `query_column`.
    QueryColumnType,
    /// Прямое присваивание поля. Доказательство — JSON в `note`.
    TypeFlow,
    /// Текст запроса собран не одним литералом, поля не выводятся.
    DynamicQuery,
    /// `Вычислить`, `Выполнить`, `ОбщегоНазначения.ОбщийМодуль("…").Метод()`.
    Dynamic,
    /// `&Перед("Метод")` / `&После` / `&Вместо` / `&ИзменениеИКонтроль`.
    ExtensionIntercept,
    Import,
    BaseClass,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CodeRef {
    pub kind: RefKind,
    /// Как написано в коде, без аргументов: `ПродажиСервер.РассчитатьСкидку`.
    pub raw: String,
    /// Индекс объявления, внутри которого обращение; `None` — тело модуля.
    pub in_decl: Option<usize>,
    pub line: u32,
    pub col: u32,
    pub snippet: String,
    /// Первый сегмент — локальная переменная или параметр (тип не выведен).
    pub receiver_is_local: bool,
    /// Получатель — выражение (вызов, индекс), а не цепочка имён.
    pub receiver_is_complex: bool,
    /// JSON доказательства для поля запроса и переноса типа. Старый кэш разбора его не содержит.
    #[serde(default)]
    pub note: Option<String>,
}

/// Описание объекта метаданных 1С (`<Тип>/<Имя>.xml`, `Configuration.xml`, `Forms/<Форма>.xml`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MetaArtifact {
    /// Корневой элемент: `Configuration`, `Document`, `CommonModule`, `Form`, …
    pub root_type: String,
    /// `items[0]` — сам объект, далее вложенные элементы (реквизиты, табличные части, команды…).
    pub items: Vec<MetaItem>,
    pub refs: Vec<MetaRef>,
    /// `Configuration.xml → ChildObjects`, `Subsystem → Content`: (тип, имя, строка).
    pub child_objects: Vec<(String, String, u32)>,
    pub line_count: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MetaItem {
    /// `Attribute`, `TabularSection`, `Dimension`, `Resource`, `EnumValue`, `Command`, …
    pub element: String,
    pub name: String,
    pub uuid: Option<String>,
    pub synonym: Option<String>,
    pub comment: Option<String>,
    pub parent: Option<usize>,
    pub span: Span,
    pub body_hash: String,
    /// Выбранные свойства (`CompatibilityMode`, `Global`, `Server`, `ObjectBelonging`, …).
    pub props: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MetaRelation {
    /// `<v8:Type>cfg:CatalogRef.Валюты</v8:Type>` у реквизита / определяемого типа.
    HasType,
    RegisterRecords,
    SubscriptionSource,
    SubscriptionHandler,
    ScheduledJobHandler,
    /// Обработчик метода HTTP-сервиса / операции Web-сервиса в модуле сервиса.
    ServiceHandler,
    /// Право роли на объект (`Rights.xml` / `Rights.rights`), имя права — в `MetaRef.detail`.
    Grants,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetaRef {
    pub item: usize,
    pub relation: MetaRelation,
    pub target: String,
    pub line: u32,
    /// Имя права для `Grants` (`Read`, `Insert`, …).
    #[serde(default)]
    pub detail: Option<String>,
}

/// Управляемая форма (`Ext/Form.xml`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FormArtifact {
    /// `items[0]` — сама форма.
    pub items: Vec<FormItem>,
    pub handlers: Vec<FormHandler>,
    pub line_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FormItemKind {
    Form,
    Attribute,
    Parameter,
    Command,
    Element,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormItem {
    pub kind: FormItemKind,
    pub name: String,
    /// Тег элемента управления (`InputField`, `Button`, `Table`…).
    pub tag: String,
    pub span: Span,
    pub body_hash: String,
    pub is_main: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormHandler {
    pub item: usize,
    /// Событие (`OnOpen`, `Click`) или `Action` у команды.
    pub event: String,
    pub procedure: String,
    pub line: u32,
}

// ---------------------------------------------------------------------------
// Результат привязки (bind): семантический экземпляр версии, ещё без id БД.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct BoundSymbol {
    pub parent: Option<usize>,
    /// Индекс файла внутри группы (основное объявление).
    pub file: usize,
    pub implementation_file: Option<usize>,
    pub symbol_key: String,
    pub name: String,
    pub fqn: String,
    pub kind: String,
    pub subkind: String,
    pub span: Span,
    pub signature: Option<String>,
    pub doc_comment: Option<String>,
    pub is_exported: bool,
    pub body_hash: Option<String>,
    pub fingerprint: Option<String>,
    pub hash_scheme: String,
    pub attributes: serde_json::Value,
    pub search_tokens: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclarationRole {
    Primary,
    Partial,
    Metadata,
    Implementation,
    FormLayout,
}

impl DeclarationRole {
    pub fn code(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Partial => "partial",
            Self::Metadata => "metadata",
            Self::Implementation => "implementation",
            Self::FormLayout => "form_layout",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoundDeclaration {
    pub symbol: usize,
    pub file: usize,
    pub role: DeclarationRole,
    pub span: Span,
    pub body_hash: Option<String>,
}

/// Подсказка резолверу о виде обращения (не хранится в БД).
#[derive(Debug, Clone, PartialEq)]
pub enum OccurrenceHint {
    Code { kind: RefKind, receiver_is_local: bool, receiver_is_complex: bool },
    FormHandler,
    SubscriptionHandler,
    ScheduledJobHandler,
    ServiceHandler,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoundOccurrence {
    pub src: usize,
    /// Модуль, в контексте которого разрешается обращение (1С); для Python — символ модуля файла.
    pub scope: Option<usize>,
    pub file: usize,
    pub raw: String,
    pub expected_edge_kind: String,
    pub line: u32,
    pub col: u32,
    pub snippet: Option<String>,
    pub hint: OccurrenceHint,
    pub note: Option<String>,
}

/// Связь из метаданных без места вызова в коде (тип реквизита, движения, состав подсистемы).
#[derive(Debug, Clone, PartialEq)]
pub struct BoundRelation {
    pub src: usize,
    pub file: usize,
    pub line: u32,
    pub edge_kind: String,
    pub target: RelationTarget,
    /// Дополнительное доказательство: имя права у `1c:GRANTS`.
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RelationTarget {
    /// Объект метаданных по английскому имени типа (`Catalog`, `Document`) и имени.
    MetaObject { type_en: String, name: String },
    /// Тот же объект основной конфигурации (заимствование в расширении).
    AdoptedBase { type_en: String, name: String },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BoundGroup {
    pub symbols: Vec<BoundSymbol>,
    pub declarations: Vec<BoundDeclaration>,
    pub occurrences: Vec<BoundOccurrence>,
    pub relations: Vec<BoundRelation>,
}
