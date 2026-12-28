use super::*;
use serde_json::json;

struct TestDatabase {
  config: ConnectionConfig,
}

impl TestDatabase {
  fn new(sql: &str) -> Self {
    let path = std::env::temp_dir().join(format!("dbconnector-sync-{}.sqlite", uuid::Uuid::new_v4()));
    let config = ConnectionConfig {
      kind: DbKind::Sqlite,
      database: path.to_string_lossy().into_owned(),
      ..ConnectionConfig::default()
    };
    open_sqlite(&config).unwrap().execute_batch(sql).unwrap();
    Self { config }
  }

  fn execute(&self, sql: &str) {
    open_sqlite(&self.config).unwrap().execute_batch(sql).unwrap();
  }
}

impl Drop for TestDatabase {
  fn drop(&mut self) {
    let _ = std::fs::remove_file(&self.config.database);
  }
}

fn options(insert_new: bool, update_changed: bool, delete_extra: bool) -> DataSyncOpts {
  DataSyncOpts { insert_new, update_changed, delete_extra }
}

fn data_config() -> SyncConfig {
  SyncConfig { sync_mode: "data".into(), tables: vec!["items".into()], ..SyncConfig::default() }
}

#[test]
fn disabled_operations_do_not_inflate_planned_counts() {
  let target = ConnectionConfig { kind: DbKind::Sqlite, ..ConnectionConfig::default() };
  let result = generate_data_sql(&target, "items", &[json!({"id": 1, "name": "new"}), json!({"id": 2, "name": "added"})],
    &[json!({"id": 1, "name": "old"}), json!({"id": 3, "name": "extra"})], &["id".into()], &options(false, false, false)).unwrap();
  assert!(result.sqls.is_empty());
  assert_eq!((result.new_rows, result.updated_rows, result.deleted_rows), (0, 0, 0));
}

#[test]
fn differences_generate_selected_operations() {
  let target = ConnectionConfig { kind: DbKind::Sqlite, ..ConnectionConfig::default() };
  let result = generate_data_sql(&target, "items", &[json!({"id": 1, "name": "new"}), json!({"id": 2, "name": "added"})],
    &[json!({"id": 1, "name": "old"}), json!({"id": 3, "name": "extra"})], &["id".into()], &options(true, true, true)).unwrap();
  assert_eq!((result.new_rows, result.updated_rows, result.deleted_rows), (1, 1, 1));
  assert_eq!(result.sqls.len(), 3);
}

#[test]
fn missing_null_duplicate_and_empty_keys_are_rejected() {
  let pk = vec!["id".to_string()];
  for rows in [vec![json!({"name": "missing"})], vec![json!({"id": null})], vec![json!({"id": 1}), json!({"id": 1})]] {
    assert!(validate_row_keys(&rows, &pk, "源表").is_err());
  }
  assert!(validate_row_keys(&[], &[], "源表").is_err());
}

#[test]
fn composite_keys_preserve_types_and_delimiters() {
  let pk = vec!["a".into(), "b".into()];
  let rows = vec![json!({"a": "x|y", "b": "z"}), json!({"a": "x", "b": "y|z"}), json!({"a": 1, "b": "z"}), json!({"a": "1", "b": "z"})];
  validate_row_keys(&rows, &pk, "源表").unwrap();
  let keys: HashSet<_> = rows.iter().map(|row| pk_key_of(&pk, row.as_object().unwrap())).collect();
  assert_eq!(keys.len(), 4);
}

#[test]
fn row_limit_rejects_truncation_and_order_is_deterministic() {
  assert!(ensure_complete_rows(vec![json!(null); MAX_SYNC_ROWS as usize + 1], "items").is_err());
  assert_eq!(ensure_complete_rows(vec![json!({"id": 2}), json!({"id": 1})], "items").unwrap(),
    ensure_complete_rows(vec![json!({"id": 1}), json!({"id": 2})], "items").unwrap());
  assert_eq!(ensure_complete_rows(vec![json!(null); MAX_SYNC_ROWS as usize], "items").unwrap().len(), MAX_SYNC_ROWS as usize);
}

#[test]
fn datetime_and_precision_mapping_are_preserved() {
  assert_eq!(categorize(DbKind::MySql, "datetime(6)"), TypeCat::DateTime);
  assert_eq!(mapped_type(DbKind::MySql, "decimal(18,6)", DbKind::MySql), "decimal(18,6)");
  assert_eq!(mapped_type(DbKind::Postgres, "numeric(18,6)", DbKind::MySql), "DECIMAL(18,6)");
  assert_eq!(mapped_type(DbKind::MySql, "datetime(6)", DbKind::Postgres), "TIMESTAMP");
}

