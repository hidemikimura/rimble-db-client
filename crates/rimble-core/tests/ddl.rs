//! Table designer against real servers started by `scripts/test-dbs.sh up`.
//! Skipped unless `RIMBLE_IT=1` is set.

use rimble_core::db::DbConn;
use rimble_core::ddl::{self, ColumnDef, FkAction, ForeignKeyDef, IndexDef, IndexKind, TableDesign, load_design};
use rimble_core::model::{ConnectionConfig, DbKind, SslMode};
use rimble_core::result::QueryOutcome;
use rimble_core::sql::{Dialect, TableRef, quote_table};

const PASSWORD: &str = "rimble";

fn enabled() -> bool {
    std::env::var("RIMBLE_IT").is_ok_and(|v| v == "1")
}

async fn open(kind: DbKind, port: u16) -> DbConn {
    let database = if kind == DbKind::Postgres { "postgres" } else { "" };
    let cfg = ConnectionConfig { port, ssl_mode: SslMode::Prefer, database: database.into(), ..ConnectionConfig::new(kind) };
    DbConn::open(&cfg, PASSWORD, None).await.expect("connect")
}

fn schema(kind: DbKind) -> &'static str {
    if kind == DbKind::Postgres { "public" } else { "rimble_test" }
}

fn types(d: Dialect) -> (&'static str, &'static str, &'static str) {
    match d {
        Dialect::MySql => ("int", "varchar(50)", "datetime"),
        Dialect::Postgres => ("integer", "character varying(50)", "timestamp without time zone"),
    }
}

fn new_design(kind: DbKind) -> TableDesign {
    let (int, varchar, ts) = types(kind.dialect());
    TableDesign {
        schema: Some(schema(kind).into()),
        name: "rimble_ddl".into(),
        columns: vec![
            ColumnDef { nullable: false, auto_increment: true, ..ColumnDef::new("id", int) },
            ColumnDef { nullable: false, default: "'x'".into(), comment: "名前".into(), ..ColumnDef::new("name", varchar) },
            ColumnDef::new("price", if kind == DbKind::Postgres { "numeric(10,2)" } else { "decimal(10,2)" }),
            ColumnDef { default: "CURRENT_TIMESTAMP".into(), ..ColumnDef::new("created", ts) },
        ],
        primary_key: vec!["id".into()],
        indexes: vec![
            IndexDef::new(IndexKind::Unique, "rimble_ddl_name_uq", vec!["name".into()]),
            IndexDef::new(IndexKind::Index, "rimble_ddl_price_idx", vec!["price".into()]),
        ],
        comment: "テスト".into(),
        ..Default::default()
    }
}

async fn scalar(conn: &mut DbConn, sql: &str) -> Option<String> {
    match conn.query(sql, 1).await.unwrap_or_else(|e| panic!("{sql}: {e}")).outcome {
        QueryOutcome::Rows(rs) => rs.rows.into_iter().next().and_then(|r| r.into_iter().next().flatten()),
        QueryOutcome::Affected(_) => None,
    }
}

/// A design loaded straight back must produce no ALTER at all.
fn assert_stable(dialect: Dialect, design: &TableDesign) {
    let sql = ddl::alter_table(dialect, design, design).unwrap();
    assert!(sql.is_empty(), "reloaded design is not stable: {sql:?}");
}

