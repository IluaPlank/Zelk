use std::time::Instant;

use futures::SinkExt;
use graph_config::Config;
use graph_db::{
    AdminCredentials, BASELINE_SQL, Database, PublishReport, admin_credentials, archive_version,
    bootstrap, connect, fail_version, publish_version, query_i64, rollback_to_version, test_root,
};
use tokio_postgres::Client;
use uuid::Uuid;

/// Только на тестовой базе из `ZELK_TEST_ROOT`, см. `graph_db::test_root`.
async fn live() -> Option<(std::path::PathBuf, Config, AdminCredentials, Database)> {
    let root = test_root()?;
    let config = Config::load(root.join("config.toml")).expect("config.toml");
    let admin = admin_credentials(&root).expect("POSTGRES_PASSWORD тестовой базы");
    let db = bootstrap(&config, BASELINE_SQL, &admin).await.expect("тестовая база");
    Some((root, config, admin, db))
}

#[tokio::test]
async fn phase_a_schema_invariants() {
    let Some((root, config, admin, db)) = live().await else { return };
    let version = db.server_version_num().await.unwrap();
    assert!(
        version >= graph_db::MIN_SERVER_VERSION_NUM,
        "нужна PostgreSQL не ниже 15, сейчас {version}"
    );

    let endpoint = config.database.active();
    let mut admin_client = connect(
        &endpoint.host,
        endpoint.port,
        &endpoint.db_name,
        &admin.user,
        &admin.password,
    )
    .await
    .unwrap();
    cleanup(&admin_client).await;
    let rule_id = ensure_catalog(&admin_client).await;

    let pooled = db.writer().await.unwrap();
    let current_user: String = pooled
        .query_one("SELECT current_user", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(current_user, endpoint.indexer_user);
    let writer_owned = connect(
        &endpoint.host,
        endpoint.port,
        &endpoint.db_name,
        &endpoint.indexer_user,
        &endpoint.indexer_password,
    )
    .await
    .unwrap();
    let writer = &writer_owned;
    let mut reader = connect(
        &endpoint.host,
        endpoint.port,
        &endpoint.db_name,
        &endpoint.mcp_readonly_user,
        &endpoint.mcp_readonly_password,
    )
    .await
    .unwrap();
    assert_eq!(
        query_i64(
            &reader,
            "SELECT count(*)::bigint FROM v_current_symbols",
            &[]
        )
        .await
        .unwrap(),
        0,
        "витрина без app.workspace_uid должна быть пустой"
    );

    let left = seed_staging(&admin_client, None, "phase-a-left", 1).await;
    let report = publish_version(writer, left.workspace_uid, left.version_id)
        .await
        .unwrap();
    assert!(report.published, "публикация: {:?}", report.violations);
    reader_claims(&admin_client, &mut reader, left.workspace_uid).await;

    let right = seed_staging(&admin_client, None, "phase-a-right", 1).await;
    let report = publish_version(writer, right.workspace_uid, right.version_id)
        .await
        .unwrap();
    assert!(report.published, "публикация: {:?}", report.violations);

    expect_message(
        &admin_client,
        "UPDATE graph_versions SET status = 'staging' WHERE id = $1",
        &[&left.version_id],
        "Недопустимый переход",
    )
    .await;

    expect_message(
        writer,
        "INSERT INTO symbols (
            workspace_uid, graph_version_id, compilation_unit_id, definition_file_id,
            symbol_key, logical_symbol_id, identity_source, name, fqn, kind, subkind, hash_scheme,
            start_line, end_line
         ) VALUES ($1, $2, $3, $4, 'late', gen_random_uuid(), 'new', 'X', 'X', 'data', 'field', 'bsl-n1n2-v1', 1, 1)",
        &[
            &left.workspace_uid,
            &left.version_id,
            &left.cu_id,
            &left.file_id,
        ],
        "запись разрешена только в staging",
    )
    .await;

    expect_message(
        &admin_client,
        "DELETE FROM graph_versions WHERE id = $1",
        &[&left.version_id],
        "нельзя удалить",
    )
    .await;

    expect_message(
        &admin_client,
        "UPDATE workspaces SET current_version_id = $1 WHERE workspace_uid = $2",
        &[&left.version_id, &right.workspace_uid],
        "этого же проекта",
    )
    .await;

    expect_message(
        writer,
        "UPDATE graph_versions SET status = 'failed' WHERE id = $1",
        &[&left.version_id],
        "permission denied",
    )
    .await;

    expect_message(
        &reader,
        "SELECT count(*) FROM symbols",
        &[],
        "permission denied",
    )
    .await;

    let staged = seed_staging(&admin_client, Some(left.workspace_uid), "phase-a-left", 2).await;
    expect_sqlstate(
        &admin_client,
        "INSERT INTO edges (
            workspace_uid, graph_version_id, compilation_unit_id,
            src_symbol_id, dst_workspace_uid, dst_version_id, dst_symbol_id,
            edge_kind, core_kind, resolution_rule_id, file_id, line_number
         ) VALUES ($1, $2, $3, $4, $1, $2, $5, 'CALLS', 'CALLS', $6, $7, 1)",
        &[
            &staged.workspace_uid,
            &staged.version_id,
            &staged.cu_id,
            &staged.symbol_id,
            &left.symbol_id,
            &rule_id,
            &staged.file_id,
        ],
        "23503",
    )
    .await;

    admin_client
        .execute(
            "INSERT INTO edges (
                workspace_uid, graph_version_id, compilation_unit_id,
                src_symbol_id, dst_workspace_uid, dst_version_id, dst_symbol_id,
                edge_kind, core_kind, resolution_rule_id, file_id, line_number
             ) VALUES ($1, $2, $3, $4, $1, $5, $6, 'CALLS', 'CALLS', $7, $8, 1)",
            &[
                &staged.workspace_uid,
                &staged.version_id,
                &staged.cu_id,
                &staged.symbol_id,
                &left.version_id,
                &left.symbol_id,
                &rule_id,
                &staged.file_id,
            ],
        )
        .await
        .expect("FK разрешает цель, если тройка (workspace, dst_version, symbol) существует");
    let rejected = publish_version(writer, staged.workspace_uid, staged.version_id)
        .await
        .unwrap();
    assert!(!rejected.published);
    assert!(
        violations_include(&rejected, "edge_dst_outside_layers"),
        "{:?}",
        rejected.violations
    );

    let outside = seed_staging(&admin_client, None, "phase-a-groups", 1).await;
    let other_file = add_group_file(
        &admin_client,
        outside.workspace_uid,
        outside.version_id,
        outside.cu_id,
        "g-other",
        "Other.bsl",
    )
    .await;
    admin_client
        .execute(
            "INSERT INTO symbol_declarations (
                workspace_uid, graph_version_id, symbol_id, file_id, declaration_role, start_line, end_line
             ) VALUES ($1, $2, $3, $4, 'partial', 1, 1)",
            &[
                &outside.workspace_uid,
                &outside.version_id,
                &outside.symbol_id,
                &other_file,
            ],
        )
        .await
        .unwrap();
    let rejected = publish_version(writer, outside.workspace_uid, outside.version_id)
        .await
        .unwrap();
    assert!(violations_include(
        &rejected,
        "declaration_outside_symbol_group"
    ));

    stage_1_rules(&admin_client, writer, rule_id).await;
    layer_cases(&mut admin_client, writer, rule_id).await;
    views_match_effective(
        &mut reader,
        &admin_client,
        left.workspace_uid,
        left.version_id,
        left.symbol_id,
    )
    .await;
    views_are_project_scoped(&mut reader, &left, &right).await;
    stage_2_invariants(&admin_client, writer, &mut reader, &left, &right).await;

    admin_client
        .execute(
            "INSERT INTO workspace_members (workspace_uid, db_role, access) VALUES ($1, 'other_mcp', 'read')",
            &[&left.workspace_uid],
        )
        .await
        .unwrap();
    let hidden = view_symbol_ids(&mut reader, left.workspace_uid).await;
    assert!(
        hidden.is_empty(),
        "роль вне workspace_members не видит проект: {hidden:?}"
    );

    let bench = copy_benchmark(&admin_client, rule_id).await;
    std::fs::create_dir_all(root.join("bench")).unwrap();
    std::fs::write(root.join("bench").join("copy_edges.txt"), &bench).unwrap();

    cleanup(&admin_client).await;
}

