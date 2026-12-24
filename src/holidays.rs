//! Team-wide holidays (`holidays`), serenity-free. Readers ask about dates
//! at read time, so recorded misses and leave rows are never touched.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::entries::short_date;

pub const MAX_NAME_CHARS: usize = 80;
pub const GONE: &str = "⚠️ That holiday no longer exists.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holiday {
    pub id: i64,
    pub name: String,
    pub start_date: String,
    pub end_date: String,
}

impl Holiday {
    fn from_row(r: &Row) -> rusqlite::Result<Holiday> {
        Ok(Holiday {
            id: r.get(0)?,
            name: r.get(1)?,
            start_date: r.get(2)?,
            end_date: r.get(3)?,
        })
    }

    pub fn contains(&self, date: &str) -> bool {
        self.start_date.as_str() <= date && date <= self.end_date.as_str()
    }

    /// "Dec 25", or "Mar 9 to Mar 12" for more than one day.
    pub fn dates(&self) -> String {
        let start = short_date(&self.start_date);
        if self.start_date == self.end_date {
            return start;
        }
        format!("{start} to {}", short_date(&self.end_date))
    }

    /// Like `dates`, but `YYYY-MM-DD`: confirmations must show the year, or a
    /// holiday saved in the wrong one looks right.
    pub fn full_dates(&self) -> String {
        if self.start_date == self.end_date {
            return self.start_date.clone();
        }
        format!("{} to {}", self.start_date, self.end_date)
    }
}

/// Checks a holiday about to be written and returns it normalized. The inner
/// `Err` is a user-facing message. `id` is the row being edited (0 when
/// adding), so it never overlaps itself.
fn validate(
    conn: &Connection,
    id: i64,
    name: &str,
    start: &str,
    end: Option<&str>,
) -> Result<Result<Holiday, String>> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        return Ok(Err(format!(
            "⚠️ A holiday name must be 1 to {MAX_NAME_CHARS} characters."
        )));
    }
    let (start_date, end_date) = match crate::recap::resolve_day_or_range(Some(start), end, start) {
        Ok(range) => range,
        Err(msg) => return Ok(Err(msg)),
    };
    // strptime reads "26-12-25" as the year 26.
    if start_date.as_str() < "2000-01-01" {
        return Ok(Err(format!(
            "⚠️ Invalid start date {start:?} - use YYYY-MM-DD."
        )));
    }
    if let Some(other) = list(conn, &start_date, &end_date)?
        .into_iter()
        .find(|h| h.id != id)
    {
        return Ok(Err(format!(
            "⚠️ That overlaps {} ({}). Edit or remove it first.",
            other.name,
            other.full_dates()
        )));
    }
    Ok(Ok(Holiday {
        id,
        name: name.to_string(),
        start_date,
        end_date,
    }))
}

/// Adds a holiday; no `end` means one day. The outer `Err` is a DB fault, the
/// inner one a user-facing message.
pub fn add(
    conn: &Connection,
    name: &str,
    start: &str,
    end: Option<&str>,
) -> Result<Result<Holiday, String>> {
    let mut holiday = match validate(conn, 0, name, start, end)? {
        Ok(h) => h,
        Err(msg) => return Ok(Err(msg)),
    };
    conn.execute(
        "INSERT INTO holidays (name, start_date, end_date) VALUES (?1, ?2, ?3)",
        params![holiday.name, holiday.start_date, holiday.end_date],
    )?;
    holiday.id = conn.last_insert_rowid();
    Ok(Ok(holiday))
}

/// Changes only the given fields; returns `(before, after)`. A new `start`
/// alone moves a one-day holiday, but only the start of a longer one. Errors
/// as in `add`.
pub fn edit(
    conn: &Connection,
    id: i64,
    name: Option<&str>,
    start: Option<&str>,
    end: Option<&str>,
) -> Result<Result<(Holiday, Holiday), String>> {
    if name.is_none() && start.is_none() && end.is_none() {
        return Ok(Err(
            "⚠️ Nothing to change - give a new name, start or end.".to_string()
        ));
    }
    let Some(before) = get(conn, id)? else {
        return Ok(Err(GONE.to_string()));
    };
    let one_day = before.start_date == before.end_date;
    let new_end = match (end, start) {
        (None, Some(start)) if one_day => start,
        _ => end.unwrap_or(&before.end_date),
    };
    let after = match validate(
        conn,
        id,
        name.unwrap_or(&before.name),
        start.unwrap_or(&before.start_date),
        Some(new_end),
    )? {
        Ok(h) => h,
        Err(msg) => return Ok(Err(msg)),
    };
    conn.execute(
        "UPDATE holidays SET name = ?2, start_date = ?3, end_date = ?4 WHERE id = ?1",
        params![id, after.name, after.start_date, after.end_date],
    )?;
    Ok(Ok((before, after)))
}

fn get(conn: &Connection, id: i64) -> Result<Option<Holiday>> {
    Ok(conn
        .query_row(
            "SELECT id, name, start_date, end_date FROM holidays WHERE id = ?1",
            [id],
            Holiday::from_row,
        )
        .optional()?)
}

/// Deletes a holiday and returns it; `None` if it was already gone.
pub fn remove(conn: &Connection, id: i64) -> Result<Option<Holiday>> {
    let holiday = get(conn, id)?;
    conn.execute("DELETE FROM holidays WHERE id = ?1", [id])?;
    Ok(holiday)
}