#[test]
fn mysql_column_changes_do_not_silently_remove_defaults_or_auto_increment() {
  let config = ConnectionConfig { kind: DbKind::MySql, database: "main".into(), ..ConnectionConfig::default() };
  let source_column = SyncColumn { name: "id".into(), data_type: "bigint".into(), nullable: false, is_pk: true, default_value: None, extra: String::new() };
  let target_column = SyncColumn { data_type: "int".into(), extra: "auto_increment".into(), ..source_column.clone() };
  assert!(generate_structure_diff_sql(&config, &config, &[source_column.clone()], &[target_column], "items", false).is_err());
  let target_column = SyncColumn { data_type: "int".into(), default_value: Some("0".into()), ..source_column.clone() };
  assert!(generate_structure_diff_sql(&config, &config, &[source_column], &[target_column], "items", false).is_err());
}

#[test]
fn invalid_modes_empty_tables_and_colliding_targets_are_rejected() {
  let source = ConnectionConfig { kind: DbKind::MySql, database: "source".into(), ..ConnectionConfig::default() };
  let target = ConnectionConfig { database: "target".into(), ..source.clone() };
  for config in [SyncConfig { sync_mode: "invalid".into(), ..data_config() },
    SyncConfig { tables: vec![], ..data_config() },
    SyncConfig { tables: vec!["a.items".into(), "b.items".into()], ..data_config() }] {
    assert!(validate_sync_config(&source, &target, &config).is_err());
  }
  validate_sync_config(&source, &target, &data_config()).unwrap();
}

#[test]
fn aliases_to_same_database_are_rejected() {
  let source = ConnectionConfig { kind: DbKind::MySql, host: "db.example".into(), database: "main".into(), ..ConnectionConfig::default() };
  let target = ConnectionConfig { id: "other-id".into(), port: Some(3306), ..source.clone() };
  assert!(validate_sync_config(&source, &target, &data_config()).is_err());
  let sqlite = TestDatabase::new("");
  assert!(validate_sync_config(&sqlite.config, &sqlite.config, &data_config()).is_err());
  let directory = tempfile::tempdir_in(std::path::Path::new(&sqlite.config.database).parent().unwrap()).unwrap();
  let alias = directory.path().join("other.db");
  std::fs::hard_link(&sqlite.config.database, &alias).unwrap();
  let target = ConnectionConfig { database: alias.to_string_lossy().into_owned(), ..sqlite.config.clone() };
  assert!(validate_sync_config(&sqlite.config, &target, &data_config()).is_err());
}

#[test]
fn concurrent_runs_are_rejected_and_guard_releases() {
  let guard = SyncRunGuard::acquire().unwrap();
  assert!(SyncRunGuard::acquire().is_err());
  drop(guard);
  assert!(SyncRunGuard::acquire().is_ok());
}

#[tokio::test]
async fn sqlite_sync_is_idempotent() {
  let source = TestDatabase::new("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO items VALUES (1, 'new'), (2, 'added');");
  let target = TestDatabase::new("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO items VALUES (1, 'old'), (3, 'extra');");
  let config = SyncConfig { delete_extra: true, ..data_config() };
  let plan = build_table_plan(&source.config, &target.config, &config, "items", &SyncHandle::Sqlite, &SyncHandle::Sqlite).await.unwrap();
  assert_eq!((plan.new_rows, plan.updated_rows, plan.deleted_rows), (1, 1, 1));
  assert!(validate_preview(&[plan.clone()], &[plan.clone()], false).is_err());
  validate_preview(&[plan.clone()], &[plan.clone()], true).unwrap();
  execute_sql_batch(&target.config, &SyncHandle::Sqlite, &plan.all_sql, None).await.unwrap();
  let next = build_table_plan(&source.config, &target.config, &config, "items", &SyncHandle::Sqlite, &SyncHandle::Sqlite).await.unwrap();
  assert!(next.all_sql.is_empty());
  assert_eq!(next.unchanged_rows, 2);
}