/// Правила модели Этапа 1: ограничения таблиц и проверки verify_version_integrity.
async fn stage_1_rules(admin: &Client, writer: &impl tokio_postgres::GenericClient, rule_id: i32) {
    let seed = seed_staging(admin, None, "phase-a-stage1", 1).await;
    let base = (&seed.workspace_uid, &seed.version_id);

    expect_sqlstate(
        admin,
        "INSERT INTO symbols (
            workspace_uid, graph_version_id, compilation_unit_id, definition_file_id,
            symbol_key, logical_symbol_id, identity_source, name, fqn, kind, subkind, hash_scheme,
            start_line, end_line
         ) VALUES ($1, $2, $3, $4, 'callable/procedure|src||', gen_random_uuid(), 'new',
                   'src', 'src', 'callable', 'procedure', 'bsl-n1n2-v1', 1, 1)",
        &[base.0, base.1, &seed.cu_id, &seed.file_id],
        "23505",
    )
    .await;
    expect_sqlstate(
        admin,
        "INSERT INTO symbol_declarations (
            workspace_uid, graph_version_id, symbol_id, file_id, declaration_role, start_line, end_line
         ) VALUES ($1, $2, $3, $4, 'primary', 1, 1)",
        &[base.0, base.1, &seed.symbol_id, &seed.file_id],
        "23505",
    )
    .await;
    for (identity_source, kind, start_line, end_line) in [
        ("guessed", "callable", 1, 1),
        ("new", "function", 1, 1),
        ("new", "callable", 0, 1),
        ("new", "callable", 5, 4),
    ] {
        expect_sqlstate(
            admin,
            "INSERT INTO symbols (
                workspace_uid, graph_version_id, compilation_unit_id, definition_file_id,
                symbol_key, logical_symbol_id, identity_source, name, fqn, kind, subkind, hash_scheme,
                start_line, end_line
             ) VALUES ($1, $2, $3, $4, gen_random_uuid()::text, gen_random_uuid(), $5,
                       'x', 'x', $6, 'procedure', 'bsl-n1n2-v1', $7, $8)",
            &[base.0, base.1, &seed.cu_id, &seed.file_id, &identity_source, &kind, &start_line, &end_line],
            "23514",
        )
        .await;
    }
    for (kind, subkind) in [
        ("type", "Enum"),
        ("metadata_object", "enum"),
        ("callable", "Procedure"),
    ] {
        expect_sqlstate(
            admin,
            "INSERT INTO symbols (
                workspace_uid, graph_version_id, compilation_unit_id, definition_file_id,
                symbol_key, logical_symbol_id, identity_source, name, fqn, kind, subkind, hash_scheme,
                start_line, end_line
             ) VALUES ($1, $2, $3, $4, gen_random_uuid()::text, gen_random_uuid(), 'new',
                       'x', 'x', $5, $6, 'bsl-n1n2-v1', 1, 1)",
            &[base.0, base.1, &seed.cu_id, &seed.file_id, &kind, &subkind],
            "23503",
        )
        .await;
    }
    expect_sqlstate(
        admin,
        "INSERT INTO symbol_occurrences (
            workspace_uid, graph_version_id, compilation_unit_id, file_id, src_symbol_id,
            raw_target_name, expected_edge_kind, line_number, resolution_status
         ) VALUES ($1, $2, $3, $4, $5, 'X', 'CALLS', 1, 'maybe')",
        &[base.0, base.1, &seed.cu_id, &seed.file_id, &seed.symbol_id],
        "23514",
    )
    .await;
    expect_sqlstate(
        admin,
        &edge_sql("'CALLS'", "'REFERENCES'", "1.00", "NULL"),
        &[
            base.0,
            base.1,
            &seed.cu_id,
            &seed.symbol_id,
            &seed.symbol_id,
            &rule_id,
            &seed.file_id,
        ],
        "23503",
    )
    .await;
    expect_sqlstate(
        admin,
        &edge_sql("'CALLS'", "'CALLS'", "1.00", "repeat('x', 301)"),
        &[
            base.0,
            base.1,
            &seed.cu_id,
            &seed.symbol_id,
            &seed.symbol_id,
            &rule_id,
            &seed.file_id,
        ],
        "23514",
    )
    .await;

    let other_file = add_group_file(
        admin,
        seed.workspace_uid,
        seed.version_id,
        seed.cu_id,
        "g-stage1",
        "Other.bsl",
    )
    .await;
    let orphan = insert_bare_symbol(admin, &seed, seed.file_id, "orphan", None).await;
    let misplaced = insert_bare_symbol(admin, &seed, seed.file_id, "misplaced", None).await;
    admin
        .execute(
            "INSERT INTO symbol_declarations (
                workspace_uid, graph_version_id, symbol_id, file_id, declaration_role, start_line, end_line
             ) VALUES ($1, $2, $3, $4, 'primary', 1, 1)",
            &[base.0, base.1, &misplaced, &other_file],
        )
        .await
        .unwrap();
    let child = insert_bare_symbol(admin, &seed, seed.file_id, "child", Some(orphan)).await;

    admin
        .execute(
            "INSERT INTO adapter_manifests (
                adapter_name, adapter_version, component_kind, grammar_version, hash_scheme, ontology_version, capabilities
             ) VALUES ('onec', '0.0.0-ontology-2', 'syntax', 'test', 'bsl-n1n2-v1', '2.0', '{}')
             ON CONFLICT (adapter_name, adapter_version) DO NOTHING;",
            &[],
        )
        .await
        .unwrap();
    let foreign_cu = insert_cu(
        admin,
        seed.workspace_uid,
        seed.version_id,
        "1c:ext:Тест",
        "0.1.0",
        "{}",
    )
    .await;
    insert_cu(
        admin,
        seed.workspace_uid,
        seed.version_id,
        "1c:ext:Онтология",
        "0.0.0-ontology-2",
        ONEC_CAPABILITIES,
    )
    .await;
    let heuristic_rule: i32 = admin
        .query_one(
            "INSERT INTO resolution_rules (adapter_name, rule_code, rule_version, resolution_kind, confidence_model, description)
             VALUES ('core', 'core.test_heuristic', 1, 'heuristic', 'name_match_in_scope', 'тест этапа 1')
             ON CONFLICT (adapter_name, rule_code, rule_version) DO UPDATE SET description = EXCLUDED.description
             RETURNING id",
            &[],
        )
        .await
        .unwrap()
        .get(0);

    for (cu, kind, confidence, rule) in [
        (foreign_cu, "CALLS", "1.00", rule_id),
        (seed.cu_id, "POSSIBLY_CALLS", "0.50", heuristic_rule),
        (seed.cu_id, "CALLS", "0.30", rule_id),
    ] {
        let quoted = format!("'{kind}'");
        admin
            .execute(
                &edge_sql(&quoted, &quoted, confidence, "NULL"),
                &[
                    base.0,
                    base.1,
                    &cu,
                    &seed.symbol_id,
                    &seed.symbol_id,
                    &rule,
                    &seed.file_id,
                ],
            )
            .await
            .unwrap();
    }
    admin
        .execute(
            &edge_sql("'CONTAINS'", "'CONTAINS'", "1.00", "NULL"),
            &[
                base.0,
                base.1,
                &seed.cu_id,
                &seed.symbol_id,
                &child,
                &rule_id,
                &seed.file_id,
            ],
        )
        .await
        .unwrap();
    for (cu, file) in [(foreign_cu, seed.file_id), (seed.cu_id, other_file)] {
        admin
            .execute(
                "INSERT INTO symbol_occurrences (
                    workspace_uid, graph_version_id, compilation_unit_id, file_id, src_symbol_id,
                    raw_target_name, expected_edge_kind, line_number
                 ) VALUES ($1, $2, $3, $4, $5, 'X', 'CALLS', 1)",
                &[base.0, base.1, &cu, &file, &seed.symbol_id],
            )
            .await
            .unwrap();
    }

    let rejected = publish_version(writer, seed.workspace_uid, seed.version_id)
        .await
        .unwrap();
    assert!(!rejected.published);
    for code in [
        "symbol_without_primary_declaration",
        "definition_file_differs_from_primary",
        "contains_edge_parent_mismatch",
        "edge_cu_differs_from_src_cu",
        "occurrence_cu_differs_from_src_cu",
        "occurrence_file_outside_src_group",
        "cu_adapter_ontology_mismatch",
        "cu_capabilities_invalid",
        "heuristic_edge_without_evidence",
        "certain_edge_confidence_below_one",
    ] {
        assert!(
            violations_include(&rejected, code),
            "нет {code}: {:?}",
            rejected.violations
        );
    }
}