async fn exercise(kind: DbKind, port: u16) {
    let d = kind.dialect();
    let mut conn = open(kind, port).await;
    if kind != DbKind::Postgres {
        conn.query("CREATE DATABASE IF NOT EXISTS rimble_test", 0).await.unwrap();
    }
    for t in ["rimble_ddl", "rimble_ddl2", "rimble_ddl_parent"] {
        let table = quote_table(d, &TableRef::new(Some(schema(kind)), t));
        conn.query(&format!("DROP TABLE IF EXISTS {table}"), 0).await.unwrap();
    }

    // Create, then read it back.
    let design = new_design(kind);
    ddl::apply(&mut conn, &ddl::create_table(d, &design).unwrap()).await.expect("create");
    let loaded = load_design(&mut conn, &design.table_ref()).await.expect("load");
    assert_eq!(loaded.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["id", "name", "price", "created"]);
    assert_eq!(loaded.primary_key, ["id"]);
    assert!(loaded.columns[0].auto_increment);
    assert!(!loaded.columns[1].nullable && loaded.columns[2].nullable);
    assert_eq!(loaded.columns[1].comment, "名前");
    assert_eq!(loaded.comment, "テスト");
    assert!(loaded.columns[1].default.contains("'x'"), "{:?}", loaded.columns[1].default);
    let mut indexes: Vec<(String, IndexKind, Vec<String>)> =
        loaded.indexes.iter().map(|i| (i.name.clone(), i.kind, i.columns.clone())).collect();
    indexes.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        indexes,
        [
            ("rimble_ddl_name_uq".to_owned(), IndexKind::Unique, vec!["name".to_owned()]),
            ("rimble_ddl_price_idx".to_owned(), IndexKind::Index, vec!["price".to_owned()]),
        ]
    );
    assert_stable(d, &loaded);

    let table = quote_table(d, &loaded.table_ref());
    conn.query(&format!("INSERT INTO {table} (name, price) VALUES ('apple', 1.5)"), 0).await.unwrap();

    // Rename a column (its unique index follows), change a type, add / drop columns,
    // swap indexes, make the key composite and rename the table, all at once.
    let mut edited = loaded.clone();
    let (int, _, _) = types(d);
    edited.columns[1].name = "title".into();
    edited.indexes.iter_mut().filter(|i| i.columns == ["name"]).for_each(|i| i.columns = vec!["title".into()]);
    edited.columns[2].type_name = if kind == DbKind::Postgres { "numeric(12,3)".into() } else { "decimal(12,3)".into() };
    edited.columns.remove(3);
    edited.columns.push(ColumnDef { default: "0".into(), nullable: false, ..ColumnDef::new("stock", int) });
    edited.indexes.retain(|i| i.kind == IndexKind::Unique);
    edited.indexes.push(IndexDef::new(IndexKind::Index, "rimble_ddl_stock_idx", vec!["stock".into(), "price".into()]));
    edited.primary_key = vec!["id".into(), "title".into()];
    edited.name = "rimble_ddl2".into();
    let statements = ddl::alter_table(d, &loaded, &edited).unwrap();
    ddl::apply(&mut conn, &statements).await.unwrap_or_else(|e| panic!("alter failed: {e}\n{statements:#?}"));

    let renamed = TableRef::new(Some(schema(kind)), "rimble_ddl2");
    let after = load_design(&mut conn, &renamed).await.expect("load after alter");
    assert_eq!(after.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["id", "title", "price", "stock"]);
    assert_eq!(after.primary_key, ["id", "title"]);
    assert!(after.columns[2].type_name.contains("12,3"), "{}", after.columns[2].type_name);
    assert!(after.indexes.iter().any(|i| i.name == "rimble_ddl_stock_idx" && i.columns == ["stock", "price"]));
    assert!(after.indexes.iter().any(|i| i.kind == IndexKind::Unique && i.columns == ["title"]));
    assert!(!after.indexes.iter().any(|i| i.name == "rimble_ddl_price_idx"));
    assert_stable(d, &after);
    let table2 = quote_table(d, &renamed);
    assert_eq!(scalar(&mut conn, &format!("SELECT title FROM {table2}")).await.as_deref(), Some("apple"), "data survives");

    let after = foreign_keys(&mut conn, kind, after, &renamed).await;

    if kind == DbKind::Postgres {
        // A failing statement rolls back the earlier ones in the same apply.
        let mut broken = after.clone();
        broken.columns[3].name = "qty".into();
        broken.indexes.iter_mut().filter(|i| i.columns.contains(&"stock".to_owned())).for_each(|i| i.columns[0] = "qty".into());
        broken.columns[1].type_name = "integer".into(); // 'apple' cannot become an integer
        let result = ddl::apply(&mut conn, &ddl::alter_table(d, &after, &broken).unwrap()).await;
        assert!(result.unwrap_err().message.contains("取り消し"));
        let unchanged = load_design(&mut conn, &renamed).await.unwrap();
        assert_eq!(unchanged.columns[3].name, "stock", "rename was rolled back");
    }

    ddl::apply(&mut conn, &[ddl::drop_table(d, &renamed)]).await.expect("drop");
    assert!(load_design(&mut conn, &renamed).await.is_err());
    let parent = TableRef::new(Some(schema(kind)), "rimble_ddl_parent");
    ddl::apply(&mut conn, &[ddl::drop_table(d, &parent)]).await.expect("drop parent");
}

