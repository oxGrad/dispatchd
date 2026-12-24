use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::Connection;
use rusqlite_migration::{M, Migrations};

fn migrations() -> Migrations<'static> {
    Migrations::new(vec![
        M::up(include_str!("migrations/0001_initial.sql")),
        M::up(include_str!("migrations/0002_daily_threads.sql")),
        M::up(include_str!("migrations/0003_thread_sync_cursor.sql")),
        M::up(include_str!("migrations/0004_sow_ref.sql")),
        M::up(include_str!("migrations/0005_members_is_admin.sql")),
        M::up(include_str!("migrations/0006_missed_submissions.sql")),
        M::up(include_str!("migrations/0007_entries_indexes.sql")),
        M::up(include_str!("migrations/0008_github.sql")),
        M::up(include_str!("migrations/0009_cutoffs_leave_carryover.sql")),
        M::up(include_str!("migrations/0010_holidays.sql")),
    ])
}

/// Opens (creating if needed) the SQLite DB at `path`, sets the pragmas the
/// handover doc calls for, and migrates the schema to the latest version.
/// Safe to call on every startup - migrations are idempotent, and the
/// pragmas below must be re-applied per-connection anyway.
pub fn open(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }

    let mut conn = Connection::open(path)
        .with_context(|| format!("failed to open database {}", path.display()))?;

    // PRAGMA foreign_keys is per-connection, not persisted by SQLite.
    conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;")
        .context("failed to set database pragmas")?;

    migrations()
        .to_latest(&mut conn)
        .context("failed to run database migrations")?;

    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table_names(conn: &Connection) -> Vec<String> {
        // `entries.id ... AUTOINCREMENT` makes SQLite create its own
        // internal `sqlite_sequence` bookkeeping table - not part of our
        // schema, so it's excluded here rather than asserted on.
        let mut stmt = conn
            .prepare(
                "SELECT name FROM sqlite_master
                 WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
                 ORDER BY name",
            )
            .unwrap();
        stmt.query_map([], |row| row.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }

    #[test]
    fn fresh_open_creates_all_tables() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(&dir.path().join("dispatchd.sqlite3")).unwrap();
        assert_eq!(
            table_names(&conn),
            vec![
                "app_meta",
                "daily_threads",
                "entries",
                "followups_sent",
                "github_issue_assignees",
                "github_issues",
                "github_pr_issues",
                "github_prs",
                "github_reviews",
                "github_sync_state",
                "holidays",
                "member_leave",
                "members",
                "missed_submissions",
                "reminders_sent",
                "uptime_spans"
            ]
        );
    }

    #[test]
    fn pragmas_are_set() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(&dir.path().join("dispatchd.sqlite3")).unwrap();

        let foreign_keys: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .unwrap();
        assert_eq!(foreign_keys, 1);

        let journal_mode: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal_mode.to_lowercase(), "wal");
    }

    #[test]
    fn members_has_is_admin_defaulting_to_false() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(&dir.path().join("dispatchd.sqlite3")).unwrap();
        conn.execute(
            "INSERT INTO members (discord_user_id, name, role, is_lead) VALUES ('1', 'A', 'senior', 0)",
            [],
        )
        .unwrap();
        let is_admin: bool = conn
            .query_row(
                "SELECT is_admin FROM members WHERE discord_user_id = '1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!is_admin);
    }

    #[test]
    fn reopening_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dispatchd.sqlite3");

        let conn1 = open(&path).unwrap();
        drop(conn1);
        let conn2 = open(&path).unwrap();

        assert_eq!(
            table_names(&conn2),
            vec![
                "app_meta",
                "daily_threads",
                "entries",
                "followups_sent",
                "github_issue_assignees",
                "github_issues",
                "github_pr_issues",
                "github_prs",
                "github_reviews",
                "github_sync_state",
                "holidays",
                "member_leave",
                "members",
                "missed_submissions",
                "reminders_sent",
                "uptime_spans"
            ]
        );
    }
}