fn edge_sql(edge_kind: &str, core_kind: &str, confidence: &str, snippet: &str) -> String {
    format!(
        "INSERT INTO edges (
            workspace_uid, graph_version_id, compilation_unit_id,
            src_symbol_id, dst_workspace_uid, dst_version_id, dst_symbol_id,
            edge_kind, core_kind, confidence, resolution_rule_id, file_id, line_number, context_snippet
         ) VALUES ($1, $2, $3, $4, $1, $2, $5, {edge_kind}, {core_kind}, {confidence}, $6, $7, 1, {snippet})"
    )
}

async fn insert_bare_symbol(
    client: &Client,
    seed: &Seed,
    file_id: i64,
    name: &str,
    parent: Option<i64>,
) -> i64 {
    client
        .query_one(
            "INSERT INTO symbols (
                workspace_uid, graph_version_id, compilation_unit_id, definition_file_id, parent_symbol_id,
                symbol_key, logical_symbol_id, identity_source, name, fqn, kind, subkind, hash_scheme,
                start_line, end_line
             ) VALUES ($1, $2, $3, $4, $5, $6, gen_random_uuid(), 'new', $6, $6,
                       'callable', 'procedure', 'bsl-n1n2-v1', 1, 1)
             RETURNING id",
            &[&seed.workspace_uid, &seed.version_id, &seed.cu_id, &file_id, &parent, &name],
        )
        .await
        .unwrap()
        .get(0)
}