#[tokio::test]
async fn stale_preview_detects_changes_even_when_generated_sql_is_unchanged() {
  let source = TestDatabase::new("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO items VALUES (1, 'new');");
  let target = TestDatabase::new("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO items VALUES (1, 'old');");
  let plan = build_table_plan(&source.config, &target.config, &data_config(), "items", &SyncHandle::Sqlite, &SyncHandle::Sqlite).await.unwrap();
  target.execute("UPDATE items SET name = 'changed-again';");
  let changed = build_table_plan(&source.config, &target.config, &data_config(), "items", &SyncHandle::Sqlite, &SyncHandle::Sqlite).await.unwrap();
  assert_eq!(plan.all_sql, changed.all_sql);
  assert!(validate_preview(&[changed], &[plan], true).is_err());
}

#[tokio::test]
async fn truncate_always_reinserts_even_if_legacy_insert_option_is_disabled() {
  let source = TestDatabase::new("CREATE TABLE items (id INTEGER PRIMARY KEY); INSERT INTO items VALUES (1);");
  let target = TestDatabase::new("CREATE TABLE items (id INTEGER PRIMARY KEY); INSERT INTO items VALUES (2), (3);");
  let config = SyncConfig { truncate_target: true, insert_new: false, ..data_config() };
  let plan = build_table_plan(&source.config, &target.config, &config, "items", &SyncHandle::Sqlite, &SyncHandle::Sqlite).await.unwrap();
  assert_eq!((plan.new_rows, plan.deleted_rows), (1, 2));
  execute_sql_batch(&target.config, &SyncHandle::Sqlite, &plan.all_sql, None).await.unwrap();
  assert_eq!(fetch_rows(&target.config, &SyncHandle::Sqlite, "items").await.unwrap(), vec![json!({"id": 1})]);
}

#[tokio::test]
async fn failed_batch_rolls_back_delete_and_prior_inserts() {
  let target = TestDatabase::new("CREATE TABLE items (id INTEGER PRIMARY KEY); INSERT INTO items VALUES (99);");
  let sqls = vec!["DELETE FROM items;".into(), "INSERT INTO items VALUES (1);".into(), "INSERT INTO items VALUES (1);".into()];
  assert!(execute_sql_batch(&target.config, &SyncHandle::Sqlite, &sqls, None).await.is_err());
  assert_eq!(fetch_rows(&target.config, &SyncHandle::Sqlite, "items").await.unwrap(), vec![json!({"id": 99})]);
}

#[tokio::test]
async fn failed_batch_rolls_back_ddl_and_enforces_foreign_keys() {
  let target = TestDatabase::new("CREATE TABLE parent (id INTEGER PRIMARY KEY); CREATE TABLE child (parent_id INTEGER REFERENCES parent(id));");
  let sqls = vec!["CREATE TABLE scratch (id INTEGER);".into(), "INSERT INTO child VALUES (999);".into()];
  assert!(execute_sql_batch(&target.config, &SyncHandle::Sqlite, &sqls, None).await.is_err());
  assert!(!table_exists(&target.config, &SyncHandle::Sqlite, "scratch").await.unwrap());
}

#[tokio::test]
async fn nonempty_keyless_targets_are_blocked() {
  let source = TestDatabase::new("CREATE TABLE items (name TEXT); INSERT INTO items VALUES ('source');");
  let target = TestDatabase::new("CREATE TABLE items (name TEXT); INSERT INTO items VALUES ('target');");
  assert!(build_table_plan(&source.config, &target.config, &data_config(), "items", &SyncHandle::Sqlite, &SyncHandle::Sqlite).await.is_err());
}

#[tokio::test]
async fn binary_values_are_not_silently_converted_to_text() {
  let source = TestDatabase::new("CREATE TABLE items (data BLOB); INSERT INTO items VALUES (X'0011FF');");
  assert!(fetch_rows(&source.config, &SyncHandle::Sqlite, "items").await.is_err());
}

#[tokio::test]
async fn empty_source_deletion_requires_explicit_confirmation() {
  let source = TestDatabase::new("CREATE TABLE items (id INTEGER PRIMARY KEY);");
  let target = TestDatabase::new("CREATE TABLE items (id INTEGER PRIMARY KEY); INSERT INTO items VALUES (1), (2);");
  let config = SyncConfig { delete_extra: true, ..data_config() };
  let plan = build_table_plan(&source.config, &target.config, &config, "items", &SyncHandle::Sqlite, &SyncHandle::Sqlite).await.unwrap();
  assert_eq!(plan.deleted_rows, 2);
  assert!(validate_preview(&[plan.clone()], &[plan.clone()], false).is_err());
  execute_sql_batch(&target.config, &SyncHandle::Sqlite, &plan.all_sql, None).await.unwrap();
  assert!(fetch_rows(&target.config, &SyncHandle::Sqlite, "items").await.unwrap().is_empty());
}

