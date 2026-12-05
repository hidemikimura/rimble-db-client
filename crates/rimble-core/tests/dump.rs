//! Dump round trip against real servers started by `scripts/test-dbs.sh up`:
//! dump a database, restore the script into an empty one, compare everything.
//! Skipped unless `RIMBLE_IT=1` is set.

use std::sync::atomic::AtomicBool;

use rimble_core::db::DbConn;
use rimble_core::dump::{DumpOptions, dump};
use rimble_core::model::{ConnectionConfig, DbKind, SslMode};
use rimble_core::result::{QueryOutcome, ResultSet};

const PASSWORD: &str = "rimble";
const SOURCE: &str = "rimble_dump_src";
const TARGET: &str = "rimble_dump_dst";

fn enabled() -> bool {
    std::env::var("RIMBLE_IT").is_ok_and(|v| v == "1")
}

fn config(kind: DbKind, port: u16) -> ConnectionConfig {
    ConnectionConfig { port, ssl_mode: SslMode::Prefer, ..ConnectionConfig::new(kind) }
}

async fn open(cfg: &ConnectionConfig, db: Option<&str>) -> DbConn {
    DbConn::open(cfg, PASSWORD, db).await.expect("connect")
}

async fn rows(conn: &mut DbConn, sql: &str) -> ResultSet {
    match conn.query(sql, usize::MAX).await.unwrap_or_else(|e| panic!("{sql}: {e}")).outcome {
        QueryOutcome::Rows(rs) => rs,
        QueryOutcome::Affected(_) => panic!("expected rows from {sql}"),
    }
}

async fn run_dump(cfg: &ConnectionConfig, options: &DumpOptions) -> String {
    let mut conn = open(cfg, Some(SOURCE)).await;
    let mut out = Vec::new();
    let mut seen = 0;
    let stats = dump(&mut conn, SOURCE, options, &mut out, &mut |p| seen = seen.max(p.rows), &AtomicBool::new(false))
        .await
        .expect("dump");
    assert!(stats.tables >= 2, "{stats:?}");
    String::from_utf8(out).expect("utf-8 dump")
}

/// Compares the rows of each query on the source and the restored database.
async fn assert_same(cfg: &ConnectionConfig, queries: &[&str]) {
    let mut src = open(cfg, Some(SOURCE)).await;
    let mut dst = open(cfg, Some(TARGET)).await;
    for q in queries {
        let (a, b) = (rows(&mut src, q).await, rows(&mut dst, q).await);
        assert!(!a.rows.is_empty(), "no rows to compare for {q}");
        assert_eq!(a.rows, b.rows, "rows differ for {q}");
    }
}

const PG_SETUP: &str = r#"
CREATE SCHEMA app;
CREATE TYPE app.mood AS ENUM ('ok', 'sad');
CREATE TABLE app.authors (id serial PRIMARY KEY, name text NOT NULL UNIQUE, mood app.mood DEFAULT 'ok');
CREATE TABLE app.posts (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  author_id int REFERENCES app.authors(id),
  title text CHECK (title <> ''),
  body text,
  raw bytea,
  tags text[],
  meta jsonb,
  price numeric(10,2),
  qty int DEFAULT 1,
  total numeric GENERATED ALWAYS AS (price * qty) STORED,
  at timestamptz DEFAULT now()
);
CREATE INDEX posts_title_idx ON app.posts (lower(title));
CREATE FUNCTION app.touch() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN NEW.body := coalesce(NEW.body, '-'); RETURN NEW; END $$;
CREATE TRIGGER posts_touch BEFORE INSERT ON app.posts FOR EACH ROW EXECUTE FUNCTION app.touch();
CREATE VIEW app.post_titles AS SELECT p.id, p.title, a.name FROM app.posts p JOIN app.authors a ON a.id = p.author_id;
CREATE MATERIALIZED VIEW app.post_counts AS SELECT author_id, count(*) AS n FROM app.posts GROUP BY author_id;
INSERT INTO app.authors (name, mood) VALUES ('山田', 'ok'), ('O''Brien \ back', 'sad');
INSERT INTO app.posts (author_id, title, body, raw, tags, meta, price, qty, at) VALUES
  (1, 'こんにちは', E'line1\nline2\ttab', '\x00ff10'::bytea, '{a,"b c"}', '{"k": [1, 2.50]}', 12.5, 3, '2026-01-02 03:04:05.123456+09'),
  (2, 'quote''s', NULL, NULL, NULL, NULL, NULL, 2, NULL);