async fn layer_cases(
    admin: &mut Client,
    writer: &impl tokio_postgres::GenericClient,
    rule_id: i32,
) {
    let slug = format!("phase-a-base-{}", Uuid::new_v4().simple());
    let repository_uid: Uuid = admin
        .query_one(
            "INSERT INTO repositories (slug, display_name) VALUES ($1, $1) RETURNING repository_uid",
            &[&slug],
        )
        .await
        .unwrap()
        .get(0);
    let baseline = seed_workspace(
        admin,
        &format!("{slug}-base"),
        repository_uid,
        "baseline",
        None,
    )
    .await;
    let base = seed_staging(admin, Some(baseline), &format!("{slug}-base"), 1).await;
    let target = add_symbol_in_new_group(admin, &base, "g-dst", "Dst.bsl", "dst").await;
    admin
        .execute(
            "INSERT INTO edges (
                workspace_uid, graph_version_id, compilation_unit_id,
                src_symbol_id, dst_workspace_uid, dst_version_id, dst_symbol_id,
                edge_kind, core_kind, resolution_rule_id, file_id, line_number
             ) VALUES ($1, $2, $3, $4, $1, $2, $5, 'CALLS', 'CALLS', $6, $7, 1)",
            &[
                &base.workspace_uid,
                &base.version_id,
                &base.cu_id,
                &base.symbol_id,
                &target.symbol_id,
                &rule_id,
                &base.file_id,
            ],
        )
        .await
        .unwrap();
    let report = publish_version(writer, base.workspace_uid, base.version_id)
        .await
        .unwrap();
    assert!(report.published, "база слоя: {:?}", report.violations);

    // Инкремент того же проекта на ready-версии full разрешён триггером.
    // Раньше тест ждал отказ: проверка разошлась со схемой, результат графа не менялся.
    let same_project: i64 = admin
        .query_one(
            "INSERT INTO graph_versions (
                workspace_uid, version_number, ontology_version, layer_kind,
                overlay_base_workspace_uid, overlay_base_version_id
             ) VALUES ($1, 2, '1.0', 'overlay', $1, $2) RETURNING id",
            &[&baseline, &base.version_id],
        )
        .await
        .unwrap()
        .get(0);
    admin
        .execute("DELETE FROM graph_versions WHERE id = $1", &[&same_project])
        .await
        .unwrap();

    let staging = seed_staging(admin, Some(baseline), &format!("{slug}-base"), 3).await;
    expect_message(
        admin,
        "INSERT INTO graph_versions (
            workspace_uid, version_number, ontology_version, layer_kind,
            overlay_base_workspace_uid, overlay_base_version_id
         ) VALUES ($1, 1, '1.0', 'overlay', $2, $3)",
        &[&baseline, &baseline, &staging.version_id],
        "Слой должен опираться",
    )
    .await;

    let developer = seed_workspace(
        admin,
        &format!("{slug}-dev"),
        repository_uid,
        "developer",
        Some(baseline),
    )
    .await;
    expect_message(
        writer,
        "SELECT publish_version($1, $2)",
        &[&developer, &base.version_id],
        "не принадлежит проекту",
    )
    .await;

    let overlay = insert_overlay(admin, developer, baseline, base.version_id, 1).await;
    admin
        .execute(
            "INSERT INTO version_file_groups (
                workspace_uid, graph_version_id, group_key, content_key, semantic_digest
             ) VALUES ($1, $2, 'g-dst', 'ck-dst', 'sd-dst')",
            &[&developer, &overlay],
        )
        .await
        .unwrap();
    let rejected = publish_version(writer, developer, overlay).await.unwrap();
    assert!(
        violations_include(&rejected, "overlay_inherited_edge_dangling"),
        "{:?}",
        rejected.violations
    );

    let shadow = insert_overlay(admin, developer, baseline, base.version_id, 2).await;
    let own = add_symbol_in_new_group(
        admin,
        &Seed {
            workspace_uid: developer,
            version_id: shadow,
            cu_id: ensure_overlay_cu(admin, developer, shadow).await,
            file_id: 0,
            symbol_id: 0,
        },
        "g-dst",
        "Shadow.bsl",
        "shadow",
    )
    .await;
    admin
        .execute(
            "INSERT INTO edges (
                workspace_uid, graph_version_id, compilation_unit_id,
                src_symbol_id, dst_workspace_uid, dst_version_id, dst_symbol_id,
                edge_kind, core_kind, resolution_rule_id, file_id, line_number
             ) VALUES ($1, $2, $3, $4, $5, $6, $7, 'CALLS', 'CALLS', $8, $9, 1)",
            &[
                &developer,
                &shadow,
                &own.cu_id,
                &own.symbol_id,
                &baseline,
                &base.version_id,
                &target.symbol_id,
                &rule_id,
                &own.file_id,
            ],
        )
        .await
        .unwrap();
    let rejected = publish_version(writer, developer, shadow).await.unwrap();
    assert!(
        violations_include(&rejected, "overlay_edge_into_shadowed_base_group"),
        "{:?}",
        rejected.violations
    );

    let empty = insert_overlay(admin, developer, baseline, base.version_id, 3).await;
    let report = publish_version(writer, developer, empty).await.unwrap();
    assert!(report.published, "пустой слой: {:?}", report.violations);
    let view_ids = view_symbol_ids(admin, developer).await;
    let effective = effective_symbol_ids(admin, empty).await;
    assert_eq!(view_ids, effective);
    assert!(effective.contains(&base.symbol_id));
    assert!(effective.contains(&target.symbol_id));
    assert_eq!(
        view_count(
            admin,
            developer,
            "SELECT count(*)::bigint FROM v_current_edges"
        )
        .await,
        query_i64(
            admin,
            "SELECT count(*)::bigint FROM graph_effective_edges($1)",
            &[&empty]
        )
        .await
        .unwrap()
    );

    let foreign_repo = format!("{slug}-other");
    let foreign_repository: Uuid = admin
        .query_one(
            "INSERT INTO repositories (slug, display_name) VALUES ($1, $1) RETURNING repository_uid",
            &[&foreign_repo],
        )
        .await
        .unwrap()
        .get(0);
    let foreign_baseline =
        seed_workspace(admin, &foreign_repo, foreign_repository, "baseline", None).await;
    let foreign = seed_staging(admin, Some(foreign_baseline), &foreign_repo, 1).await;
    let report = publish_version(writer, foreign.workspace_uid, foreign.version_id)
        .await
        .unwrap();
    assert!(report.published, "чужая база: {:?}", report.violations);
    expect_message(
        admin,
        "INSERT INTO graph_versions (
            workspace_uid, version_number, ontology_version, layer_kind,
            overlay_base_workspace_uid, overlay_base_version_id
         ) VALUES ($1, 4, '1.0', 'overlay', $2, $3)",
        &[&developer, &foreign.workspace_uid, &foreign.version_id],
        "Слой должен опираться",
    )
    .await;
}

async fn views_match_effective(
    reader: &mut Client,
    admin: &Client,
    workspace_uid: Uuid,
    version_id: i64,
    symbol_id: i64,
) {
    let view_ids = view_symbol_ids(reader, workspace_uid).await;
    let effective = effective_symbol_ids(admin, version_id).await;
    assert_eq!(view_ids, effective);
    assert_eq!(view_ids, vec![symbol_id]);
    for (view_sql, fn_sql) in [
        (
            "SELECT count(*)::bigint FROM v_current_files",
            "SELECT count(*)::bigint FROM graph_effective_files($1)",
        ),
        (
            "SELECT count(*)::bigint FROM v_current_declarations",
            "SELECT count(*)::bigint FROM graph_effective_declarations($1)",
        ),
        (
            "SELECT count(*)::bigint FROM v_current_edges",
            "SELECT count(*)::bigint FROM graph_effective_edges($1)",
        ),
    ] {
        assert_eq!(
            view_count(reader, workspace_uid, view_sql).await,
            query_i64(admin, fn_sql, &[&version_id]).await.unwrap(),
            "{view_sql}"
        );
    }
}

