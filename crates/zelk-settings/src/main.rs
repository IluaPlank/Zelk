//! Окно настроек сервера. Это клиент панели: вход администратора, без чтения файлов и без Docker.

#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

use eframe::egui;
use serde_json::{Value, json};

fn main() -> eframe::Result<()> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../../zelk-transparent.png")).expect("zelk-transparent.png");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([980.0, 720.0])
            .with_min_inner_size([820.0, 560.0])
            .with_title("Настройки Zelk")
            .with_icon(icon),
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        "Zelk-settings",
        options,
        Box::new(|cc| {
            install_fonts(&cc.egui_ctx);
            Ok(Box::new(SettingsApp::new()))
        }),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Server,
    Database,
    Mcp,
    Gitlab,
    Limits,
    Users,
    Journal,
}

struct SettingsApp {
    server: String,
    login: String,
    password: String,
    token: String,
    who: String,
    section: Section,
    settings: Option<Value>,
    users: Vec<Value>,
    projects: Vec<Value>,
    grants: Vec<Value>,
    tokens: Vec<Value>,
    audit: Option<Value>,
    draft_bind: String,
    draft_port: String,
    draft_mcp: String,
    draft_roots: String,
    draft_webhook: String,
    draft_tag: String,
    draft_jar: String,
    draft_timeout: String,
    draft_heavy: String,
    draft_keep: String,
    reset_login: String,
    reset_password: String,
    version_pick: String,
    version_custom: String,
    version_open: bool,
    new_login: String,
    new_name: String,
    new_password: String,
    new_admin: bool,
    grant_login: String,
    grant_project: String,
    grant_role: String,
    token_login: String,
    token_project: String,
    token_label: String,
    shown_token: String,
    message: String,
    message_ok: bool,
    dirty: bool,
}

impl SettingsApp {
    fn new() -> Self {
        Self {
            server: "http://127.0.0.1:8765".into(),
            login: String::new(),
            password: String::new(),
            token: String::new(),
            who: String::new(),
            section: Section::Server,
            settings: None,
            users: Vec::new(),
            projects: Vec::new(),
            grants: Vec::new(),
            tokens: Vec::new(),
            audit: None,
            draft_bind: String::new(),
            draft_port: String::new(),
            draft_mcp: String::new(),
            draft_roots: String::new(),
            draft_webhook: String::new(),
            draft_tag: String::new(),
            draft_jar: String::new(),
            draft_timeout: String::new(),
            draft_heavy: String::new(),
            draft_keep: String::new(),
            reset_login: String::new(),
            reset_password: String::new(),
            version_pick: "18".into(),
            version_custom: String::new(),
            version_open: false,
            new_login: String::new(),
            new_name: String::new(),
            new_password: String::new(),
            new_admin: false,
            grant_login: String::new(),
            grant_project: String::new(),
            grant_role: "read_only".into(),
            token_login: String::new(),
            token_project: String::new(),
            token_label: String::new(),
            shown_token: String::new(),
            message: String::new(),
            message_ok: true,
            dirty: false,
        }
    }

    fn note(&mut self, text: impl Into<String>, ok: bool) {
        self.message = text.into();
        self.message_ok = ok;
    }

    fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
        let url = format!("{}{}", self.server.trim_end_matches('/'), path);
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|err| err.to_string())?;
        let mut request = match method {
            "GET" => client.get(&url),
            "POST" => client.post(&url),
            "PUT" => client.put(&url),
            "DELETE" => client.delete(&url),
            _ => return Err("неизвестный метод".into()),
        };
        if !self.token.is_empty() {
            request = request.header("Authorization", format!("Bearer {}", self.token));
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().map_err(|err| format!("нет связи с сервером: {err}"))?;
        let status = response.status();
        let value: Value = response.json().unwrap_or(json!({}));
        if status.as_u16() == 401 {
            return Err("нужен вход администратора".into());
        }
        if status.as_u16() == 403 {
            return Err(value.get("error").and_then(Value::as_str).unwrap_or("доступ запрещён").to_string());
        }
        if !status.is_success() {
            return Err(value.get("error").and_then(Value::as_str).unwrap_or("сервер отказал").to_string());
        }
        Ok(value)
    }

    fn enter(&mut self) {
        match self.call("GET", "/api/auth/status", None) {
            Ok(status) if status.get("needs_admin").and_then(Value::as_bool) == Some(true) => {
                self.note(
                    "Сервер работает, но администратора ещё нет. На машине сервера выполните: Zelk-service create-admin --login admin",
                    false,
                );
                return;
            }
            Ok(_) => {}
            Err(err) if err.starts_with("нет связи") => {
                self.note(
                    format!(
                        "Сервер {} не отвечает. На машине сервера запустите его: Zelk-service start (проверить: Zelk-service status).\n{err}",
                        self.server.trim()
                    ),
                    false,
                );
                return;
            }
            Err(_) => {}
        }
        match self.call("POST", "/api/auth/login", Some(json!({"login": self.login.trim(), "password": self.password}))) {
            Ok(body) => {
                if body.get("is_admin").and_then(Value::as_bool) != Some(true) {
                    self.note("Эта учётная запись не администратор. Настройки открывает только администратор.", false);
                    return;
                }
                self.token = body.get("token").and_then(Value::as_str).unwrap_or("").to_string();
                self.who = body.get("display_name").and_then(Value::as_str).unwrap_or(&self.login).to_string();
                self.password.clear();
                self.reload();
            }
            Err(err) => self.note(err, false),
        }
    }

    fn reload(&mut self) {
        match self.call("GET", "/api/admin/settings", None) {
            Ok(settings) => {
                self.draft_bind = text_at(&settings, &["server", "bind_address"]);
                self.draft_port = settings.pointer("/server/port").and_then(Value::as_u64).unwrap_or(8765).to_string();
                self.draft_mcp = settings.pointer("/mcp/port").and_then(Value::as_u64).unwrap_or(9020).to_string();
                self.draft_roots = settings
                    .pointer("/server/allowed_roots")
                    .and_then(Value::as_array)
                    .map(|items| items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n"))
                    .unwrap_or_default();
                self.draft_tag = text_at(&settings, &["database", "docker", "image_tag"]);
                self.draft_jar = text_at(&settings, &["mcp", "bsl_jar"]);
                self.draft_timeout = settings.pointer("/mcp/max_query_timeout_sec").and_then(Value::as_u64).unwrap_or(60).to_string();
                self.draft_heavy = settings.pointer("/mcp/max_heavy_per_project").and_then(Value::as_u64).unwrap_or(2).to_string();
                self.draft_keep = settings.pointer("/retention/keep_last_versions").and_then(Value::as_u64).unwrap_or(10).to_string();
                self.draft_webhook.clear();
                self.settings = Some(settings);
                self.dirty = false;
                self.note("Настройки прочитаны с сервера.", true);
            }
            Err(err) => self.note(err, false),
        }
        if let Ok(body) = self.call("GET", "/api/admin/users", None) {
            self.users = body.get("users").and_then(Value::as_array).cloned().unwrap_or_default();
        }
        match self.call("GET", "/api/projects", None) {
            Ok(body) => {
                if let Some(rows) = body.as_array() {
                    self.projects = rows.clone();
                } else if let Some(err) = body.get("error").and_then(Value::as_str) {
                    self.projects.clear();
                    self.note(format!("Список проектов не прочитан: {err}"), false);
                } else {
                    self.projects.clear();
                }
            }
            Err(err) => {
                self.projects.clear();
                self.note(format!("Список проектов не прочитан: {err}"), false);
            }
        }
        if let Ok(body) = self.call("GET", "/api/admin/grants", None) {
            self.grants = body.get("grants").and_then(Value::as_array).cloned().unwrap_or_default();
        }
        if let Ok(body) = self.call("GET", "/api/admin/tokens", None) {
            self.tokens = body.get("tokens").and_then(Value::as_array).cloned().unwrap_or_default();
        }
        if let Ok(body) = self.call("GET", "/api/admin/audit", None) {
            self.audit = Some(body);
        }
    }

    fn save(&mut self) {
        let port: u16 = match self.draft_port.trim().parse() {
            Ok(port) if port > 0 => port,
            _ => {
                self.note("Порт панели: число от 1 до 65535.", false);
                return;
            }
        };
        let mcp: u16 = match self.draft_mcp.trim().parse() {
            Ok(port) if port > 0 => port,
            _ => {
                self.note("Порт MCP: число от 1 до 65535.", false);
                return;
            }
        };
        if port == mcp {
            self.note("Порт панели и порт MCP должны различаться.", false);
            return;
        }
        let roots: Vec<String> = self.draft_roots.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_string).collect();
        let mut body = json!({
            "bind_address": self.draft_bind.trim(),
            "port": port,
            "mcp_port": mcp,
            "allowed_roots": roots,
            "image_tag": self.draft_tag.trim(),
            "bsl_jar": self.draft_jar.trim(),
            "max_query_timeout_sec": self.draft_timeout.trim().parse::<u64>().unwrap_or(0),
            "max_heavy_per_project": self.draft_heavy.trim().parse::<u32>().unwrap_or(0),
            "keep_last_versions": self.draft_keep.trim().parse::<u32>().unwrap_or(0),
        });
        if !self.draft_webhook.trim().is_empty() {
            body["webhook_secret"] = json!(self.draft_webhook.trim());
        }
        match self.call("PUT", "/api/admin/settings", Some(body)) {
            Ok(_) => {
                self.note("Записано. Перезапустите сервер командой Zelk-service restart.", true);
                self.reload();
            }
            Err(err) => self.note(err, false),
        }
    }
}