#[tokio::test]
async fn missing_target_table_is_rejected_in_data_only_mode() {
  let source = TestDatabase::new("CREATE TABLE items (id INTEGER PRIMARY KEY);");
  let target = TestDatabase::new("");
  assert!(build_table_plan(&source.config, &target.config, &data_config(), "items", &SyncHandle::Sqlite, &SyncHandle::Sqlite).await.is_err());
  assert!(!table_exists(&target.config, &SyncHandle::Sqlite, "items").await.unwrap());
}

#[tokio::test]
async fn structure_and_data_create_then_repeat_is_idempotent() {
  let source = TestDatabase::new("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO items VALUES (1, 'value');");
  let target = TestDatabase::new("");
  let config = SyncConfig { sync_mode: "structureAndData".into(), ..data_config() };
  let plan = build_table_plan(&source.config, &target.config, &config, "items", &SyncHandle::Sqlite, &SyncHandle::Sqlite).await.unwrap();
  assert!(plan.will_create_table);
  execute_sql_batch(&target.config, &SyncHandle::Sqlite, &plan.all_sql, None).await.unwrap();
  let repeat = build_table_plan(&source.config, &target.config, &config, "items", &SyncHandle::Sqlite, &SyncHandle::Sqlite).await.unwrap();
  assert!(repeat.all_sql.is_empty());
}

#[tokio::test]
async fn actual_large_table_is_not_silently_truncated_for_sync() {
  let source = TestDatabase::new("CREATE TABLE items (id INTEGER PRIMARY KEY); WITH RECURSIVE numbers(id) AS (SELECT 1 UNION ALL SELECT id + 1 FROM numbers WHERE id < 100001) INSERT INTO items SELECT id FROM numbers;");
  assert!(fetch_sync_rows(&source.config, &SyncHandle::Sqlite, "items").await.is_err());
  assert_eq!(fetch_rows(&source.config, &SyncHandle::Sqlite, "items").await.unwrap().len(), MAX_SYNC_ROWS as usize);
}

#[tokio::test]
async fn changing_target_identity_invalidates_preview_without_exposing_credentials() {
  let source = TestDatabase::new("CREATE TABLE items (id INTEGER PRIMARY KEY); INSERT INTO items VALUES (1);");
  let target = TestDatabase::new("CREATE TABLE items (id INTEGER PRIMARY KEY);");
  let plan = build_table_plan(&source.config, &target.config, &data_config(), "items", &SyncHandle::Sqlite, &SyncHandle::Sqlite).await.unwrap();
  let changed_target = ConnectionConfig { id: "another-connection".into(), password: Some("private-secret".into()), ..target.config.clone() };
  let changed = build_table_plan(&source.config, &changed_target, &data_config(), "items", &SyncHandle::Sqlite, &SyncHandle::Sqlite).await.unwrap();
  assert_eq!(plan.all_sql, changed.all_sql);
  assert!(validate_preview(&[changed], &[plan], true).is_err());
  assert!(!connection_identity(&changed_target).to_string().contains("private-secret"));
}

#[test]
fn read_only_target_is_rejected_by_sync_validation() {
  let source = TestDatabase::new("CREATE TABLE items (id INTEGER PRIMARY KEY);");
  let target_db = TestDatabase::new("CREATE TABLE items (id INTEGER PRIMARY KEY);");
  let mut target = target_db.config.clone();
  target.read_only = Some(true);
  let mut cfg = data_config();
  cfg.tables = vec!["items".into()];
  assert!(validate_sync_config(&source.config, &target, &cfg).is_err());
}