REFRESH MATERIALIZED VIEW app.post_counts;
"#;

async fn postgres_round_trip() {
    let cfg = config(DbKind::Postgres, 35432);
    let mut admin = open(&cfg, Some("postgres")).await;
    for db in [SOURCE, TARGET] {
        admin.query(&format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)"), 0).await.unwrap();
        admin.query(&format!("CREATE DATABASE {db}"), 0).await.unwrap();
    }
    open(&cfg, Some(SOURCE)).await.query(PG_SETUP, 0).await.expect("setup");

    let script = run_dump(&cfg, &DumpOptions::default()).await;
    let mut dst = open(&cfg, Some(TARGET)).await;
    dst.query(&script, 0).await.unwrap_or_else(|e| panic!("restore failed: {e}\n{script}"));

    assert_same(
        &cfg,
        &[
            "SELECT * FROM app.authors ORDER BY id",
            "SELECT * FROM app.posts ORDER BY id",
            "SELECT * FROM app.post_titles ORDER BY id",
            "SELECT * FROM app.post_counts ORDER BY author_id",
            "SELECT indexdef FROM pg_indexes WHERE schemaname = 'app' ORDER BY indexname",
            "SELECT conname, pg_get_constraintdef(oid) FROM pg_constraint WHERE connamespace = 'app'::regnamespace ORDER BY conname",
            "SELECT tgname FROM pg_trigger WHERE NOT tgisinternal",
        ],
    )
    .await;
    // Sequences carry on after the restored rows; the trigger still runs.
    dst.query("INSERT INTO app.authors (name) VALUES ('new')", 0).await.unwrap();
    dst.query("INSERT INTO app.posts (author_id, title) VALUES (3, 'x')", 0).await.unwrap();
    let ids = rows(&mut dst, "SELECT (SELECT max(id) FROM app.authors), (SELECT max(id) FROM app.posts), \
                              (SELECT body FROM app.posts WHERE title = 'x')").await;
    assert_eq!(ids.rows[0], vec![Some("3".into()), Some("3".into()), Some("-".into())]);
}

const MYSQL_SETUP: &str = r#"
CREATE TABLE authors (id int AUTO_INCREMENT PRIMARY KEY, name varchar(50) NOT NULL UNIQUE, mood enum('ok','sad') DEFAULT 'ok') ;
CREATE TABLE posts (
  id int AUTO_INCREMENT PRIMARY KEY,
  author_id int,
  title varchar(100),
  body text,
  raw blob,
  flags bit(4),
  meta json,
  price decimal(10,2),
  qty int DEFAULT 1,
  total decimal(12,2) AS (price * qty) STORED,
  at datetime(6),
  KEY title_idx (title),
  CONSTRAINT fk_author FOREIGN KEY (author_id) REFERENCES authors(id)
);
CREATE VIEW post_titles AS SELECT p.id, p.title, a.name FROM posts p JOIN authors a ON a.id = p.author_id;
INSERT INTO authors (name, mood) VALUES ('山田', 'ok'), ('O''Brien \\ back', 'sad');
INSERT INTO posts (author_id, title, body, raw, flags, meta, price, qty, at) VALUES
  (1, 'こんにちは', 'line1\nline2\ttab', X'00FF10', b'1010', '{"k": [1, 2.50]}', 12.5, 3, '2026-01-02 03:04:05.123456'),
  (2, 'quote''s', NULL, NULL, NULL, NULL, NULL, 2, NULL);
"#;

const MYSQL_TRIGGER: &str = "CREATE TRIGGER posts_touch BEFORE INSERT ON posts FOR EACH ROW BEGIN \
    IF NEW.body IS NULL THEN SET NEW.body = '-'; END IF; END";

