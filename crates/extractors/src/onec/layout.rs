//! Раскладка выгрузки Конфигуратора: каталог → тип метаданных, подтип и русские имена.

#[derive(Debug, PartialEq, Eq)]
pub struct MetaType {
    pub dir: &'static str,
    pub type_en: &'static str,
    pub kind: &'static str,
    pub subkind: &'static str,
    /// Канонический русский тип для `FQN`: `Документ.ЗаказКлиента`.
    pub ru: &'static str,
    /// Менеджер в коде: `Документы.ЗаказКлиента` / `Documents.ЗаказКлиента`.
    pub collection_ru: Option<&'static str>,
    pub collection_en: Option<&'static str>,
}

const fn t(
    dir: &'static str,
    type_en: &'static str,
    kind: &'static str,
    subkind: &'static str,
    ru: &'static str,
    collection_ru: Option<&'static str>,
    collection_en: Option<&'static str>,
) -> MetaType {
    MetaType { dir, type_en, kind, subkind, ru, collection_ru, collection_en }
}

const MO: &str = "metadata_object";

pub static META_TYPES: &[MetaType] = &[
    t("Catalogs", "Catalog", MO, "Catalog", "Справочник", Some("Справочники"), Some("Catalogs")),
    t("Documents", "Document", MO, "Document", "Документ", Some("Документы"), Some("Documents")),
    t("DocumentNumerators", "DocumentNumerator", MO, "DocumentNumerator", "НумераторДокументов", None, None),
    t("Sequences", "Sequence", MO, "Sequence", "Последовательность", Some("Последовательности"), Some("Sequences")),
    t("DocumentJournals", "DocumentJournal", MO, "DocumentJournal", "ЖурналДокументов", Some("ЖурналыДокументов"), Some("DocumentJournals")),
    t("Enums", "Enum", MO, "Enum", "Перечисление", Some("Перечисления"), Some("Enums")),
    t("InformationRegisters", "InformationRegister", MO, "InformationRegister", "РегистрСведений", Some("РегистрыСведений"), Some("InformationRegisters")),
    t("AccumulationRegisters", "AccumulationRegister", MO, "AccumulationRegister", "РегистрНакопления", Some("РегистрыНакопления"), Some("AccumulationRegisters")),
    t("AccountingRegisters", "AccountingRegister", MO, "AccountingRegister", "РегистрБухгалтерии", Some("РегистрыБухгалтерии"), Some("AccountingRegisters")),
    t("CalculationRegisters", "CalculationRegister", MO, "CalculationRegister", "РегистрРасчета", Some("РегистрыРасчета"), Some("CalculationRegisters")),
    t("ChartsOfCharacteristicTypes", "ChartOfCharacteristicTypes", MO, "ChartOfCharacteristicTypes", "ПланВидовХарактеристик", Some("ПланыВидовХарактеристик"), Some("ChartsOfCharacteristicTypes")),
    t("ChartsOfAccounts", "ChartOfAccounts", MO, "ChartOfAccounts", "ПланСчетов", Some("ПланыСчетов"), Some("ChartsOfAccounts")),
    t("ChartsOfCalculationTypes", "ChartOfCalculationTypes", MO, "ChartOfCalculationTypes", "ПланВидовРасчета", Some("ПланыВидовРасчета"), Some("ChartsOfCalculationTypes")),
    t("BusinessProcesses", "BusinessProcess", MO, "BusinessProcess", "БизнесПроцесс", Some("БизнесПроцессы"), Some("BusinessProcesses")),
    t("Tasks", "Task", MO, "Task", "Задача", Some("Задачи"), Some("Tasks")),
    t("Reports", "Report", MO, "Report", "Отчет", Some("Отчеты"), Some("Reports")),
    t("DataProcessors", "DataProcessor", MO, "DataProcessor", "Обработка", Some("Обработки"), Some("DataProcessors")),
    t("CommonForms", "CommonForm", MO, "CommonForm", "ОбщаяФорма", None, None),
    t("CommonTemplates", "CommonTemplate", MO, "CommonTemplate", "ОбщийМакет", None, None),
    t("ExchangePlans", "ExchangePlan", MO, "ExchangePlan", "ПланОбмена", Some("ПланыОбмена"), Some("ExchangePlans")),
    t("HTTPServices", "HTTPService", MO, "HTTPService", "HTTPСервис", None, None),
    t("WebServices", "WebService", MO, "WebService", "WebСервис", None, None),
    t("WSReferences", "WSReference", MO, "WSReference", "WSСсылка", None, None),
    t("IntegrationServices", "IntegrationService", MO, "IntegrationService", "СервисИнтеграции", None, None),
    t("ExternalDataSources", "ExternalDataSource", MO, "ExternalDataSource", "ВнешнийИсточникДанных", Some("ВнешниеИсточникиДанных"), Some("ExternalDataSources")),
    t("Bots", "Bot", MO, "Bot", "Бот", None, None),
    t("EventSubscriptions", "EventSubscription", MO, "EventSubscription", "ПодпискаНаСобытие", None, None),
    t("ScheduledJobs", "ScheduledJob", MO, "ScheduledJob", "РегламентноеЗадание", None, None),
    t("FunctionalOptions", "FunctionalOption", MO, "FunctionalOption", "ФункциональнаяОпция", None, None),
    t("FunctionalOptionsParameters", "FunctionalOptionsParameter", MO, "FunctionalOptionsParameter", "ПараметрФункциональныхОпций", None, None),
    t("FilterCriteria", "FilterCriterion", MO, "FilterCriterion", "КритерийОтбора", Some("КритерииОтбора"), Some("FilterCriteria")),
    t("SettingsStorages", "SettingsStorage", MO, "SettingsStorage", "ХранилищеНастроек", Some("ХранилищаНастроек"), Some("SettingsStorages")),
    t("Roles", "Role", MO, "Role", "Роль", None, None),
    t("CommonCommands", "CommonCommand", MO, "CommonCommand", "ОбщаяКоманда", None, None),
    t("CommandGroups", "CommandGroup", MO, "CommandGroup", "ГруппаКоманд", None, None),
    t("CommonPictures", "CommonPicture", MO, "CommonPicture", "ОбщаяКартинка", None, None),
    t("StyleItems", "StyleItem", MO, "StyleItem", "ЭлементСтиля", None, None),
    t("Styles", "Style", MO, "Style", "Стиль", None, None),
    t("PaletteColors", "PaletteColor", MO, "PaletteColor", "ЦветПалитры", None, None),
    t("Languages", "Language", MO, "Language", "Язык", None, None),
    t("Constants", "Constant", "data", "constant_1c", "Константа", Some("Константы"), Some("Constants")),
    t("SessionParameters", "SessionParameter", "data", "session_parameter", "ПараметрСеанса", Some("ПараметрыСеанса"), Some("SessionParameters")),
    t("CommonAttributes", "CommonAttribute", "data", "common_attribute", "ОбщийРеквизит", None, None),
    t("DefinedTypes", "DefinedType", "type", "defined_type", "ОпределяемыйТип", None, None),
    t("XDTOPackages", "XDTOPackage", "type", "xdto_package", "ПакетXDTO", None, None),
    t("Subsystems", "Subsystem", "container", "subsystem", "Подсистема", None, None),
    t("CommonModules", "CommonModule", "module", "common_module", "ОбщийМодуль", None, None),
];