#[tokio::test]
async fn fk_dependency_orders_parent_before_child_and_syncs_cleanly() {
  let ddl = "CREATE TABLE parent (id INTEGER PRIMARY KEY, name TEXT); \
             CREATE TABLE child (id INTEGER PRIMARY KEY, parent_id INTEGER NOT NULL REFERENCES parent(id));";
  let source = TestDatabase::new(&format!(
    "{ddl} INSERT INTO parent VALUES (1, 'p1'); INSERT INTO child VALUES (10, 1);"
  ));
  let target = TestDatabase::new(ddl);
  let cfg = SyncConfig {
    sync_mode: "data".into(),
    // 故意把子表排在父表前面，验证自动外键拓扑排序
    tables: vec!["child".into(), "parent".into()],
    ..SyncConfig::default()
  };
  let plans = build_all_table_plans(
    &source.config,
    &target.config,
    &cfg,
    &SyncHandle::Sqlite,
    &SyncHandle::Sqlite,
    None,
    PlanProgressMode::None,
    false,
  )
  .await
  .unwrap();
  assert_eq!(plans[0].table, "parent");
  assert_eq!(plans[1].table, "child");
  for plan in &plans {
    execute_sql_batch(&target.config, &SyncHandle::Sqlite, &plan.all_sql, None)
      .await
      .unwrap();
  }
  assert_eq!(fetch_rows(&target.config, &SyncHandle::Sqlite, "child").await.unwrap().len(), 1);
}

#[tokio::test]
async fn keyset_streaming_sync_single_pk_inserts_updates_deletes_with_byte_budget() {
  let ddl = "CREATE TABLE items (id INTEGER PRIMARY KEY, payload TEXT);";
  // 源表 1..=80，目标表 1..=40（部分 payload 不同）+ 多余行 999..=1005
  let source = TestDatabase::new(&format!(
    "{ddl} WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 80) \
     INSERT INTO items SELECT n, printf('src-payload-%03d-%s', n, 'xxxxxxxxxxxxxxxxxxxxxxxx') FROM seq;"
  ));
  let target = TestDatabase::new(&format!(
    "{ddl} WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 40) \
     INSERT INTO items SELECT n, CASE WHEN n <= 20 THEN printf('src-payload-%03d-%s', n, 'xxxxxxxxxxxxxxxxxxxxxxxx') ELSE 'stale-old' END FROM seq; \
     INSERT INTO items VALUES (999, 'extra-1'), (1000, 'extra-2'), (1001, 'extra-3');"
  ));

  let cfg = SyncConfig {
    sync_mode: "data".into(),
    delete_extra: true,
    ..SyncConfig::default()
  };

  // 以低阈值（25 行）和极小字节预算（2 KiB）触发多页 Keyset 流式预览与分块刷盘
  let plan = build_table_plan_with_limits(
    &source.config,
    &target.config,
    &cfg,
    "items",
    &SyncHandle::Sqlite,
    &SyncHandle::Sqlite,
    None,
    None,
    25,
    2048,
  )
  .await
  .unwrap();

  assert!(plan.streaming);
  assert_eq!(plan.streaming_pk, vec!["id".to_string()]);
  assert_eq!(plan.source_row_count, 80);
  assert_eq!(plan.target_row_count, 43);
  assert_eq!(plan.new_rows, 40);
  assert_eq!(plan.updated_rows, 20);
  assert_eq!(plan.unchanged_rows, 20);
  assert_eq!(plan.deleted_rows, 3);

  // 执行流式写入
  let stats = run_streaming_table_sync(
    &source.config,
    &target.config,
    &cfg,
    "items",
    "items",
    &SyncHandle::Sqlite,
    &SyncHandle::Sqlite,
    &plan.streaming_pk,
    true,
    2048,
    StreamingMode::Execute {
      progress: None,
      check_cancel: false,
    },
  )
  .await
  .unwrap();
  assert!(stats.chunks_flushed >= 2);
  assert_eq!(stats.new_rows, 40);
  assert_eq!(stats.updated_rows, 20);
  assert_eq!(stats.deleted_rows, 3);

  // 二次流式预览应完全幂等（0 变更）
  let second = build_table_plan_with_limits(
    &source.config,
    &target.config,
    &cfg,
    "items",
    &SyncHandle::Sqlite,
    &SyncHandle::Sqlite,
    None,
    None,
    25,
    2048,
  )
  .await
  .unwrap();
  assert!(second.streaming);
  assert_eq!(second.new_rows, 0);
  assert_eq!(second.updated_rows, 0);
  assert_eq!(second.deleted_rows, 0);
  assert_eq!(second.unchanged_rows, 80);
}

