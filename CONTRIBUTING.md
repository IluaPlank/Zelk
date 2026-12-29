# Участие в разработке

[English version below](#contributing)

Спасибо, что хотите помочь Zelk. Ошибки, предложения и pull request'ы принимаются.

## Перед pull request

1. Соберите и прогоните тесты:

   ```powershell
   cargo build --workspace
   cargo test --workspace
   ```

   Тесты, которым нужна живая база PostgreSQL, работают только с отдельной тестовой базой: задайте `ZELK_TEST_ROOT` — каталог с `config.toml` и `.env` этой базы. Рабочую базу не указывайте: тесты сами накатывают схему и создают записи. Без переменной тесты базы пропускаются с пометкой «ПРОПУСК», а при заданной переменной `CI` падают.
2. Для окна Desktop: `cd apps/desktop`, `npm ci`, `npm run build`.
3. Одна задача на один pull request. Опишите, что изменилось и как это проверить.
4. Новые запросы к базе кладите в `crates/*/sql/` отдельными файлами, изменения схемы — новой миграцией в `migrations/`.
5. Тексты интерфейса — через `crates/i18n/locales/ru.ftl` и `en.ftl`.

## Соглашение участника (CLA)

Zelk распространяется под AGPL-3.0 и по коммерческой лицензии. Чтобы вклад можно было распространять в обоих вариантах, каждый участник принимает это соглашение. Отправляя pull request, вы подтверждаете согласие; при первом pull request напишите в описании:

> Я прочитал(а) и принимаю CLA из CONTRIBUTING.md.

Условия:

1. **Авторские права остаются у вас.** Соглашение не передаёт их, а выдаёт лицензию.
2. **Лицензия.** Вы предоставляете Ilya Plank (далее — Правообладатель) бессрочную, всемирную, безвозмездную, неисключительную, безотзывную лицензию использовать, воспроизводить, изменять, распространять, сублицензировать и публиковать ваш вклад и производные от него, в том числе под лицензиями, отличными от AGPL-3.0, включая коммерческие.
3. **Патенты.** Вы предоставляете Правообладателю и получателям программы бессрочную, всемирную, безвозмездную, безотзывную патентную лицензию на ваш вклад в той мере, в какой ваши патенты на него распространяются.
4. **Право на вклад.** Вы подтверждаете, что вклад создан вами или вы вправе его передать, и что он не нарушает чужих прав. Если вклад создан в рамках работы, у работодателя есть разрешение.
5. **Чужой код.** Код, взятый из других источников, отмечается в pull request с указанием источника и лицензии.
6. **Без гарантий.** Вклад передаётся «как есть». Правообладатель не обязан принимать или использовать вклад.
7. **Открытая версия остаётся открытой.** Вклад, принятый в репозиторий, остаётся доступным под AGPL-3.0.

Вопросы по соглашению и коммерческой лицензии: hubzelk@gmail.com.

---

## Contributing

Thank you for helping Zelk. Bug reports, ideas and pull requests are welcome.

### Before a pull request

1. Build and run the tests: `cargo build --workspace`, `cargo test --workspace`. Tests that need a live PostgreSQL run only against a separate test database: set `ZELK_TEST_ROOT` to a directory with that database's `config.toml` and `.env`. Never point it at a working database: the tests apply the schema and write rows. Without the variable the database tests skip (printing "ПРОПУСК"); with `CI` set they fail.
2. For the desktop window: `cd apps/desktop`, `npm ci`, `npm run build`.
3. One task per pull request. Describe what changed and how to check it.
4. New database queries go into `crates/*/sql/` as separate files; schema changes go into a new migration in `migrations/`.
5. User-facing texts go through `crates/i18n/locales/ru.ftl` and `en.ftl`.

### Contributor License Agreement (CLA)

Zelk is distributed under AGPL-3.0 and under a commercial license. To make a contribution distributable both ways, every contributor accepts this agreement. By opening a pull request you agree to it; in your first pull request write:

> I have read and accept the CLA in CONTRIBUTING.md.

Terms:

1. **You keep your copyright.** This agreement grants a license, it does not transfer ownership.
2. **License.** You grant Ilya Plank (the "Maintainer") a perpetual, worldwide, royalty-free, non-exclusive, irrevocable license to use, reproduce, modify, distribute, sublicense and publish your contribution and derivative works, including under licenses other than AGPL-3.0, commercial ones included.
3. **Patents.** You grant the Maintainer and recipients of the software a perpetual, worldwide, royalty-free, irrevocable patent license for your contribution, to the extent your patents cover it.
4. **Your right to contribute.** You confirm the contribution is your own work or you have the right to submit it, and it does not infringe the rights of others. If you made it as part of your job, your employer has allowed it.
5. **Third-party code.** Code taken from other sources is marked in the pull request with its source and license.
6. **No warranty.** The contribution is provided "as is". The Maintainer is not obliged to accept or use it.
7. **The open version stays open.** A contribution accepted into the repository remains available under AGPL-3.0.

Questions about this agreement or the commercial license: hubzelk@gmail.com.
