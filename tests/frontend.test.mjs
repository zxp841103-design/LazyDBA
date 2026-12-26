import test from "node:test";
import assert from "node:assert/strict";
import {
  buildExplainSql,
  formatSql,
  quoteIdent,
  rowsToCsvText,
  rowsToInsertSql,
  sqlLiteral,
} from "../src/utils/sqlFormat.ts";
import {
  cleanErr,
  detectHighRiskSql,
  diagStageBadge,
  envBadgeLabel,
  syncModeLabel,
  tableBaseName,
} from "../src/utils/sqlSafety.ts";
import {
  defaultPort,
  effectiveSslMode,
  hasMultipleDatabases,
  isLocalFileDb,
  isMysqlCompatible,
} from "../src/types/connection.ts";
import { t } from "../src/i18n/index.ts";

test("quoteIdent escapes identifiers per dialect", () => {
  assert.equal(quoteIdent("mysql", "a`b"), "`a``b`");
  assert.equal(quoteIdent("mariadb", "users"), "`users`");
  assert.equal(quoteIdent("clickhouse", "events"), "`events`");
  assert.equal(quoteIdent("mssql", "order]items"), "[order]]items]");
  assert.equal(quoteIdent("postgres", 'a"b'), '"a""b"');
  assert.equal(quoteIdent("sqlite", "users"), '"users"');
});

test("sqlLiteral escapes quotes and mysql backslashes", () => {
  assert.equal(sqlLiteral(null), "NULL");
  assert.equal(sqlLiteral("O'Brien", "postgres"), "'O''Brien'");
  assert.match(sqlLiteral("a\\b", "mysql"), /^CONVERT\(X'[0-9a-f]+' USING utf8mb4\)$/);
});

test("formatSql uppercases keywords and protects string literals", () => {
  const formatted = formatSql("select id, 'from where' from users where id = 1 and active = true");
  assert.match(formatted, /^SELECT id, 'from where'\nFROM users\nWHERE id = 1\n  AND active = TRUE$/);
});

test("buildExplainSql adapts to sqlite vs mysql/postgres", () => {
  assert.equal(buildExplainSql("sqlite", "SELECT 1;"), "EXPLAIN QUERY PLAN SELECT 1");
  assert.equal(buildExplainSql("postgres", "SELECT 1;"), "EXPLAIN SELECT 1");
  assert.equal(buildExplainSql("mysql", "EXPLAIN SELECT 1"), "EXPLAIN SELECT 1");
});

test("rowsToCsvText and rowsToInsertSql handle special characters", () => {
  const csv = rowsToCsvText(["id", "note"], [{ id: 1, note: 'hello, "world"' }]);
  assert.equal(csv, 'id,note\n1,"hello, ""world"""');

  const sql = rowsToInsertSql("postgres", "items", ["id", "name"], [{ id: 1, name: "a'b" }]);
  assert.equal(sql, `INSERT INTO "items" ("id", "name") VALUES (1, 'a''b');`);
});

test("detectHighRiskSql flags dangerous SQL and prod writes", () => {
  assert.ok(detectHighRiskSql("DROP TABLE users;", "postgres"));
  assert.ok(detectHighRiskSql("DELETE FROM users;", "mysql"));
  assert.equal(detectHighRiskSql("DELETE FROM users WHERE id = 1;", "mysql", "dev"), null);
  assert.ok(detectHighRiskSql("DELETE FROM users WHERE id = 1;", "mysql", "prod"));
  assert.equal(detectHighRiskSql("SELECT * FROM users;", "postgres", "prod"), null);
  assert.ok(detectHighRiskSql("FLUSHALL", "redis"));
  assert.ok(detectHighRiskSql('{"drop": "users"}', "mongodb"));
  assert.equal(detectHighRiskSql('{"find": "users"}', "mongodb", "prod"), null);
  assert.ok(detectHighRiskSql('{"delete": "users"}', "mongodb", "prod"));
});

test("new P1/P2 database helpers and SSL mode defaults", () => {
  assert.equal(isMysqlCompatible("mariadb"), true);
  assert.equal(isMysqlCompatible("tidb"), true);
  assert.equal(isMysqlCompatible("oceanbase"), true);
  assert.equal(isMysqlCompatible("mssql"), false);
  assert.equal(isLocalFileDb("duckdb"), true);
  assert.equal(hasMultipleDatabases("clickhouse"), true);
  assert.equal(defaultPort("tidb"), 4000);
  assert.equal(defaultPort("oceanbase"), 2881);
  assert.equal(defaultPort("mssql"), 1433);
  assert.equal(defaultPort("mongodb"), 27017);
  assert.equal(defaultPort("clickhouse"), 8123);
  assert.equal(effectiveSslMode({ ssl: true }), "require");
  assert.equal(effectiveSslMode({ ssl: false, sslMode: "verify-full" }), "verify-full");
});

test("cleanErr, diagStageBadge, tableBaseName, envBadgeLabel and syncModeLabel", () => {
  assert.equal(cleanErr("[ssh_auth] 认证失败"), "认证失败");
  assert.equal(diagStageBadge("db_tls").label, "SSL/TLS 失败");
  assert.equal(diagStageBadge("db_tls", "en").label, "SSL/TLS Failed");
  assert.equal(tableBaseName("public.Download_Entries"), "Download_Entries");
  assert.equal(tableBaseName("users"), "users");
  assert.equal(envBadgeLabel("prod"), "PROD");
  assert.equal(syncModeLabel("structure"), "结构同步");
  assert.equal(syncModeLabel("structure", "en"), "Structure Only");
  assert.equal(t("en", "navSync"), "Sync");
  assert.equal(t("zh", "navSync"), "同步");
});