/// Откат, архивация, токены и права — инварианты этапа 2, которых нет в проверках модели этапа 1.
async fn stage_2_invariants(
    admin: &Client,
    writer: &impl tokio_postgres::GenericClient,
    reader: &mut Client,
    left: &Seed,
    right: &Seed,
) {
    expect_message(
        writer,
        "UPDATE workspaces SET current_version_id = $1 WHERE workspace_uid = $2",
        &[&right.version_id, &left.workspace_uid],
        "permission denied",
    )
    .await;
    expect_message(
        writer,
        "UPDATE graph_versions SET status = 'ready' WHERE id = $1",
        &[&left.version_id],
        "permission denied",
    )
    .await;
    expect_message(
        writer,
        "DELETE FROM graph_versions WHERE id = $1",
        &[&left.version_id],
        "нельзя удалить",
    )
    .await;
    expect_message(
        reader,
        "SELECT publish_version($1, $2)",
        &[&left.workspace_uid, &left.version_id],
        "permission denied",
    )
    .await;
    expect_message(
        reader,
        "SELECT count(*) FROM workspaces",
        &[],
        "permission denied",
    )
    .await;
    expect_message(
        admin,
        "INSERT INTO graph_versions (workspace_uid, version_number, ontology_version, status)
         VALUES ($1, 90, '1.0', 'ready')",
        &[&left.workspace_uid],
        "только в статусе staging",
    )
    .await;

    expect_message(
        writer,
        "SELECT archive_version($1)",
        &[&left.version_id],
        "Нельзя архивировать",
    )
    .await;
    assert_eq!(version_status(admin, left.version_id).await, "ready");

    let next = seed_staging(admin, Some(left.workspace_uid), "phase-a-left", 4).await;
    let report = publish_version(writer, next.workspace_uid, next.version_id)
        .await
        .unwrap();
    assert!(report.published, "вторая версия: {:?}", report.violations);

    writer
        .execute(
            "UPDATE graph_versions SET is_pinned = true WHERE id = $1",
            &[&left.version_id],
        )
        .await
        .unwrap();
    archive_version(writer, left.version_id).await.unwrap();
    assert_eq!(
        version_status(admin, left.version_id).await,
        "ready",
        "закреплённую версию archive_version не архивирует"
    );
    writer
        .execute(
            "UPDATE graph_versions SET is_pinned = false WHERE id = $1",
            &[&left.version_id],
        )
        .await
        .unwrap();
    archive_version(writer, left.version_id).await.unwrap();
    assert_eq!(version_status(admin, left.version_id).await, "archived");

    rollback_to_version(writer, left.workspace_uid, left.version_id)
        .await
        .unwrap();
    assert_eq!(version_status(admin, left.version_id).await, "ready");
    assert_eq!(
        query_i64(
            admin,
            "SELECT current_version_id FROM workspaces WHERE workspace_uid = $1",
            &[&left.workspace_uid],
        )
        .await
        .unwrap(),
        left.version_id
    );

    let doomed = seed_staging(admin, Some(left.workspace_uid), "phase-a-left", 5).await;
    fail_version(writer, doomed.version_id, "обрыв сборки")
        .await
        .unwrap();
    assert_eq!(version_status(admin, doomed.version_id).await, "failed");
    fail_version(writer, left.version_id, "не должна сработать")
        .await
        .unwrap();
    assert_eq!(version_status(admin, left.version_id).await, "ready");
    expect_message(
        admin,
        "UPDATE graph_versions SET status = 'staging' WHERE id = $1",
        &[&doomed.version_id],
        "Недопустимый переход",
    )
    .await;
    expect_message(
        admin,
        "INSERT INTO symbols (
            workspace_uid, graph_version_id, compilation_unit_id, definition_file_id,
            symbol_key, logical_symbol_id, identity_source, name, fqn, kind, subkind, hash_scheme,
            start_line, end_line
         ) VALUES ($1, $2, $3, $4, 'failed-row', gen_random_uuid(), 'new', 'X', 'X', 'data', 'field', 'bsl-n1n2-v1', 1, 1)",
        &[&doomed.workspace_uid, &doomed.version_id, &doomed.cu_id, &doomed.file_id],
        "запись разрешена только в staging",
    )
    .await;
    expect_message(
        writer,
        "SELECT rollback_to_version($1, $2)",
        &[&left.workspace_uid, &doomed.version_id],
        "этого же проекта",
    )
    .await;
    expect_message(
        writer,
        "SELECT rollback_to_version($1, $2)",
        &[&left.workspace_uid, &right.version_id],
        "этого же проекта",
    )
    .await;

    let valid = Uuid::new_v4().simple().to_string();
    let expired = Uuid::new_v4().simple().to_string();
    let revoked = Uuid::new_v4().simple().to_string();
    admin
        .execute(
            "INSERT INTO mcp_access_tokens (workspace_uid, token_hash) VALUES ($1, $2)",
            &[&right.workspace_uid, &valid],
        )
        .await
        .unwrap();
    admin
        .execute(
            "INSERT INTO mcp_access_tokens (workspace_uid, token_hash, expires_at)
             VALUES ($1, $2, now() - interval '1 minute')",
            &[&right.workspace_uid, &expired],
        )
        .await
        .unwrap();
    admin
        .execute(
            "INSERT INTO mcp_access_tokens (workspace_uid, token_hash, revoked_at) VALUES ($1, $2, now())",
            &[&right.workspace_uid, &revoked],
        )
        .await
        .unwrap();
    assert_eq!(token_hits(reader, &valid).await, 1);
    assert_eq!(token_hits(reader, &expired).await, 0);
    assert_eq!(token_hits(reader, &revoked).await, 0);
    admin
        .execute(
            "INSERT INTO workspace_members (workspace_uid, db_role, access) VALUES ($1, 'other_mcp', 'read')",
            &[&right.workspace_uid],
        )
        .await
        .unwrap();
    assert_eq!(
        token_hits(reader, &valid).await,
        0,
        "роль вне участников не разрешает токен"
    );
    admin
        .execute(
            "DELETE FROM workspace_members WHERE workspace_uid = $1",
            &[&right.workspace_uid],
        )
        .await
        .unwrap();

    let logged = log_call(admin, reader, right.workspace_uid, right.version_id).await;
    assert_eq!(logged, 1);
    assert_eq!(log_call_without_workspace(admin, reader).await, 0);
    expect_message(
        writer,
        "UPDATE mcp_call_log SET tool_name = 'x' WHERE tool_name = 'phase-a-status'",
        &[],
        "permission denied",
    )
    .await;
    expect_message(
        writer,
        "DELETE FROM mcp_call_log WHERE tool_name = 'phase-a-status'",
        &[],
        "permission denied",
    )
    .await;
    expect_message(
        reader,
        "SELECT count(*) FROM mcp_call_log",
        &[],
        "permission denied",
    )
    .await;
    expect_message(
        reader,
        "SELECT count(*) FROM mcp_access_tokens",
        &[],
        "permission denied",
    )
    .await;
}

async fn version_status(client: &Client, version_id: i64) -> String {
    client
        .query_one(
            "SELECT status FROM graph_versions WHERE id = $1",
            &[&version_id],
        )
        .await
        .unwrap()
        .get(0)
}

async fn token_hits(reader: &Client, hash: &str) -> i64 {
    query_i64(
        reader,
        "SELECT count(*)::bigint FROM mcp_resolve_token($1)",
        &[&hash],
    )
    .await
    .unwrap()
}

async fn log_rows(admin: &Client, tool: &str) -> i64 {
    query_i64(
        admin,
        "SELECT count(*)::bigint FROM mcp_call_log WHERE tool_name = $1",
        &[&tool],
    )
    .await
    .unwrap()
}

