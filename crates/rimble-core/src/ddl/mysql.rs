//! MySQL / MariaDB DDL. Changes go into one ALTER TABLE statement, which MySQL
//! applies as a unit (it either fully succeeds or leaves the table as it was).

use super::{ColumnDef, Diff, IndexDef, IndexKind, TableDesign};
use crate::sql::{Dialect, quote_ident, quote_table};

const D: Dialect = Dialect::MySql;

fn q(name: &str) -> String {
    quote_ident(D, name)
}

fn text(v: &str) -> String {
    format!("'{}'", v.replace('\\', "\\\\").replace('\'', "''"))
}

fn column_list(cols: &[String]) -> String {
    cols.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ")
}

/// `name type [COLLATE] NULL|NOT NULL [DEFAULT] [extra] [AUTO_INCREMENT] [COMMENT]`.
pub(super) fn column_sql(c: &ColumnDef) -> String {
    let mut s = format!("{} {}", q(&c.name), c.type_name.trim());
    if let Some(collation) = &c.collation {
        s.push_str(&format!(" COLLATE {collation}"));
    }
    if let Some(expr) = &c.generated {
        s.push_str(&format!(" GENERATED ALWAYS AS ({expr})"));
    }
    s.push_str(if c.nullable { " NULL" } else { " NOT NULL" });
    if !c.default.trim().is_empty() && c.generated.is_none() {
        s.push_str(&format!(" DEFAULT {}", c.default.trim()));
    }
    if !c.extra.trim().is_empty() {
        s.push_str(&format!(" {}", c.extra.trim()));
    }
    if c.auto_increment {
        s.push_str(" AUTO_INCREMENT");
    }
    if !c.comment.is_empty() {
        s.push_str(&format!(" COMMENT {}", text(&c.comment)));
    }
    s
}

fn index_sql(i: &IndexDef) -> String {
    let kind = match i.kind {
        IndexKind::Unique => "UNIQUE KEY",
        IndexKind::Index => "KEY",
    };
    format!("{kind} {} ({})", q(&i.name), column_list(&i.columns))
}

pub(super) fn create_table(d: &TableDesign) -> Vec<String> {
    let mut lines: Vec<String> = d.columns.iter().map(column_sql).collect();
    if !d.primary_key.is_empty() {
        lines.push(format!("PRIMARY KEY ({})", column_list(&d.primary_key)));
    }
    lines.extend(d.indexes.iter().filter(|i| i.is_editable()).map(index_sql));
    let table = d.table_ref();
    lines.extend(d.foreign_keys.iter().filter(|f| f.is_editable()).map(|f| f.constraint_sql(D, &d.fk_target(f, &table))));
    let mut sql = format!("CREATE TABLE {} (\n  {}\n)", quote_table(D, &d.table_ref()), lines.join(",\n  "));
    if !d.comment.is_empty() {
        sql.push_str(&format!(" COMMENT={}", text(&d.comment)));
    }
    vec![sql]
}

/// Foreign keys are dropped in a statement before the others and added in one after
/// them: MySQL refuses to drop and add one in the same copying ALTER, and a key may
/// need an index or column that the main statement changes.
pub(super) fn alter_table(original: &TableDesign, edited: &TableDesign, diff: &Diff<'_>) -> Vec<String> {
    let table = quote_table(D, &original.table_ref());
    let mut statements = Vec::new();
    if !diff.dropped_foreign_keys.is_empty() {
        let drops: Vec<String> = diff.dropped_foreign_keys.iter().map(|f| format!("DROP FOREIGN KEY {}", q(&f.name))).collect();
        statements.push(format!("ALTER TABLE {table}\n  {}", drops.join(",\n  ")));
    }
    let mut parts = Vec::new();
    if diff.primary_key_changed && !original.primary_key.is_empty() {
        parts.push("DROP PRIMARY KEY".to_owned());
    }
    parts.extend(diff.dropped_indexes.iter().map(|i| format!("DROP INDEX {}", q(&i.name))));
    parts.extend(diff.dropped_columns.iter().map(|c| format!("DROP COLUMN {}", q(&c.name))));
    parts.extend(diff.changed_columns.iter().map(|(o, c)| format!("CHANGE COLUMN {} {}", q(&o.name), column_sql(c))));
    parts.extend(diff.added_columns.iter().map(|c| format!("ADD COLUMN {}", column_sql(c))));
    if diff.primary_key_changed && !edited.primary_key.is_empty() {
        parts.push(format!("ADD PRIMARY KEY ({})", column_list(&edited.primary_key)));
    }
    parts.extend(diff.added_indexes.iter().filter(|i| i.is_editable()).map(|i| format!("ADD {}", index_sql(i))));
    if diff.comment_changed {
        parts.push(format!("COMMENT = {}", text(&edited.comment)));
    }
    if !parts.is_empty() {
        statements.push(format!("ALTER TABLE {table}\n  {}", parts.join(",\n  ")));
    }
    if !diff.added_foreign_keys.is_empty() {
        let current = original.table_ref();
        let adds: Vec<String> =
            diff.added_foreign_keys.iter().map(|f| format!("ADD {}", f.constraint_sql(D, &edited.fk_target(f, &current)))).collect();
        statements.push(format!("ALTER TABLE {table}\n  {}", adds.join(",\n  ")));
    }
    if diff.renamed {
        statements.push(format!("RENAME TABLE {table} TO {}", quote_table(D, &edited.table_ref())));
    }
    statements
}