impl eframe::App for SettingsApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.token.is_empty() {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.heading("Вход администратора");
                ui.label("Окно настроек подключается к серверу как клиент. Файлы и Docker оно не трогает.");
                row(ui, "Адрес сервера", &mut self.server, false);
                row(ui, "Логин", &mut self.login, false);
                row(ui, "Пароль", &mut self.password, true);
                if ui.button("Войти").clicked() {
                    self.enter();
                }
                if !self.message.is_empty() {
                    ui.colored_label(if self.message_ok { egui::Color32::from_rgb(20, 108, 54) } else { egui::Color32::from_rgb(122, 46, 36) }, &self.message);
                }
                ui.add_space(8.0);
                ui.label("Сервер не запущен: на машине сервера выполните Zelk-service start.");
                ui.label("Администратора ещё нет: Zelk-service create-admin.");
            });
            return;
        }
        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("{} · {}", self.server, self.who));
                if ui.button("Выйти").clicked() {
                    let _ = self.call("POST", "/api/auth/logout", None);
                    self.token.clear();
                    self.settings = None;
                }
                if ui.button("Обновить").clicked() {
                    self.reload();
                }
            });
        });
        egui::TopBottomPanel::bottom("bottom").show(ctx, |ui| {
            if !self.message.is_empty() {
                ui.colored_label(if self.message_ok { egui::Color32::from_rgb(20, 108, 54) } else { egui::Color32::from_rgb(122, 46, 36) }, &self.message);
            }
            ui.horizontal(|ui| {
                if ui.add_enabled(self.dirty, egui::Button::new("Сохранить")).clicked() {
                    self.save();
                }
                if ui.button("Отменить").clicked() {
                    self.reload();
                }
                if self.dirty {
                    ui.label("Есть несохранённые изменения.");
                }
            });
        });
        egui::SidePanel::left("nav").resizable(false).default_width(180.0).show(ctx, |ui| {
            ui.add_space(8.0);
            for (section, title) in [
                (Section::Server, "Сервер и панель"),
                (Section::Database, "База данных"),
                (Section::Mcp, "MCP"),
                (Section::Gitlab, "GitLab и каталоги"),
                (Section::Limits, "Лимиты и очистка"),
                (Section::Users, "Пользователи"),
                (Section::Journal, "Журнал"),
            ] {
                if ui.selectable_label(self.section == section, title).clicked() {
                    self.section = section;
                }
            }
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| match self.section {
                Section::Server => self.server_section(ui),
                Section::Database => self.database_section(ui),
                Section::Mcp => self.mcp_section(ui),
                Section::Gitlab => self.gitlab_section(ui),
                Section::Limits => self.limits_section(ui),
                Section::Users => self.users_section(ui),
                Section::Journal => self.journal_section(ui),
            });
        });
    }
}