pub fn by_dir(dir: &str) -> Option<&'static MetaType> {
    META_TYPES.iter().find(|m| m.dir == dir)
}

pub fn by_type(type_en: &str) -> Option<&'static MetaType> {
    META_TYPES.iter().find(|m| m.type_en == type_en)
}

/// Тип по менеджеру в коде (`Справочники`, `Catalogs`), без учёта регистра.
pub fn by_collection(name: &str) -> Option<&'static MetaType> {
    let lower = name.to_lowercase();
    META_TYPES.iter().find(|m| {
        m.collection_ru.is_some_and(|c| c.to_lowercase() == lower)
            || m.collection_en.is_some_and(|c| c.to_lowercase() == lower)
    })
}

/// Тип в тексте запроса (`Справочник.Номенклатура`, `Catalog.Items`).
pub fn by_query_table(name: &str) -> Option<&'static MetaType> {
    let lower = name.to_lowercase();
    META_TYPES.iter().find(|m| m.ru.to_lowercase() == lower || m.type_en.to_lowercase() == lower)
}

pub struct ChildType {
    pub element: &'static str,
    pub kind: &'static str,
    pub subkind: &'static str,
    pub ru: &'static str,
}

const fn c(element: &'static str, kind: &'static str, subkind: &'static str, ru: &'static str) -> ChildType {
    ChildType { element, kind, subkind, ru }
}

