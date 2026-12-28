//! Upgrading from every schema version there ever was, with mail in it.
//!
//! The old databases are made by the migrations themselves, stopped at that
//! version, not by rewinding a current one: a step that needs a table or
//! column of a later version fails here as it would on a user's computer.

use super::*;
use crate::db::MIGRATIONS;

/// The first version that can hold mail.
const FIRST_WITH_MAIL: usize = 2;

fn columns(conn: &rusqlite::Connection, schema: &str, table: &str) -> Vec<String> {
    let mut stmt = conn
        .prepare("SELECT name FROM pragma_table_info(?1, ?2)")
        .unwrap();
    let rows = stmt.query_map([table, schema], |r| r.get(0)).unwrap();
    rows.collect::<rusqlite::Result<_>>().unwrap()
}

/// A database as version `version` left it, holding what `current` holds as
/// far as that version could store it.
fn database_at(version: usize, path: &std::path::Path, current: &std::path::Path) {
    let conn = rusqlite::Connection::open(path).unwrap();
    for step in &MIGRATIONS[..version] {
        conn.execute_batch(step.sql).unwrap();
        if let Some(then) = step.then {
            then(&conn).unwrap_or_else(|e| panic!("an empty database to v{version}: {e:?}"));
        }
    }
    conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
    conn.execute("ATTACH ?1 AS current", [current.to_str().unwrap()])
        .unwrap();
    let tables: Vec<String> = {
        let mut stmt = conn
            .prepare(
                "SELECT name FROM main.sqlite_schema WHERE type = 'table'
                 AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'messages_fts%'",
            )
            .unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    };
    for table in tables {
        let new = columns(&conn, "current", &table);
        let shared: Vec<String> = columns(&conn, "main", &table)
            .into_iter()
            .filter(|c| new.contains(c))
            .collect();
        let shared = shared.join(", ");
        conn.execute_batch(&format!(
            "INSERT OR REPLACE INTO main.{table} ({shared})
             SELECT {shared} FROM current.{table};"
        ))
        .unwrap();
    }
    conn.execute_batch(&format!(
        "INSERT INTO messages_fts (rowid, subject, sender, recipients, cc, body, filenames)
             SELECT rowid, subject, COALESCE(from_name, '') || ' ' || from_email, to_json, '',
                    snippet, ''
             FROM main.messages;
         PRAGMA user_version = {version};"
    ))
    .unwrap();
}

#[test]
fn every_old_version_with_mail_upgrades_and_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let current = dir.path().join("current.db");
    let now = Timestamp::now().0;
    let (a, inbox, hits);
    {
        let s = SqliteStore::open(&current).unwrap();
        a = account(&s, "me@example.com");
        system_labels(&s, a);
        testkit::seed_mailbox(&s, a, &MailboxSpec::new(7, 200)).unwrap();
        // What the steps treat specially: a thread waiting for an answer
        // (v7), hidden mail (v7) and quoted headers in snippets (v5, v6).
        let mut quoted = message(a, "q", "t-q", "Ada <ada@x.org>", "Q", now, &["INBOX"]);
        quoted.message.snippet = "Fine. On Mon, 1 Jun 2026, Me wrote: before".into();
        apply(
            &s,
            a,
            vec![
                quoted,
                message(
                    a,
                    "w",
                    "t-w",
                    "me@example.com",
                    "Zebra",
                    now - DAY,
                    &["SENT"],
                ),
                message(a, "x", "t-x", "p@spam.example", "win", now, &["SPAM"]),
            ],
        );
        inbox = listed(&s, a, "INBOX");
        hits = found(&s, "zebra");
        assert!(inbox.len() > 10 && hits == ["t-w"]);
    }
    for version in FIRST_WITH_MAIL..=MIGRATIONS.len() {
        let path = dir.path().join(format!("v{version}.db"));
        database_at(version, &path, &current);
        let s = SqliteStore::open(&path).unwrap_or_else(|e| panic!("from v{version}: {e}"));
        assert_eq!(s.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(listed(&s, a, "INBOX"), inbox, "from v{version}");
        assert_eq!(found(&s, "zebra"), hits, "from v{version}");
        check_invariants(&s);
        // The upgraded store takes new mail.
        let new = message(a, "n", "t-n", "b@x.org", "New", now + 1, &["INBOX"]);
        apply(&s, a, vec![new]);
        assert_eq!(listed(&s, a, "INBOX")[0], "t-n", "from v{version}");
        s.with_writer(|conn| {
            let ok: String = conn
                .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                .unwrap();
            assert_eq!(ok, "ok", "from v{version}");
            let dangling = conn
                .prepare("PRAGMA foreign_key_check")
                .unwrap()
                .exists([])
                .unwrap();
            assert!(!dangling, "from v{version}");
            Ok(())
        })
        .unwrap();
    }
}