impl SettingsApp {
    fn server_section(&mut self, ui: &mut egui::Ui) {
        ui.heading("Сервер и панель");
        ui.label("Адрес и порт применяются после перезапуска сервера.");
        if row(ui, "Адрес панели", &mut self.draft_bind, false) {
            self.dirty = true;
        }
        if row(ui, "Порт панели", &mut self.draft_port, false) {
            self.dirty = true;
        }
    }

    fn database_section(&mut self, ui: &mut egui::Ui) {
        ui.heading("База данных");
        let Some(settings) = &self.settings else { return };
        let mode = settings.pointer("/database/deployment_mode").and_then(Value::as_str).unwrap_or("");
        ui.label(format!("Режим: {mode}"));
        if let Some(version) = settings.get("server_version_num").and_then(Value::as_i64) {
            ui.label(format!("Версия сервера PostgreSQL: {}.{}", version / 10_000, version % 10_000));
        }
        ui.label(format!(
            "Контейнер: {}:{} / {}",
            text_at(settings, &["database", "docker", "host"]),
            settings.pointer("/database/docker/port").and_then(Value::as_u64).unwrap_or(0),
            text_at(settings, &["database", "docker", "db_name"])
        ));
        ui.label("Пароли базы на сервере заданы и в это окно не передаются.");
        ui.add_space(8.0);
        ui.label(format!("Выбранный образ: postgres:{}", self.draft_tag));
        if mode == "docker" {
            if ui.button("Сменить версию…").clicked() {
                self.version_open = true;
            }
        } else {
            ui.label("Для установленного PostgreSQL версию выбирает сам сервер, менять здесь нечего.");
        }
        if self.version_open {
            ui.separator();
            ui.label("Версия PostgreSQL");
            ui.horizontal(|ui| {
                for major in ["16", "17", "18", "19"] {
                    ui.radio_value(&mut self.version_pick, major.to_string(), major);
                }
            });
            row(ui, "Свой тег образа", &mut self.version_custom, false);
            ui.label("Смена основной версии выполняется на машине сервера командой Zelk-service upgrade-db. Сначала делается копия базы.");
            if self.version_pick == "19" {
                ui.label("Версия выше 18 пока не проверена набором тестов Zelk.");
            }
            if ui.button("Записать выбранную версию").clicked() {
                let tag = if self.version_custom.trim().is_empty() {
                    if self.version_pick == "18" { "18.6-alpine".into() } else { format!("{}-alpine", self.version_pick) }
                } else {
                    self.version_custom.trim().to_string()
                };
                self.draft_tag = tag;
                self.dirty = true;
                self.version_open = false;
                self.note("Версия записана в черновик. Сохраните настройки и выполните Zelk-service upgrade-db.", true);
            }
            if ui.button("Закрыть").clicked() {
                self.version_open = false;
            }
        }
    }

    fn limits_section(&mut self, ui: &mut egui::Ui) {
        ui.heading("Лимиты и очистка");
        if row(ui, "Таймаут запроса MCP, сек", &mut self.draft_timeout, false) {
            self.dirty = true;
        }
        if row(ui, "Тяжёлых запросов на проект", &mut self.draft_heavy, false) {
            self.dirty = true;
        }
        if row(ui, "Хранить последних версий", &mut self.draft_keep, false) {
            self.dirty = true;
        }
    }

    fn mcp_section(&mut self, ui: &mut egui::Ui) {
        ui.heading("MCP");
        if row(ui, "Порт MCP", &mut self.draft_mcp, false) {
            self.dirty = true;
        }
        if row(ui, "Файл BSL language server", &mut self.draft_jar, false) {
            self.dirty = true;
        }
    }