/// Вложенные элементы `ChildObjects` объекта метаданных.
pub static CHILD_TYPES: &[ChildType] = &[
    c("Attribute", "data", "attribute", "Реквизит"),
    c("TabularSection", "data", "tabular_section", "ТабличнаяЧасть"),
    c("Dimension", "data", "dimension", "Измерение"),
    c("Resource", "data", "resource", "Ресурс"),
    c("EnumValue", "data", "enum_member", "Значение"),
    c("Column", "data", "column", "Графа"),
    c("AccountingFlag", "data", "accounting_flag", "ПризнакУчета"),
    c("ExtDimensionAccountingFlag", "data", "ext_dimension_accounting_flag", "ПризнакУчетаСубконто"),
    c("AddressingAttribute", "data", "addressing_attribute", "РеквизитАдресации"),
    c("Recalculation", "data", "recalculation", "Перерасчет"),
    c("Command", MO, "ObjectCommand", "Команда"),
    c("PredefinedItem", "data", "predefined_item", "Предопределенный"),
    c("URLTemplate", MO, "HTTPServiceURLTemplate", "ШаблонURL"),
    c("Method", MO, "HTTPServiceMethod", "Метод"),
    c("Operation", MO, "WebServiceOperation", "Операция"),
];

pub fn child_type(element: &str) -> Option<&'static ChildType> {
    CHILD_TYPES.iter().find(|c| c.element == element)
}

/// Файл модуля внутри `Ext/` объекта: имя файла → (подтип, сегмент `FQN`).
pub fn object_module(file: &str) -> Option<(&'static str, &'static str)> {
    Some(match file {
        "ObjectModule.bsl" => ("object_module", "МодульОбъекта"),
        "ManagerModule.bsl" => ("manager_module", "МодульМенеджера"),
        "RecordSetModule.bsl" => ("recordset_module", "МодульНабораЗаписей"),
        "ValueManagerModule.bsl" => ("value_manager_module", "МодульМенеджераЗначения"),
        _ => return None,
    })
}

/// Модули конфигурации в корневом `Ext/`.
pub fn application_module(file: &str) -> Option<(&'static str, &'static str)> {
    Some(match file {
        "ManagedApplicationModule.bsl" => ("managed_application_module", "МодульУправляемогоПриложения"),
        "OrdinaryApplicationModule.bsl" => ("ordinary_application_module", "МодульОбычногоПриложения"),
        "SessionModule.bsl" => ("session_module", "МодульСеанса"),
        "ExternalConnectionModule.bsl" => ("external_connection_module", "МодульВнешнегоСоединения"),
        _ => return None,
    })
}

/// `cfg:CatalogRef.Валюты`, `cfg:DocumentObject.Х`, `cfg:DefinedType.Y` → (`Catalog`, `Валюты`).
pub fn cfg_type_target(text: &str) -> Option<(&'static str, String)> {
    let rest = text.trim().strip_prefix("cfg:")?;
    let (type_part, name) = rest.split_once('.')?;
    let name = name.split('.').next()?.to_string();
    if let Some(m) = by_type(type_part) {
        return Some((m.type_en, name));
    }
    const SUFFIXES: [&str; 12] = [
        "RoutePointRef", "RecordManager", "RecordSet", "RecordKey", "Selection", "Manager", "Object", "Record",
        "List", "Ref", "ValueManager", "ValueKey",
    ];
    for suffix in SUFFIXES {
        if let Some(base) = type_part.strip_suffix(suffix) {
            if let Some(m) = by_type(base) {
                return Some((m.type_en, name));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cfg_types_map_to_metadata_objects() {
        assert_eq!(cfg_type_target("cfg:CatalogRef.Валюты"), Some(("Catalog", "Валюты".into())));
        assert_eq!(cfg_type_target("cfg:DocumentObject.Заказ"), Some(("Document", "Заказ".into())));
        assert_eq!(cfg_type_target("cfg:DefinedType.Деньги"), Some(("DefinedType", "Деньги".into())));
        assert_eq!(
            cfg_type_target("cfg:InformationRegisterRecordSet.Цены"),
            Some(("InformationRegister", "Цены".into()))
        );
        assert_eq!(cfg_type_target("xs:string"), None);
    }

    #[test]
    fn collections_are_case_insensitive() {
        assert_eq!(by_collection("справочники").unwrap().type_en, "Catalog");
        assert_eq!(by_collection("Documents").unwrap().type_en, "Document");
        assert_eq!(by_query_table("РегистрНакопления").unwrap().type_en, "AccumulationRegister");
    }
}