/// Adds a foreign key to a new parent table, changes its action, and returns the
/// design as loaded with the key in place.
async fn foreign_keys(conn: &mut DbConn, kind: DbKind, before: TableDesign, table: &TableRef) -> TableDesign {
    let d = kind.dialect();
    let (int, _, _) = types(d);
    let parent = TableDesign {
        schema: Some(schema(kind).into()),
        name: "rimble_ddl_parent".into(),
        columns: vec![ColumnDef { nullable: false, ..ColumnDef::new("id", int) }],
        primary_key: vec!["id".into()],
        ..Default::default()
    };
    ddl::apply(conn, &ddl::create_table(d, &parent).unwrap()).await.expect("create parent");

    let mut edited = before.clone();
    edited.columns.push(ColumnDef::new("parent_id", int));
    edited.foreign_keys.push(ForeignKeyDef {
        name: "rimble_ddl_parent_fk".into(),
        columns: vec!["parent_id".into()],
        ref_table: TableRef::new(None, "rimble_ddl_parent"),
        ref_columns: vec!["id".into()],
        on_delete: FkAction::SetNull,
        ..Default::default()
    });
    let statements = ddl::alter_table(d, &before, &edited).unwrap();
    ddl::apply(conn, &statements).await.unwrap_or_else(|e| panic!("add fk failed: {e}\n{statements:#?}"));
    let loaded = load_design(conn, table).await.expect("load with fk");
    let fk = loaded.foreign_keys.iter().find(|f| f.name == "rimble_ddl_parent_fk").expect("fk loaded");
    assert_eq!(fk.columns, ["parent_id"]);
    assert_eq!(fk.ref_table, TableRef::new(None, "rimble_ddl_parent"), "same-schema reference has no schema");
    assert_eq!(fk.ref_columns, ["id"]);
    assert_eq!(fk.on_delete, FkAction::SetNull);
    assert_stable(d, &loaded);

    // Changing the action recreates the key.
    let mut cascade = loaded.clone();
    cascade.foreign_keys.iter_mut().for_each(|f| f.on_delete = FkAction::Cascade);
    let statements = ddl::alter_table(d, &loaded, &cascade).unwrap();
    ddl::apply(conn, &statements).await.unwrap_or_else(|e| panic!("change fk failed: {e}\n{statements:#?}"));
    let changed = load_design(conn, table).await.unwrap();
    assert_eq!(changed.foreign_keys[0].on_delete, FkAction::Cascade);
    assert_stable(d, &changed);

    // The key is enforced.
    let quoted = quote_table(d, table);
    let bad = conn.query(&format!("UPDATE {quoted} SET parent_id = 999"), 0).await;
    assert!(bad.is_err(), "foreign key is enforced");
    changed
}

#[tokio::test]
async fn postgres_ddl() {
    if enabled() {
        exercise(DbKind::Postgres, 35432).await;
    }
}

#[tokio::test]
async fn mysql_ddl() {
    if enabled() {
        exercise(DbKind::MySql, 33306).await;
    }
}

#[tokio::test]
async fn mariadb_ddl() {
    if enabled() {
        exercise(DbKind::MariaDb, 33307).await;
    }
}