    fn gitlab_section(&mut self, ui: &mut egui::Ui) {
        ui.heading("GitLab и каталоги");
        let set = self.settings.as_ref().and_then(|settings| settings.pointer("/server/webhook_secret_set")).and_then(Value::as_bool).unwrap_or(false);
        ui.label(if set { "Секрет webhook задан." } else { "Секрет webhook не задан: события не принимаются." });
        if row(ui, "Новый секрет webhook", &mut self.draft_webhook, true) {
            self.dirty = true;
        }
        ui.label("Разрешённые каталоги, по одному в строке");
        if ui.add(egui::TextEdit::multiline(&mut self.draft_roots).desired_rows(4).desired_width(520.0)).changed() {
            self.dirty = true;
        }
    }

    fn users_section(&mut self, ui: &mut egui::Ui) {
        ui.heading("Пользователи");
        for user in self.users.clone() {
            let login = user.get("login").and_then(Value::as_str).unwrap_or("").to_string();
            let name = user.get("display_name").and_then(Value::as_str).unwrap_or("");
            let admin = user.get("is_admin").and_then(Value::as_bool).unwrap_or(false);
            let active = user.get("is_active").and_then(Value::as_bool).unwrap_or(false);
            ui.horizontal(|ui| {
                ui.label(format!("{login} · {name}{}{}", if admin { " · администратор" } else { "" }, if active { "" } else { " · выключен" }));
                if ui.button(if active { "Выключить" } else { "Включить" }).clicked() {
                    match self.call("POST", &format!("/api/admin/users/{login}/active"), Some(json!({"active": !active}))) {
                        Ok(_) => self.reload(),
                        Err(err) => self.note(err, false),
                    }
                }
            });
        }
        ui.separator();
        ui.label("Новый пользователь");
        row(ui, "Логин", &mut self.new_login, false);
        row(ui, "Имя", &mut self.new_name, false);
        row(ui, "Пароль", &mut self.new_password, true);
        ui.checkbox(&mut self.new_admin, "Администратор");
        if ui.button("Создать").clicked() {
            match self.call("POST", "/api/admin/users", Some(json!({
                "login": self.new_login.trim(),
                "display_name": self.new_name.trim(),
                "password": self.new_password,
                "is_admin": self.new_admin,
            }))) {
                Ok(_) => {
                    self.new_password.clear();
                    self.reload();
                    self.note("Пользователь создан.", true);
                }
                Err(err) => self.note(err, false),
            }
        }
        ui.separator();
        ui.label("Сброс пароля");
        row(ui, "Логин", &mut self.reset_login, false);
        row(ui, "Новый пароль", &mut self.reset_password, true);
        if ui.button("Сменить пароль").clicked() {
            match self.call("POST", &format!("/api/admin/users/{}/password", self.reset_login.trim()), Some(json!({"password": self.reset_password}))) {
                Ok(_) => {
                    self.reset_password.clear();
                    self.note("Пароль сменён, прежние сессии закрыты.", true);
                }
                Err(err) => self.note(err, false),
            }
        }
        if ui.button("Удалить пользователя").clicked() {
            match self.call("DELETE", &format!("/api/admin/users/{}", self.reset_login.trim()), None) {
                Ok(_) => {
                    self.reload();
                    self.note("Пользователь удалён.", true);
                }
                Err(err) => self.note(err, false),
            }
        }
        ui.separator();
        ui.label("Подключённые проекты");
        if self.projects.is_empty() {
            ui.label("Проектов нет. Подключите папку или репозиторий в окне Zelk, затем нажмите «Обновить».");
        } else {
            for project in &self.projects {
                ui.add(egui::Label::new(project_line(project)).selectable(true));
            }
        }
        ui.separator();
        ui.label("Право на проект");
        login_pick(ui, "grant_login", &self.users, &mut self.grant_login);
        project_pick(ui, "grant_project", &self.projects, &mut self.grant_project);
        ui.horizontal(|ui| {
            ui.radio_value(&mut self.grant_role, "read_only".into(), "чтение");
            ui.radio_value(&mut self.grant_role, "developer".into(), "разработчик");
            ui.radio_value(&mut self.grant_role, "admin".into(), "администратор проекта");
        });
        if ui.button("Выдать право").clicked() {
            match self.call("PUT", "/api/admin/grants", Some(json!({
                "workspace": self.grant_project.trim(),
                "login": self.grant_login.trim(),
                "role": self.grant_role,
            }))) {
                Ok(_) => self.reload(),
                Err(err) => self.note(err, false),
            }
        }
        for grant in self.grants.clone() {
            let login = grant.get("login").and_then(Value::as_str).unwrap_or("").to_string();
            let workspace = grant.get("workspace").and_then(Value::as_str).unwrap_or("").to_string();
            let role = grant.get("role").and_then(Value::as_str).unwrap_or("");
            ui.horizontal(|ui| {
                ui.label(format!("{login} → {} ({})", project_title(&self.projects, &workspace), role_label(role)));
                if ui.button("Снять право").clicked() {
                    match self.call("DELETE", "/api/admin/grants", Some(json!({
                        "workspace": workspace,
                        "login": login,
                    }))) {
                        Ok(_) => {
                            self.reload();
                            self.note("Право снято.", true);
                        }
                        Err(err) => self.note(err, false),
                    }
                }
            });
        }
        ui.separator();
        ui.label("Токен MCP");
        login_pick(ui, "token_login", &self.users, &mut self.token_login);
        project_pick(ui, "token_project", &self.projects, &mut self.token_project);
        row(ui, "Подпись", &mut self.token_label, false);
        if ui.button("Выпустить токен").clicked() {
            match self.call("POST", "/api/admin/tokens", Some(json!({
                "workspace": self.token_project.trim(),
                "login": self.token_login.trim(),
                "label": self.token_label.trim(),
            }))) {
                Ok(body) => {
                    self.shown_token = body.get("token").and_then(Value::as_str).unwrap_or("").to_string();
                    self.reload();
                    self.note("Токен показан один раз. Сохраните его.", true);
                }
                Err(err) => self.note(err, false),
            }
        }
        if !self.shown_token.is_empty() {
            ui.label(format!("Новый токен: {}", self.shown_token));
        }
        for token in self.tokens.clone() {
            let id = token.get("id").and_then(Value::as_i64).unwrap_or(0);
            let revoked = token.get("revoked").and_then(Value::as_bool).unwrap_or(false);
            ui.horizontal(|ui| {
                ui.label(format!(
                    "#{id} {} · {} · {}{}",
                    token.get("principal").and_then(Value::as_str).unwrap_or(""),
                    project_title(&self.projects, token.get("workspace").and_then(Value::as_str).unwrap_or("")),
                    token.get("label").and_then(Value::as_str).unwrap_or(""),
                    if revoked { " · отозван" } else { "" }
                ));
                if !revoked && ui.button("Отозвать").clicked() {
                    match self.call("POST", &format!("/api/admin/tokens/{id}/revoke"), None) {
                        Ok(_) => self.reload(),
                        Err(err) => self.note(err, false),
                    }
                }
            });
        }
    }