async fn log_call(
    admin: &Client,
    reader: &mut Client,
    workspace_uid: Uuid,
    version_id: i64,
) -> i64 {
    let tx = reader.transaction().await.unwrap();
    tx.execute(
        "SELECT set_config('app.workspace_uid', $1, true)",
        &[&workspace_uid.to_string()],
    )
    .await
    .unwrap();
    tx.execute(
        "SELECT mcp_log_call('phase-a-status', 'h', $1, 3, 1, 10, false, 'ok')",
        &[&version_id],
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    log_rows(admin, "phase-a-status").await
}

async fn log_call_without_workspace(admin: &Client, reader: &Client) -> i64 {
    let before = log_rows(admin, "phase-a-none").await;
    reader
        .execute(
            "SELECT mcp_log_call('phase-a-none', 'h', NULL, 1, 0, 0, false, 'denied')",
            &[],
        )
        .await
        .unwrap();
    log_rows(admin, "phase-a-none").await - before
}

async fn views_are_project_scoped(reader: &mut Client, left: &Seed, right: &Seed) {
    assert_eq!(
        view_symbol_ids(reader, left.workspace_uid).await,
        vec![left.symbol_id]
    );
    assert_eq!(
        view_symbol_ids(reader, right.workspace_uid).await,
        vec![right.symbol_id]
    );
}

async fn copy_benchmark(admin: &Client, rule_id: i32) -> String {
    let seed = seed_staging(admin, None, "phase-a-copy", 1).await;
    // Обе таблицы создаются пустыми в этом прогоне. Живая `edges` уже с раздутыми индексами
    // после прошлых прогонов, и сравнение с ней завышает цену внешних ключей.
    prepare_bench_table(admin, "edges_bench_fk", true).await;
    prepare_bench_table(admin, "edges_bench_nofk", false).await;
    let fk_on = query_i64(
        admin,
        "SELECT count(*)::bigint FROM pg_constraint WHERE conrelid = 'edges_bench_fk'::regclass AND contype = 'f'",
        &[],
    )
    .await
    .unwrap();
    let fk_off = query_i64(
        admin,
        "SELECT count(*)::bigint FROM pg_constraint WHERE conrelid = 'edges_bench_nofk'::regclass AND contype = 'f'",
        &[],
    )
    .await
    .unwrap();
    let indexes_on = query_i64(
        admin,
        "SELECT count(*)::bigint FROM pg_index WHERE indrelid = 'edges_bench_fk'::regclass",
        &[],
    )
    .await
    .unwrap();
    let indexes_off = query_i64(
        admin,
        "SELECT count(*)::bigint FROM pg_index WHERE indrelid = 'edges_bench_nofk'::regclass",
        &[],
    )
    .await
    .unwrap();
    assert!(fk_on > 0 && fk_off == 0, "fk={fk_on} nofk={fk_off}");
    assert_eq!(indexes_on, indexes_off, "индексы замера должны совпадать");
    let mut with_fk = Vec::new();
    let mut without_fk = Vec::new();
    for round in 0..3 {
        admin
            .batch_execute("TRUNCATE edges_bench_fk, edges_bench_nofk")
            .await
            .unwrap();
        // Чередование порядка, чтобы кэш диска не доставался всегда одной таблице.
        if round % 2 == 0 {
            with_fk.push(copy_edges(admin, &seed, rule_id, "edges_bench_fk").await);
            without_fk.push(copy_edges(admin, &seed, rule_id, "edges_bench_nofk").await);
        } else {
            without_fk.push(copy_edges(admin, &seed, rule_id, "edges_bench_nofk").await);
            with_fk.push(copy_edges(admin, &seed, rule_id, "edges_bench_fk").await);
        }
    }
    admin
        .batch_execute("DROP TABLE edges_bench_fk, edges_bench_nofk")
        .await
        .unwrap();
    let fk_ms: Vec<u128> = with_fk.iter().map(|d| d.as_millis()).collect();
    let nofk_ms: Vec<u128> = without_fk.iter().map(|d| d.as_millis()).collect();
    let fk_median = median_ms(&fk_ms);
    let nofk_median = median_ms(&nofk_ms);
    let slowdown = fk_median as f64 / nofk_median as f64;
    format!(
        "rows={COPY_ROWS}\nrounds=3\nwith_fk_constraints={fk_on}\nwithout_fk_constraints=0\nindexes_each={indexes_on}\nwith_foreign_keys_ms={fk_ms:?}\nwithout_foreign_keys_ms={nofk_ms:?}\nwith_foreign_keys_median_ms={fk_median}\nwithout_foreign_keys_median_ms={nofk_median}\nslowdown_median={slowdown:.2}\nwith_foreign_keys_rows_per_sec={:.0}\nwithout_foreign_keys_rows_per_sec={:.0}\ndecision=keep_foreign_keys\nnote=Обе таблицы созданы пустыми в этом прогоне: те же индексы, CHECK, первичный ключ, триггер запрета записи вне staging и запись в WAL. Отличаются только внешние ключи. Три прогона, порядок таблиц чередуется. Ключи сохранены: проверка при вставке не даёт ребру сослаться на чужую версию.\n",
        COPY_ROWS as f64 / (fk_median as f64 / 1000.0),
        COPY_ROWS as f64 / (nofk_median as f64 / 1000.0),
    )
}

fn median_ms(samples: &[u128]) -> u128 {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    sorted[sorted.len() / 2]
}

async fn prepare_bench_table(admin: &Client, name: &str, copy_foreign_keys: bool) {
    admin
        .batch_execute(&format!(
            "DROP TABLE IF EXISTS {name};
             CREATE TABLE {name} (LIKE edges INCLUDING ALL);
             CREATE TRIGGER {name}_guard_ins
                 AFTER INSERT ON {name}
                 REFERENCING NEW TABLE AS new_rows
                 FOR EACH STATEMENT EXECUTE FUNCTION trg_guard_version_rows();"
        ))
        .await
        .unwrap();
    if !copy_foreign_keys {
        return;
    }
    // LIKE не копирует FOREIGN KEY. Определения берутся с edges, имена — новые: они уникальны в схеме.
    let defs = admin
        .query(
            "SELECT pg_get_constraintdef(oid) FROM pg_constraint
             WHERE conrelid = 'edges'::regclass AND contype = 'f'
             ORDER BY oid",
            &[],
        )
        .await
        .unwrap();
    for (i, row) in defs.iter().enumerate() {
        let def: String = row.get(0);
        admin
            .batch_execute(&format!(
                "ALTER TABLE {name} ADD CONSTRAINT {name}_f{i} {def}"
            ))
            .await
            .unwrap();
    }
}

const COPY_ROWS: usize = 10_000;

async fn copy_edges(
    client: &Client,
    seed: &Seed,
    rule_id: i32,
    table: &str,
) -> std::time::Duration {
    let mut payload = String::new();
    for line in 1..=COPY_ROWS {
        payload.push_str(&format!(
            "{}\t{}\t{}\t\\N\t{}\t{}\t{}\t{}\tCALLS\tCALLS\t1.00\t{}\t\\N\t{}\t{}\t\\N\n",
            seed.workspace_uid,
            seed.version_id,
            seed.cu_id,
            seed.symbol_id,
            seed.workspace_uid,
            seed.version_id,
            seed.symbol_id,
            rule_id,
            seed.file_id,
            line,
        ));
    }
    let sql = format!(
        "COPY {table} (
            workspace_uid, graph_version_id, compilation_unit_id, occurrence_id,
            src_symbol_id, dst_workspace_uid, dst_version_id, dst_symbol_id,
            edge_kind, core_kind, confidence, resolution_rule_id, evidence,
            file_id, line_number, context_snippet
         ) FROM STDIN"
    );
    let sink = client.copy_in(&sql).await.unwrap();
    let mut sink = std::pin::pin!(sink);
    let started = Instant::now();
    sink.send(bytes::Bytes::from(payload)).await.unwrap();
    let copied = sink.finish().await.unwrap();
    let elapsed = started.elapsed();
    assert_eq!(copied, COPY_ROWS as u64);
    elapsed
}

struct Seed {
    workspace_uid: Uuid,
    version_id: i64,
    cu_id: i64,
    file_id: i64,
    symbol_id: i64,
}

struct SymbolRef {
    cu_id: i64,
    file_id: i64,
    symbol_id: i64,
}