#[tokio::test]
async fn keyset_streaming_sync_composite_pk_is_accurate_and_idempotent() {
  let ddl = "CREATE TABLE events (tenant TEXT NOT NULL, seq INTEGER NOT NULL, val TEXT, PRIMARY KEY (tenant, seq));";
  let source = TestDatabase::new(&format!(
    "{ddl} WITH RECURSIVE s(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM s WHERE n < 35) \
     INSERT INTO events SELECT CASE WHEN n <= 17 THEN 'tA' ELSE 'tB' END, n, 'v-' || n FROM s;"
  ));
  let target = TestDatabase::new(&format!(
    "{ddl} INSERT INTO events VALUES ('tA', 1, 'v-1'), ('tA', 2, 'old'), ('tZ', 99, 'orphan');"
  ));
  let cfg = SyncConfig {
    sync_mode: "data".into(),
    delete_extra: true,
    ..SyncConfig::default()
  };

  let plan = build_table_plan_with_limits(
    &source.config,
    &target.config,
    &cfg,
    "events",
    &SyncHandle::Sqlite,
    &SyncHandle::Sqlite,
    None,
    None,
    10,
    2048,
  )
  .await
  .unwrap();
  assert!(plan.streaming);
  assert_eq!(plan.streaming_pk, vec!["tenant".to_string(), "seq".to_string()]);
  assert_eq!(plan.new_rows, 33);
  assert_eq!(plan.updated_rows, 1);
  assert_eq!(plan.unchanged_rows, 1);
  assert_eq!(plan.deleted_rows, 1);

  run_streaming_table_sync(
    &source.config,
    &target.config,
    &cfg,
    "events",
    "events",
    &SyncHandle::Sqlite,
    &SyncHandle::Sqlite,
    &plan.streaming_pk,
    true,
    2048,
    StreamingMode::Execute {
      progress: None,
      check_cancel: false,
    },
  )
  .await
  .unwrap();

  let verify = build_table_plan_with_limits(
    &source.config,
    &target.config,
    &cfg,
    "events",
    &SyncHandle::Sqlite,
    &SyncHandle::Sqlite,
    None,
    None,
    10,
    2048,
  )
  .await
  .unwrap();
  assert_eq!(verify.new_rows, 0);
  assert_eq!(verify.updated_rows, 0);
  assert_eq!(verify.deleted_rows, 0);
  assert_eq!(verify.unchanged_rows, 35);
}

#[tokio::test]
async fn keyset_streaming_blocks_keyless_large_table_and_supports_truncate_replace() {
  // 无主键大表仍应安全阻断
  let keyless_src = TestDatabase::new(
    "CREATE TABLE logs (msg TEXT); WITH RECURSIVE s(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM s WHERE n < 20) INSERT INTO logs SELECT 'm' || n FROM s;"
  );
  let keyless_tgt = TestDatabase::new("CREATE TABLE logs (msg TEXT);");
  let err = build_table_plan_with_limits(
    &keyless_src.config,
    &keyless_tgt.config,
    &data_config(),
    "logs",
    &SyncHandle::Sqlite,
    &SyncHandle::Sqlite,
    None,
    None,
    10,
    2048,
  )
  .await
  .unwrap_err();
  assert!(err.contains("缺少主键"));

  // 有主键大表清空重灌模式
  let ddl = "CREATE TABLE docs (id INTEGER PRIMARY KEY, body TEXT);";
  let src = TestDatabase::new(&format!(
    "{ddl} WITH RECURSIVE s(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM s WHERE n < 30) INSERT INTO docs SELECT n, 'doc-' || n FROM s;"
  ));
  let tgt = TestDatabase::new(&format!("{ddl} INSERT INTO docs VALUES (500, 'old');"));
  let cfg = SyncConfig {
    sync_mode: "data".into(),
    truncate_target: true,
    ..SyncConfig::default()
  };
  let plan = build_table_plan_with_limits(
    &src.config,
    &tgt.config,
    &cfg,
    "docs",
    &SyncHandle::Sqlite,
    &SyncHandle::Sqlite,
    None,
    None,
    10,
    2048,
  )
  .await
  .unwrap();
  assert!(plan.streaming);
  assert_eq!(plan.new_rows, 30);
  assert_eq!(plan.deleted_rows, 1);

  run_streaming_table_sync(
    &src.config,
    &tgt.config,
    &cfg,
    "docs",
    "docs",
    &SyncHandle::Sqlite,
    &SyncHandle::Sqlite,
    &plan.streaming_pk,
    true,
    2048,
    StreamingMode::Execute {
      progress: None,
      check_cancel: false,
    },
  )
  .await
  .unwrap();
  assert_eq!(fetch_rows(&tgt.config, &SyncHandle::Sqlite, "docs").await.unwrap().len(), 30);
}