    fn journal_section(&mut self, ui: &mut egui::Ui) {
        ui.heading("Журнал");
        let Some(audit) = &self.audit else {
            ui.label("Журнал ещё не прочитан.");
            return;
        };
        ui.label("Доступ");
        for row in audit.get("access").and_then(Value::as_array).into_iter().flatten().take(40) {
            ui.label(format!(
                "{} {} {}",
                row.get("created_at").and_then(Value::as_str).unwrap_or(""),
                row.get("login").and_then(Value::as_str).unwrap_or(""),
                row.get("action").and_then(Value::as_str).unwrap_or("")
            ));
        }
        ui.label("Изменения базы");
        for row in audit.get("pg").and_then(Value::as_array).into_iter().flatten().take(40) {
            ui.label(format!(
                "{} {} {}",
                row.get("created_at").and_then(Value::as_str).unwrap_or(""),
                row.get("table").and_then(Value::as_str).unwrap_or(""),
                row.get("action").and_then(Value::as_str).unwrap_or("")
            ));
        }
    }
}

fn text_at(value: &Value, path: &[&str]) -> String {
    let mut current = value;
    for key in path {
        let Some(next) = current.get(*key) else { return String::new() };
        current = next;
    }
    current.as_str().unwrap_or("").to_string()
}