async fn seed_workspace(
    client: &Client,
    slug: &str,
    repository_uid: Uuid,
    kind: &str,
    baseline: Option<Uuid>,
) -> Uuid {
    client
        .query_one(
            "INSERT INTO workspaces (
                slug, display_name, root_path, host_id, repository_uid, workspace_kind,
                baseline_workspace_uid, primary_stack
             ) VALUES ($1, $1, $2, 'test', $3, $4, $5, '1c')
             RETURNING workspace_uid",
            &[
                &slug,
                &format!("C:/phase-a/{slug}"),
                &repository_uid,
                &kind,
                &baseline,
            ],
        )
        .await
        .unwrap()
        .get(0)
}

async fn seed_staging(
    client: &Client,
    workspace_uid: Option<Uuid>,
    slug: &str,
    version_number: i32,
) -> Seed {
    let workspace_uid = match workspace_uid {
        Some(uid) => uid,
        None => client
            .query_one(
                "INSERT INTO workspaces (slug, display_name, root_path, host_id, primary_stack)
                 VALUES ($1, $1, $2, 'test', '1c') RETURNING workspace_uid",
                &[&slug.to_string(), &format!("C:/phase-a/{slug}")],
            )
            .await
            .unwrap()
            .get(0),
    };
    let version_id: i64 = client
        .query_one(
            "INSERT INTO graph_versions (workspace_uid, version_number, ontology_version)
             VALUES ($1, $2, '1.0') RETURNING id",
            &[&workspace_uid, &version_number],
        )
        .await
        .unwrap()
        .get(0);
    let placed = place_symbol(
        client,
        workspace_uid,
        version_id,
        "g-src",
        "Src.bsl",
        "src",
        None,
    )
    .await;
    Seed {
        workspace_uid,
        version_id,
        cu_id: placed.cu_id,
        file_id: placed.file_id,
        symbol_id: placed.symbol_id,
    }
}

struct Placed {
    cu_id: i64,
    file_id: i64,
    symbol_id: i64,
}

async fn place_symbol(
    client: &Client,
    workspace_uid: Uuid,
    version_id: i64,
    group_key: &str,
    path: &str,
    name: &str,
    cu_id: Option<i64>,
) -> Placed {
    let cu_id = match cu_id {
        Some(id) => id,
        None => ensure_overlay_cu(client, workspace_uid, version_id).await,
    };
    let group_id: i64 = client
        .query_one(
            "INSERT INTO version_file_groups (
                workspace_uid, graph_version_id, group_key, content_key, semantic_digest
             ) VALUES ($1, $2, $3, $3, $3) RETURNING id",
            &[&workspace_uid, &version_id, &group_key],
        )
        .await
        .unwrap()
        .get(0);
    let blob_id: i64 = client
        .query_one(
            "INSERT INTO content_blobs (content_hash, size_bytes, line_count)
             VALUES ($1, 1, 1) RETURNING id",
            &[&format!("phase-a-{version_id}-{group_key}-{path}")],
        )
        .await
        .unwrap()
        .get(0);
    let file_id: i64 = client
        .query_one(
            "INSERT INTO version_files (
                workspace_uid, graph_version_id, group_id, relative_path, blob_id, file_format, size_bytes
             ) VALUES ($1, $2, $3, $4, $5, 'bsl', 1) RETURNING id",
            &[&workspace_uid, &version_id, &group_id, &path, &blob_id],
        )
        .await
        .unwrap()
        .get(0);
    client
        .execute(
            "INSERT INTO compilation_unit_files (workspace_uid, graph_version_id, compilation_unit_id, file_id)
             VALUES ($1, $2, $3, $4)",
            &[&workspace_uid, &version_id, &cu_id, &file_id],
        )
        .await
        .unwrap();
    let symbol_id: i64 = client
        .query_one(
            "INSERT INTO symbols (
                workspace_uid, graph_version_id, compilation_unit_id, definition_file_id,
                symbol_key, logical_symbol_id, identity_source, name, fqn, kind, subkind, hash_scheme,
                start_line, end_line
             ) VALUES (
                $1, $2, $3, $4, $5, gen_random_uuid(), 'new', $6, $5, 'callable', 'procedure', 'bsl-n1n2-v1', 1, 1
             ) RETURNING id",
            &[
                &workspace_uid,
                &version_id,
                &cu_id,
                &file_id,
                &format!("callable/procedure|{name}||"),
                &name,
            ],
        )
        .await
        .unwrap()
        .get(0);
    client
        .execute(
            "INSERT INTO symbol_declarations (
                workspace_uid, graph_version_id, symbol_id, file_id, declaration_role, start_line, end_line
             ) VALUES ($1, $2, $3, $4, 'primary', 1, 1)",
            &[&workspace_uid, &version_id, &symbol_id, &file_id],
        )
        .await
        .unwrap();
    Placed {
        cu_id,
        file_id,
        symbol_id,
    }
}

async fn add_group_file(
    client: &Client,
    workspace_uid: Uuid,
    version_id: i64,
    cu_id: i64,
    group_key: &str,
    path: &str,
) -> i64 {
    let placed = place_symbol(
        client,
        workspace_uid,
        version_id,
        group_key,
        path,
        group_key,
        Some(cu_id),
    )
    .await;
    placed.file_id
}

async fn add_symbol_in_new_group(
    client: &Client,
    seed: &Seed,
    group_key: &str,
    path: &str,
    name: &str,
) -> SymbolRef {
    let cu_id = if seed.cu_id == 0 {
        None
    } else {
        Some(seed.cu_id)
    };
    let placed = place_symbol(
        client,
        seed.workspace_uid,
        seed.version_id,
        group_key,
        path,
        name,
        cu_id,
    )
    .await;
    SymbolRef {
        cu_id: placed.cu_id,
        file_id: placed.file_id,
        symbol_id: placed.symbol_id,
    }
}

/// Ожидаемый профиль onec-native (Этап 7, раздел 3.0.1): все возможности раздела 5.1 Этапа 1.
const ONEC_CAPABILITIES: &str = r#"{
    "definitions": "exact", "references": "heuristic", "calls": "mixed", "types": "inferred",
    "inheritance": "not_applicable", "overloads": "not_applicable", "build_context": "project_aware",
    "metadata_edges": "platform_specific", "dynamic_constructs": "flagged", "incremental_parse": "supported"
}"#;

async fn ensure_overlay_cu(client: &Client, workspace_uid: Uuid, version_id: i64) -> i64 {
    insert_cu(
        client,
        workspace_uid,
        version_id,
        "1c:main",
        "0.1.0",
        ONEC_CAPABILITIES,
    )
    .await
}

async fn insert_cu(
    client: &Client,
    workspace_uid: Uuid,
    version_id: i64,
    cu_key: &str,
    adapter_version: &str,
    capabilities: &str,
) -> i64 {
    client
        .query_one(
            "INSERT INTO compilation_units (
                workspace_uid, graph_version_id, cu_key, language, build_profile_hash,
                adapter_name, adapter_version, semantic_provider, semantic_provider_version, capabilities
             ) VALUES ($1, $2, $3, '1c', 'p', 'onec', $4, 'onec-native', '0.1.0', $5::text::jsonb)
             RETURNING id",
            &[&workspace_uid, &version_id, &cu_key, &adapter_version, &capabilities],
        )
        .await
        .unwrap()
        .get(0)
}