/// Runs a mysql-client script through the driver: DELIMITER blocks become single statements.
async fn run_mysql_script(conn: &mut DbConn, script: &str) {
    let mut batch = String::new();
    let mut compound: Option<String> = None;
    for line in script.lines() {
        match (line.trim(), compound.as_mut()) {
            ("DELIMITER ;;", None) => {
                conn.query(&batch, 0).await.unwrap_or_else(|e| panic!("restore failed: {e}\n{batch}"));
                batch.clear();
                compound = Some(String::new());
            }
            ("DELIMITER ;", Some(body)) => {
                let stmt = body.trim_end().trim_end_matches(";;").to_owned();
                conn.query(&stmt, 0).await.unwrap_or_else(|e| panic!("restore failed: {e}\n{stmt}"));
                compound = None;
            }
            (_, Some(body)) => body.push_str(&format!("{line}\n")),
            (_, None) => batch.push_str(&format!("{line}\n")),
        }
    }
    conn.query(&batch, 0).await.unwrap_or_else(|e| panic!("restore failed: {e}\n{batch}"));
}

async fn mysql_round_trip(kind: DbKind, port: u16) {
    let cfg = config(kind, port);
    let mut admin = open(&cfg, None).await;
    for db in [SOURCE, TARGET] {
        admin.query(&format!("DROP DATABASE IF EXISTS {db}; CREATE DATABASE {db}"), 0).await.unwrap();
    }
    let mut src = open(&cfg, Some(SOURCE)).await;
    src.query(MYSQL_SETUP, 0).await.expect("setup");
    src.query(MYSQL_TRIGGER, 0).await.expect("trigger");

    let script = run_dump(&cfg, &DumpOptions { drop_existing: true, ..DumpOptions::default() }).await;
    assert!(!script.contains("DEFINER="), "definers are stripped");
    let mut dst = open(&cfg, Some(TARGET)).await;
    run_mysql_script(&mut dst, &script).await;

    assert_same(
        &cfg,
        &[
            "SELECT * FROM authors ORDER BY id",
            "SELECT id, author_id, title, body, HEX(raw), flags + 0, meta, price, qty, total, at FROM posts ORDER BY id",
            "SELECT * FROM post_titles ORDER BY id",
            "SELECT INDEX_NAME, COLUMN_NAME FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = DATABASE() ORDER BY 1, 2",
            "SELECT TRIGGER_NAME, SQL_MODE FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = DATABASE()",
        ],
    )
    .await;
    dst.query("INSERT INTO authors (name) VALUES ('new')", 0).await.unwrap();
    dst.query("INSERT INTO posts (author_id, title) VALUES (3, 'x')", 0).await.unwrap();
    let ids = rows(&mut dst, "SELECT (SELECT MAX(id) FROM authors), (SELECT body FROM posts WHERE title = 'x')").await;
    assert_eq!(ids.rows[0], vec![Some("3".into()), Some("-".into())]);

    // A second restore over the existing tables works thanks to DROP ... IF EXISTS.
    run_mysql_script(&mut dst, &script).await;
}

async fn data_only_and_selection(kind: DbKind, port: u16) {
    let cfg = config(kind, port);
    let options = DumpOptions {
        structure: false,
        tables: Some(vec![rimble_core::sql::TableRef::new(None, "authors")]),
        ..DumpOptions::default()
    };
    let mut conn = open(&cfg, Some(SOURCE)).await;
    let mut out = Vec::new();
    let stats = dump(&mut conn, SOURCE, &options, &mut out, &mut |_| {}, &AtomicBool::new(false)).await.expect("dump");
    let script = String::from_utf8(out).unwrap();
    assert_eq!(stats.tables, 1);
    assert_eq!(stats.rows, 2);
    assert!(!script.contains("CREATE TABLE") && script.contains("INSERT INTO"), "{script}");
    assert!(!script.contains("posts"), "unselected tables are left out");

    // A cancelled dump stops with an error.
    let cancelled = dump(&mut conn, SOURCE, &DumpOptions::default(), &mut Vec::new(), &mut |_| {}, &AtomicBool::new(true)).await;
    assert!(cancelled.is_err());
}

#[tokio::test]
async fn postgres_dump() {
    if !enabled() {
        return;
    }
    postgres_round_trip().await;
    data_only_and_selection(DbKind::Postgres, 35432).await;
}

#[tokio::test]
async fn mysql_dump() {
    if !enabled() {
        return;
    }
    mysql_round_trip(DbKind::MySql, 33306).await;
    data_only_and_selection(DbKind::MySql, 33306).await;
}

#[tokio::test]
async fn mariadb_dump() {
    if !enabled() {
        return;
    }
    mysql_round_trip(DbKind::MariaDb, 33307).await;
    data_only_and_selection(DbKind::MariaDb, 33307).await;
}