#[cfg(test)]
mod tests {
    use super::super::tests::{loaded, sample};
    use super::super::{ColumnDef, IndexDef, IndexKind, alter_table, create_table};
    use crate::sql::Dialect;

    #[test]
    fn create_table_with_keys() {
        let sql = create_table(Dialect::MySql, &sample()).unwrap();
        assert_eq!(
            sql,
            vec![
                "CREATE TABLE `app`.`users` (\n  `id` int NOT NULL AUTO_INCREMENT,\n  `email` varchar(100) NULL,\n  \
                 `age` int NULL DEFAULT 0,\n  PRIMARY KEY (`id`),\n  UNIQUE KEY `users_email_uq` (`email`)\n)"
            ]
        );
    }

    #[test]
    fn alter_combines_changes_into_one_statement() {
        let original = loaded(sample());
        let mut edited = original.clone();
        edited.columns[1].name = "mail".into(); // rename; the unique index follows it
        edited.indexes[0].columns = vec!["mail".into()];
        edited.columns[2].nullable = false;
        edited.columns.push(ColumnDef { comment: "it's".into(), ..ColumnDef::new("bio", "text") });
        edited.indexes.push(IndexDef::new(IndexKind::Index, "users_age_idx", vec!["age".into()]));
        edited.name = "members".into();
        let sql = alter_table(Dialect::MySql, &original, &edited).unwrap();
        assert_eq!(
            sql,
            vec![
                "ALTER TABLE `app`.`users`\n  CHANGE COLUMN `email` `mail` varchar(100) NULL,\n  \
                 CHANGE COLUMN `age` `age` int NOT NULL DEFAULT 0,\n  ADD COLUMN `bio` text NULL COMMENT 'it''s',\n  \
                 ADD KEY `users_age_idx` (`age`)"
                    .to_owned(),
                "RENAME TABLE `app`.`users` TO `app`.`members`".to_owned(),
            ]
        );
    }

    #[test]
    fn alter_drops_and_replaces_keys() {
        let original = loaded(sample());
        let mut edited = original.clone();
        edited.columns.remove(2);
        edited.primary_key = vec!["id".into(), "email".into()];
        edited.indexes.clear();
        let sql = alter_table(Dialect::MySql, &original, &edited).unwrap();
        assert_eq!(
            sql,
            vec![
                "ALTER TABLE `app`.`users`\n  DROP PRIMARY KEY,\n  DROP INDEX `users_email_uq`,\n  DROP COLUMN `age`,\n  \
                 ADD PRIMARY KEY (`id`, `email`)"
            ]
        );
    }

    #[test]
    fn foreign_keys_are_dropped_before_and_added_after_other_changes() {
        use super::super::tests::with_fk;
        use super::super::{FkAction, ForeignKeyDef};
        use crate::sql::TableRef;
        let sql = create_table(Dialect::MySql, &with_fk(sample())).unwrap();
        assert!(
            sql[0].contains("CONSTRAINT `users_team_fk` FOREIGN KEY (`team_id`) REFERENCES `app`.`teams` (`id`) ON DELETE CASCADE"),
            "{}",
            sql[0]
        );
        let original = loaded(with_fk(sample()));
        let mut edited = original.clone();
        edited.foreign_keys[0].on_update = FkAction::Cascade;
        edited.columns.push(ColumnDef::new("boss_id", "int"));
        edited.foreign_keys.push(ForeignKeyDef {
            name: "boss_fk".into(),
            columns: vec!["boss_id".into()],
            ref_table: TableRef::new(None, "members"),
            ref_columns: vec!["id".into()],
            ..Default::default()
        });
        edited.name = "members".into();
        let sql = alter_table(Dialect::MySql, &original, &edited).unwrap();
        assert_eq!(
            sql,
            vec![
                "ALTER TABLE `app`.`users`\n  DROP FOREIGN KEY `users_team_fk`",
                "ALTER TABLE `app`.`users`\n  ADD COLUMN `boss_id` int NULL",
                "ALTER TABLE `app`.`users`\n  \
                 ADD CONSTRAINT `users_team_fk` FOREIGN KEY (`team_id`) REFERENCES `app`.`teams` (`id`) ON DELETE CASCADE ON UPDATE CASCADE,\n  \
                 ADD CONSTRAINT `boss_fk` FOREIGN KEY (`boss_id`) REFERENCES `app`.`users` (`id`)",
                "RENAME TABLE `app`.`users` TO `app`.`members`",
            ]
        );
    }
}