async fn insert_overlay(
    client: &Client,
    developer: Uuid,
    baseline: Uuid,
    base_version: i64,
    version_number: i32,
) -> i64 {
    client
        .query_one(
            "INSERT INTO graph_versions (
                workspace_uid, version_number, ontology_version, layer_kind,
                overlay_base_workspace_uid, overlay_base_version_id
             ) VALUES ($1, $2, '1.0', 'overlay', $3, $4) RETURNING id",
            &[&developer, &version_number, &baseline, &base_version],
        )
        .await
        .unwrap()
        .get(0)
}

async fn ensure_catalog(client: &Client) -> i32 {
    client
        .batch_execute(
            "INSERT INTO adapter_manifests (
                adapter_name, adapter_version, component_kind, grammar_version, hash_scheme, ontology_version, capabilities
             ) VALUES
                ('onec', '0.1.0', 'syntax', 'test', 'bsl-n1n2-v1', '1.0', '{}'),
                ('onec-native', '0.1.0', 'semantic', '-', '-', '1.0', '{\"calls\":\"exact\"}')
             ON CONFLICT (adapter_name, adapter_version) DO NOTHING;
             INSERT INTO resolution_rules (
                adapter_name, rule_code, rule_version, resolution_kind, confidence_model, description
             ) VALUES ('core', 'core.contains', 1, 'exact', 'const:1.00', 'тест фазы А')
             ON CONFLICT (adapter_name, rule_code, rule_version) DO NOTHING;",
        )
        .await
        .unwrap();
    client
        .query_one(
            "SELECT id FROM resolution_rules WHERE adapter_name = 'core' AND rule_code = 'core.contains'",
            &[],
        )
        .await
        .unwrap()
        .get(0)
}

async fn reader_claims(admin: &Client, reader: &mut Client, ws: Uuid) {
    let owner: String = admin
        .query_one(
            "SELECT pg_get_userbyid(proowner) FROM pg_proc WHERE proname = 'mcp_claim' AND pronargs = 5",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(owner, "graph_owner");
    assert!(
        reader
            .query("SELECT path FROM agent_claims", &[])
            .await
            .is_err(),
        "graph_reader не читает таблицу занятий"
    );

    let secret = "cl_phase_a_secret";
    assert!(claim(reader, ws, "crates/a.rs", "alice", secret).await);
    assert!(claim(reader, ws, "crates/a.rs", "alice", secret).await);
    assert!(!claim(reader, ws, "crates/a.rs", "bob", "other-secret").await);

    let tx = claim_tx(reader, ws).await;
    let err = tx
        .query(
            "SELECT taken FROM mcp_claim($1, $2, $3, $4, $5)",
            &[&"crates/a.rs", &"", &"alice", &"ещё", &"wrong"],
        )
        .await
        .unwrap_err();
    assert!(
        err.as_db_error()
            .unwrap()
            .message()
            .contains("неверный secret")
    );
    tx.rollback().await.unwrap();

    let tx = claim_tx(reader, ws).await;
    let rows = tx
        .query("SELECT path, holder FROM mcp_claims()", &[])
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get::<_, String>(0), "crates/a.rs");
    assert_eq!(rows[0].get::<_, String>(1), "alice");
    tx.commit().await.unwrap();

    let tx = claim_tx(reader, ws).await;
    let released: bool = tx
        .query_one(
            "SELECT mcp_release($1, $2, $3)",
            &[&"crates/a.rs", &"alice", &secret],
        )
        .await
        .unwrap()
        .get(0);
    assert!(released);
    tx.commit().await.unwrap();

    let tx = claim_tx(reader, ws).await;
    let left: i64 = tx
        .query_one("SELECT count(*) FROM mcp_claims()", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(left, 0);
    tx.commit().await.unwrap();
}

async fn claim(reader: &mut Client, ws: Uuid, path: &str, holder: &str, secret: &str) -> bool {
    let tx = claim_tx(reader, ws).await;
    let taken: bool = tx
        .query_one(
            "SELECT taken FROM mcp_claim($1, $2, $3, $4, $5)",
            &[&path, &"", &holder, &"правка", &secret],
        )
        .await
        .unwrap()
        .get(0);
    tx.commit().await.unwrap();
    taken
}

async fn claim_tx(reader: &mut Client, ws: Uuid) -> tokio_postgres::Transaction<'_> {
    let tx = reader.transaction().await.unwrap();
    tx.execute(
        "SELECT set_config('app.workspace_uid', $1, true)",
        &[&ws.to_string()],
    )
    .await
    .unwrap();
    tx
}

async fn view_count(reader: &mut Client, workspace_uid: Uuid, sql: &str) -> i64 {
    let tx = reader.transaction().await.unwrap();
    tx.execute(
        "SELECT set_config('app.workspace_uid', $1, true)",
        &[&workspace_uid.to_string()],
    )
    .await
    .unwrap();
    let n: i64 = tx.query_one(sql, &[]).await.unwrap().get(0);
    n
}

async fn view_symbol_ids(reader: &mut Client, workspace_uid: Uuid) -> Vec<i64> {
    let tx = reader.transaction().await.unwrap();
    tx.execute(
        "SELECT set_config('app.workspace_uid', $1, true)",
        &[&workspace_uid.to_string()],
    )
    .await
    .unwrap();
    let rows = tx
        .query(
            "SELECT symbol_id FROM v_current_symbols ORDER BY symbol_id",
            &[],
        )
        .await
        .unwrap();
    rows.into_iter().map(|row| row.get(0)).collect()
}

async fn effective_symbol_ids(client: &Client, version_id: i64) -> Vec<i64> {
    let rows = client
        .query(
            "SELECT id FROM graph_effective_symbols($1) ORDER BY id",
            &[&version_id],
        )
        .await
        .unwrap();
    rows.into_iter().map(|row| row.get(0)).collect()
}

fn violations_include(report: &PublishReport, code: &str) -> bool {
    report.violations.as_array().is_some_and(|items| {
        items
            .iter()
            .any(|item| item.get("check").and_then(|v| v.as_str()) == Some(code))
    })
}

async fn expect_message(
    client: &impl tokio_postgres::GenericClient,
    sql: &str,
    params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    needle: &str,
) {
    let err = client.execute(sql, params).await.expect_err(needle);
    let message = err
        .as_db_error()
        .map(|db| db.message().to_string())
        .unwrap_or_else(|| err.to_string());
    assert!(
        message.contains(needle),
        "ждали «{needle}», получили «{message}»"
    );
}

async fn expect_sqlstate(
    client: &impl tokio_postgres::GenericClient,
    sql: &str,
    params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    code: &str,
) {
    let err = client.execute(sql, params).await.expect_err(code);
    let got = err.code().map(|c| c.code()).unwrap_or("");
    assert_eq!(got, code, "{err}");
}

async fn cleanup(client: &Client) {
    client
        .batch_execute(
            "DELETE FROM workspaces WHERE slug LIKE 'phase-a-%' OR root_path LIKE 'C:/phase-a/%';
             DELETE FROM repositories WHERE slug LIKE 'phase-a-%';
             DELETE FROM content_blobs WHERE content_hash LIKE 'phase-a-%';
             DELETE FROM mcp_call_log WHERE tool_name LIKE 'phase-a-%';",
        )
        .await
        .unwrap();
}