/// The holiday covering `date`, if any.
pub fn on(conn: &Connection, date: &str) -> Result<Option<Holiday>> {
    Ok(list(conn, date, date)?.pop())
}

/// Holidays touching `[start, end]`, by start date.
pub fn list(conn: &Connection, start: &str, end: &str) -> Result<Vec<Holiday>> {
    Ok(conn
        .prepare(
            "SELECT id, name, start_date, end_date FROM holidays
             WHERE start_date <= ?2 AND end_date >= ?1 ORDER BY start_date",
        )?
        .query_map([start, end], Holiday::from_row)?
        .collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_test_db() -> Connection {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.keep().join("d.sqlite3");
        crate::db::open(&path).unwrap()
    }

    fn added(conn: &Connection, name: &str, start: &str, end: Option<&str>) -> Holiday {
        add(conn, name, start, end).unwrap().unwrap()
    }

    #[test]
    fn start_alone_is_one_day_and_both_dates_are_inclusive() {
        let conn = open_test_db();
        let xmas = added(&conn, "  Christmas ", "2026-12-25", None);
        assert_eq!(
            (xmas.name.as_str(), xmas.end_date.as_str()),
            ("Christmas", "2026-12-25")
        );
        assert_eq!(xmas.dates(), "Dec 25");
        let lebaran = added(&conn, "Lebaran", "2027-03-09", Some("2027-03-12"));
        assert_eq!(lebaran.dates(), "Mar 9 to Mar 12");
        for (date, hit) in [
            ("2027-03-08", false),
            ("2027-03-09", true),
            ("2027-03-12", true),
            ("2027-03-13", false),
        ] {
            assert_eq!(on(&conn, date).unwrap().is_some(), hit, "{date}");
            assert_eq!(lebaran.contains(date), hit, "{date}");
        }
    }

    #[test]
    fn add_refuses_bad_input_and_saves_nothing() {
        let conn = open_test_db();
        let long = "x".repeat(81);
        for (name, start, end) in [
            ("   ", "2026-12-25", None),
            (long.as_str(), "2026-12-25", None),
            ("X", "25-12-2026", None),
            ("X", "26-12-25", None), // strptime reads this as year 26
            ("X", "2026-12-25", Some("2026-12-24")),
            ("X", "2026-01-01", Some("2026-03-02")), // 61 days
        ] {
            assert!(
                add(&conn, name, start, end).unwrap().is_err(),
                "{name} {start} {end:?}"
            );
        }
        assert!(list(&conn, "0000-01-01", "9999-12-31").unwrap().is_empty());
        added(&conn, &"é".repeat(80), "2026-12-25", None);
    }

    #[test]
    fn overlaps_are_refused_by_name() {
        let conn = open_test_db();
        added(&conn, "Lebaran", "2027-03-09", Some("2027-03-12"));
        let err = add(&conn, "Other", "2027-03-12", Some("2027-03-15"))
            .unwrap()
            .unwrap_err();
        assert!(
            err.contains("Lebaran") && err.contains("2027-03-09 to 2027-03-12"),
            "{err}"
        );
        let next = added(&conn, "Other", "2027-03-13", None);
        assert!(
            edit(&conn, next.id, None, Some("2027-03-12"), None)
                .unwrap()
                .is_err()
        );
        assert_eq!(on(&conn, "2027-03-13").unwrap(), Some(next));
    }

    #[test]
    fn edit_changes_only_what_is_given() {
        let conn = open_test_db();
        let h = added(&conn, "Xmas", "2026-12-25", None);
        let go = |name, start, end| edit(&conn, h.id, name, start, end).unwrap().unwrap().1;
        let span = |h: &Holiday| (h.start_date.clone(), h.end_date.clone());
        let d = |a: &str, b: &str| (a.to_string(), b.to_string());

        let renamed = go(Some("Christmas"), None, None);
        assert_eq!(
            (renamed.name.as_str(), span(&renamed)),
            ("Christmas", d("2026-12-25", "2026-12-25"))
        );
        // One-day: start alone moves it.
        assert_eq!(
            span(&go(None, Some("2026-12-24"), None)),
            d("2026-12-24", "2026-12-24")
        );
        // Extending over its own dates isn't an overlap with itself.
        assert_eq!(
            span(&go(None, None, Some("2026-12-26"))),
            d("2026-12-24", "2026-12-26")
        );
        // Multi-day: start alone changes just the start.
        assert_eq!(
            span(&go(None, Some("2026-12-25"), None)),
            d("2026-12-25", "2026-12-26")
        );

        let refused = |id, name, start| edit(&conn, id, name, start, None).unwrap().is_err();
        assert!(refused(h.id, None, Some("2026-12-27"))); // after its end
        assert!(refused(h.id, None, None)); // nothing to change
        assert!(refused(999, Some("X"), None)); // no such holiday
    }

    #[test]
    fn list_returns_anything_touching_the_range_and_remove_deletes() {
        let conn = open_test_db();
        let b = added(&conn, "New Year", "2026-12-31", Some("2027-01-01"));
        let a = added(&conn, "Christmas", "2026-12-25", None);
        assert_eq!(
            list(&conn, "2026-01-01", "2026-12-31").unwrap(),
            vec![a.clone(), b.clone()]
        );
        assert_eq!(list(&conn, "2027-01-01", "2027-12-31").unwrap(), vec![b]);
        assert_eq!(remove(&conn, a.id).unwrap(), Some(a.clone()));
        assert_eq!(remove(&conn, a.id).unwrap(), None);
    }
}
