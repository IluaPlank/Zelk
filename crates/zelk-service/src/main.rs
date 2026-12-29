//! Локальная утилита машины сервера: запуск, база и первый администратор.
//! Сетевых настроек и пользовательских экранов здесь нет.

use std::io::{self, Write};
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or("help");
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime");
    let result = rt.block_on(run(command, &args[1.min(args.len())..]));
    if let Err(err) = result {
        eprintln!("{err}");
        std::process::exit(1);
    }
}

async fn run(command: &str, args: &[String]) -> Result<(), String> {
    let lang = i18n::system_lang();
    let dir = install_dir()?;
    match command {
        "start" => {
            let url = setup::ops::start_all(lang, &dir).await?;
            println!("сервер запущен: {url}");
        }
        "stop" => {
            setup::ops::stop_panel(&dir).await?;
            let _ = setup::ops::stop_database(lang, &dir).await;
            println!("сервер остановлен");
        }
        "restart" => {
            setup::ops::stop_panel(&dir).await?;
            let url = setup::ops::start_all(lang, &dir).await?;
            println!("сервер перезапущен: {url}");
        }
        "db-start" => {
            setup::ops::start_database(lang, &dir).await?;
            println!("база запущена, схема проверена");
        }
        "db-stop" => {
            setup::ops::stop_panel(&dir).await?;
            setup::ops::stop_database(lang, &dir).await?;
            println!("база остановлена (сервер тоже остановлен: без базы он не работает)");
        }
        "status" => {
            println!("{}", setup::ops::status(&dir).await?);
        }
        "recreate-db" => {
            confirm("Контейнер и том базы будут удалены. Данные пропадут. Продолжить?")?;
            let url = setup::ops::recreate_database(lang, &dir).await?;
            println!("база создана заново, сервер: {url}");
        }
        "create-admin" => {
            let login = flag(args, "--login").unwrap_or_else(|| "admin".into());
            let password = flag(args, "--password").unwrap_or_else(|| prompt("Пароль администратора: "));
            if setup::ops::create_admin(&dir, &login, "Администратор", &password).await? {
                println!("администратор {login} готов");
            } else {
                println!("{}", setup::model::admin_kept_note(&login));
            }
        }
        "reset-admin-password" => {
            let login = flag(args, "--login").unwrap_or_else(|| "admin".into());
            let password = flag(args, "--password").unwrap_or_else(|| prompt("Новый пароль администратора: "));
            setup::ops::reset_admin_password(&dir, &login, &password).await?;
            println!("пароль администратора {login} сменён");
        }
        "reset-db-password" => {
            confirm("Пароль администратора базы будет сброшен через docker exec, данные сохранятся. Продолжить?")?;
            let password = flag(args, "--password").unwrap_or_else(|| prompt("Новый пароль администратора базы: "));
            setup::ops::reset_db_password(lang, &dir, &password).await?;
            println!("пароль базы записан в .env");
        }
        "upgrade-db" => {
            let tag = flag(args, "--to").ok_or_else(|| "укажите --to 19 или --to 18.6-alpine".to_string())?;
            let tag = normalize_tag(&tag);
            let report = setup::ops::upgrade_db(lang, &dir, &tag).await?;
            println!("{report}");
        }
        _ => {
            println!("Zelk-service КОМАНДА");
            println!("  start | stop | restart   сервер вместе с базой");
            println!("  db-start | db-stop       только база (db-stop сначала останавливает сервер)");
            println!("  status                   что запущено");
            println!("  recreate-db              стереть и создать базу заново");
            println!("  create-admin | reset-admin-password [--login ИМЯ] [--password ПАРОЛЬ]");
            println!("  reset-db-password        сбросить пароль администратора PostgreSQL");
            println!("  upgrade-db --to ТЕГ      сменить версию PostgreSQL");
        }
    }
    Ok(())
}

fn install_dir() -> Result<PathBuf, String> {
    setup::model::active_dir().ok_or_else(|| "установка Zelk не найдена".into())
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.windows(2).find(|pair| pair[0] == name).map(|pair| pair[1].clone())
}

fn prompt(label: &str) -> String {
    print!("{label}");
    let _ = io::stdout().flush();
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);
    line.trim().to_string()
}

fn confirm(text: &str) -> Result<(), String> {
    println!("{text} Напишите yes.");
    let answer = prompt("> ");
    if answer.eq_ignore_ascii_case("yes") || answer.eq_ignore_ascii_case("да") {
        Ok(())
    } else {
        Err("отменено".into())
    }
}

fn normalize_tag(tag: &str) -> String {
    if tag.chars().all(|ch| ch.is_ascii_digit()) {
        if tag == "18" { "18.6-alpine".into() } else { format!("{tag}-alpine") }
    } else {
        tag.to_string()
    }
}