fn row(ui: &mut egui::Ui, label: &str, value: &mut String, secret: bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.add_sized([180.0, 20.0], egui::Label::new(label));
        changed = ui.add(egui::TextEdit::singleline(value).desired_width(360.0).password(secret)).changed();
    });
    changed
}

fn field_text(value: &Value, key: &str) -> String {
    match value.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(other) if !other.is_null() => other.to_string().trim_matches('"').to_string(),
        _ => String::new(),
    }
}

fn project_line(project: &Value) -> String {
    let name = field_text(project, "name");
    let root = field_text(project, "root");
    let id = field_text(project, "id");
    match (name.is_empty(), root.is_empty()) {
        (false, false) => format!("{name} · {root} · {id}"),
        (false, true) => format!("{name} · {id}"),
        (true, false) => format!("{root} · {id}"),
        (true, true) => id,
    }
}

fn project_title(projects: &[Value], id: &str) -> String {
    projects
        .iter()
        .find(|project| field_text(project, "id") == id)
        .map(|project| {
            let name = field_text(project, "name");
            if name.is_empty() { id.to_string() } else { format!("{name} ({id})") }
        })
        .unwrap_or_else(|| id.to_string())
}

fn project_choice(project: &Value) -> String {
    let name = field_text(project, "name");
    let root = field_text(project, "root");
    if !name.is_empty() && !root.is_empty() {
        format!("{name} · {root}")
    } else if !name.is_empty() {
        name
    } else if !root.is_empty() {
        root
    } else {
        field_text(project, "id")
    }
}

fn role_label(role: &str) -> &str {
    match role {
        "read_only" => "чтение",
        "developer" => "разработчик",
        "admin" => "администратор проекта",
        other => other,
    }
}

fn login_pick(ui: &mut egui::Ui, salt: &str, users: &[Value], selected: &mut String) {
    ui.horizontal(|ui| {
        ui.add_sized([180.0, 20.0], egui::Label::new("Логин"));
        if users.is_empty() {
            ui.add(egui::TextEdit::singleline(selected).desired_width(360.0));
            return;
        }
        let current = if selected.is_empty() {
            "выберите пользователя".to_string()
        } else {
            selected.clone()
        };
        egui::ComboBox::from_id_salt(salt).width(360.0).selected_text(current).show_ui(ui, |ui| {
            for user in users {
                let login = field_text(user, "login");
                if login.is_empty() {
                    continue;
                }
                let name = field_text(user, "display_name");
                let label = if name.is_empty() || name == login { login.clone() } else { format!("{login} · {name}") };
                ui.selectable_value(selected, login, label);
            }
        });
    });
}

fn project_pick(ui: &mut egui::Ui, salt: &str, projects: &[Value], selected: &mut String) {
    ui.horizontal(|ui| {
        ui.add_sized([180.0, 20.0], egui::Label::new("Проект"));
        if projects.is_empty() {
            ui.add(egui::TextEdit::singleline(selected).desired_width(360.0));
            return;
        }
        let current = if selected.is_empty() {
            "выберите проект".to_string()
        } else {
            project_title(projects, selected)
        };
        egui::ComboBox::from_id_salt(salt).width(420.0).selected_text(current).show_ui(ui, |ui| {
            for project in projects {
                let id = field_text(project, "id");
                if id.is_empty() {
                    continue;
                }
                ui.selectable_value(selected, id, project_choice(project));
            }
        });
    });
    if !selected.is_empty() {
        ui.horizontal(|ui| {
            ui.add_sized([180.0, 20.0], egui::Label::new("Идентификатор"));
            ui.add(egui::Label::new(selected.as_str()).selectable(true));
        });
    }
}

fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for path in [r"C:\Windows\Fonts\segoeui.ttf", r"C:\Windows\Fonts\arial.ttf"] {
        let Ok(bytes) = std::fs::read(path) else { continue };
        fonts.font_data.insert("ui".to_owned(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts.families.entry(family).or_default().insert(0, "ui".to_owned());
        }
        break;
    }
    ctx.set_fonts(fonts);
}
