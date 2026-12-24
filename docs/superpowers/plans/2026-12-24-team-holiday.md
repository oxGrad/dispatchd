# Team-wide Holidays Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A lead marks a named one-day or multi-day holiday once, and the bot stays silent and counts nothing against anyone on those days.

**Architecture:** A new `holidays` table holds one row per holiday, owned by a serenity-free `src/holidays.rs`. The ticker, `backfill_missed` and `/team performance` ask it about dates at read time, so no recorded miss or leave row is ever changed. `/team holiday` is a subcommand group beside `leave`.

**Tech Stack:** Rust, `rusqlite` + `rusqlite_migration`, `jiff`, `serenity`. No new dependencies.

**Spec:** `docs/superpowers/specs/2026-12-24-team-holiday-design.md`

## Global Constraints

- Every `/team holiday` subcommand is gated on `members::is_active_lead`; replies are ephemeral.
- Dates are inclusive `YYYY-MM-DD`. `start` alone = one day. At most 60 days.
- `name`: trimmed, not empty, at most 80 characters (`chars().count()`, not bytes).
- Overlaps are refused on `add` and `edit`, naming the existing holiday.
- Never write to `missed_submissions` or `member_leave`.
- Adding or removing a holiday posts nothing in Discord beyond the ephemeral reply.
- DB tests use a real tempfile DB, never `:memory:` (copy `open_test_db` from `src/leave.rs`).
- No em dashes in new text. Commit messages carry no attribution lines or session URLs.
- Before each commit, clean: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.

## Review Focus

1. A two-digit year (`26-12-25`), which `strptime` reads as year 26: refused, not saved as a holiday that never happens. (Task 1)
2. `edit` that keeps or shifts a holiday within its own dates: must not be refused as overlapping itself. (Task 1)
3. Free text typed into `holiday:` instead of picking a suggestion: a clear reply, not a silent failure. (Task 3)
4. The same holiday name in two years: suggestions must tell them apart. (Task 3)
5. `/help` going past Discord's 2000-character limit (it is at 1834 now), which would break the whole command. (Task 3)

---

### Task 1: Holiday storage

**Files:**
- Create: `src/db/migrations/0010_holidays.sql`, `src/holidays.rs` (tests inline)
- Modify: `src/db/mod.rs` (migration list, both `table_names` assertions), `src/main.rs` (module list)

**Interfaces:**
- Consumes: `recap::resolve_day_or_range(start, end, today) -> Result<(String, String), String>`, `entries::short_date(&str) -> String`
- Produces, in `crate::holidays`:

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holiday { pub id: i64, pub name: String, pub start_date: String, pub end_date: String }
impl Holiday {
    pub fn contains(&self, date: &str) -> bool;
    pub fn dates(&self) -> String; // "Dec 25" or "Mar 9 to Mar 12"
}
// Outer Err = DB fault. Inner Err = user-facing message, "⚠️ ..." like recap.rs.
pub fn add(conn: &Connection, name: &str, start: &str, end: Option<&str>) -> Result<Result<Holiday, String>>;
/// Ok(Ok((before, after)))
pub fn edit(conn: &Connection, id: i64, name: Option<&str>, start: Option<&str>, end: Option<&str>)
    -> Result<Result<(Holiday, Holiday), String>>;
pub fn remove(conn: &Connection, id: i64) -> Result<Option<Holiday>>;
/// The holiday covering `date`, if any.
pub fn on(conn: &Connection, date: &str) -> Result<Option<Holiday>>;
/// Holidays touching [start, end], by start date.
pub fn list(conn: &Connection, start: &str, end: &str) -> Result<Vec<Holiday>>;
```

- [ ] **Step 1: Add the migration**

```sql
-- Team-wide holidays, dates inclusive. Never pruned: /team performance
-- reads them for past periods.
CREATE TABLE holidays (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL,
    start_date TEXT NOT NULL,
    end_date   TEXT NOT NULL
);
```

Register it after `0009` and add `"holidays"` (after `"github_sync_state"`) to both table lists in the `db` tests. Add `#[allow(dead_code)] mod holidays;` to `main.rs`; Task 3 removes the `allow`.

- [ ] **Step 2: Write the failing tests in `src/holidays.rs`**

`added(&conn, name, start, end)` is a test helper that double-unwraps `add`.

```rust
#[test]
fn start_alone_is_one_day_and_both_dates_are_inclusive() {
    let conn = open_test_db();
    let xmas = added(&conn, "  Christmas ", "2026-12-25", None);
    assert_eq!((xmas.name.as_str(), xmas.end_date.as_str()), ("Christmas", "2026-12-25"));
    assert_eq!(xmas.dates(), "Dec 25");
    let lebaran = added(&conn, "Lebaran", "2027-03-09", Some("2027-03-12"));
    assert_eq!(lebaran.dates(), "Mar 9 to Mar 12");
    for (date, hit) in [("2027-03-08", false), ("2027-03-09", true), ("2027-03-12", true), ("2027-03-13", false)] {
        assert_eq!(on(&conn, date).unwrap().is_some(), hit, "{date}");
        assert_eq!(lebaran.contains(date), hit, "{date}");
    }
}

#[test]
fn add_refuses_bad_input_and_saves_nothing() {
    let conn = open_test_db();
    for (name, start, end) in [
        ("   ", "2026-12-25", None),
        (&"x".repeat(81) as &str, "2026-12-25", None),
        ("X", "25-12-2026", None),
        ("X", "26-12-25", None), // strptime reads this as year 26
        ("X", "2026-12-25", Some("2026-12-24")),
        ("X", "2026-01-01", Some("2026-03-02")), // 61 days
    ] {
        assert!(add(&conn, name, start, end).unwrap().is_err(), "{name} {start} {end:?}");
    }
    assert!(list(&conn, "0000-01-01", "9999-12-31").unwrap().is_empty());
    added(&conn, &"é".repeat(80), "2026-12-25", None);
}

#[test]
fn overlaps_are_refused_by_name() {
    let conn = open_test_db();
    added(&conn, "Lebaran", "2027-03-09", Some("2027-03-12"));
    let err = add(&conn, "Other", "2027-03-12", Some("2027-03-15")).unwrap().unwrap_err();
    assert!(err.contains("Lebaran") && err.contains("Mar 9 to Mar 12"), "{err}");
    let next = added(&conn, "Other", "2027-03-13", None);
    assert!(edit(&conn, next.id, None, Some("2027-03-12"), None).unwrap().is_err());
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
    assert_eq!((renamed.name.as_str(), span(&renamed)), ("Christmas", d("2026-12-25", "2026-12-25")));
    // One-day: start alone moves it.
    assert_eq!(span(&go(None, Some("2026-12-24"), None)), d("2026-12-24", "2026-12-24"));
    // Extending over its own dates isn't an overlap with itself.
    assert_eq!(span(&go(None, None, Some("2026-12-26"))), d("2026-12-24", "2026-12-26"));
    // Multi-day: start alone changes just the start.
    assert_eq!(span(&go(None, Some("2026-12-25"), None)), d("2026-12-25", "2026-12-26"));

    assert!(edit(&conn, h.id, None, Some("2026-12-27"), None).unwrap().is_err()); // after its end
    assert!(edit(&conn, h.id, None, None, None).unwrap().is_err()); // nothing to change
    assert!(edit(&conn, 999, Some("X"), None, None).unwrap().is_err()); // no such holiday
}

#[test]
fn list_returns_anything_touching_the_range_and_remove_deletes() {
    let conn = open_test_db();
    let b = added(&conn, "New Year", "2026-12-31", Some("2027-01-01"));
    let a = added(&conn, "Christmas", "2026-12-25", None);
    assert_eq!(list(&conn, "2026-01-01", "2026-12-31").unwrap(), vec![a.clone(), b.clone()]);
    assert_eq!(list(&conn, "2027-01-01", "2027-12-31").unwrap(), vec![b]);
    assert_eq!(remove(&conn, a.id).unwrap(), Some(a.clone()));
    assert_eq!(remove(&conn, a.id).unwrap(), None);
}
```

- [ ] **Step 3: Run them and see them fail**

Run: `cargo test holidays`. Expected: compile errors for the missing functions.

- [ ] **Step 4: Implement `src/holidays.rs`**

- `add` and `edit` share one private validator for name, dates and overlap (excluding the edited id).
- Resolve dates with `recap::resolve_day_or_range(Some(start), Some(end), start)` and store its canonical output. Refuse a resolved start before `2000-01-01` with the "use YYYY-MM-DD" wording.
- In `edit`, the end is: the given `end`; else the given `start` if the holiday was one day; else the old end.

- [ ] **Step 5: Run `cargo test`.** Expected: all pass, including `db::tests`.

- [ ] **Step 6: Commit** as `feat: store team-wide holidays`

---

### Task 2: Holidays silence the ritual and don't count

**Files:**
- Modify: `src/discord/ticker.rs` (`tick`), `src/followups.rs` (`backfill_missed`), `src/performance.rs`, `src/discord/team.rs` (`build_performance`)
- Test: inline in the same files

**Interfaces:**
- Consumes: `holidays::{Holiday, add, on, list, remove}` from Task 1
- Produces:
  - `ticker.rs`: `fn ritual_runs(conn: &Connection, date: &str, weekday: Weekday, run_on_weekends: bool) -> anyhow::Result<bool>`
  - `performance.rs`: `format_performance_file(rows, start, end, with_github, rules_since, holidays: &[Holiday])` (new last parameter; pass `&[]` in the five existing test calls)

- [ ] **Step 1: Write the failing tests**

`ticker.rs` (open a tempfile DB as `alert_db` does):

```rust
#[test]
fn the_ritual_stops_on_weekends_and_holidays() {
    let conn = open_test_db();
    crate::holidays::add(&conn, "Christmas", "2026-12-25", None).unwrap().unwrap();
    let runs = |date, day, weekends| ritual_runs(&conn, date, day, weekends).unwrap();
    assert!(runs("2026-12-24", Weekday::Thursday, false));
    assert!(!runs("2026-12-25", Weekday::Friday, false));
    assert!(!runs("2026-12-25", Weekday::Friday, true));
    assert!(!runs("2026-12-26", Weekday::Saturday, false));
    assert!(runs("2026-12-26", Weekday::Saturday, true));
}
```

`followups.rs`:

```rust
#[test]
fn backfill_skips_a_holiday_even_if_someone_worked() {
    let conn = open_test_db();
    rules_in_force(&conn);
    seed_member(&conn, "1", "A");
    entries::insert_todo(&conn, "1", "2026-09-29", "x", None, None).unwrap();
    crate::holidays::add(&conn, "H", "2026-09-29", None).unwrap().unwrap();
    assert!(backfill_missed(&conn, "2026-10-01", false, &utc_rules()).unwrap().is_empty());
    assert!(!crate::reminders::already_sent(&conn, "2026-09-29", "missed_recorded").unwrap());
}
```

`performance.rs` (existing `fixture()`: Bima is sick Nov 4, missed Nov 5 and 6):

```rust
#[test]
fn a_holiday_is_not_expected_hides_misses_and_beats_leave() {
    let conn = fixture();
    let bima = || performance(&conn, "2026-11-01", "2026-11-30", None).unwrap().remove(1);
    let before = bima();
    let h = crate::holidays::add(&conn, "H", "2026-11-04", Some("2026-11-05")).unwrap().unwrap();
    let during = bima();
    assert_eq!((during.expected, during.on_time), (3, 2));
    assert!(during.sick_dates.is_empty() && during.missed_todo.is_empty());
    assert_eq!(during.missed_progress, vec!["2026-11-06"]);
    crate::holidays::remove(&conn, h.id).unwrap();
    assert_eq!(bima(), before);
}

#[test]
fn the_file_header_lists_holidays() {
    let conn = fixture();
    crate::holidays::add(&conn, "Diwali", "2026-11-04", Some("2026-11-05")).unwrap().unwrap();
    crate::holidays::add(&conn, "Founders", "2026-11-20", None).unwrap().unwrap();
    let hs = crate::holidays::list(&conn, "2026-11-01", "2026-11-30").unwrap();
    let file = format_performance_file(&[], "2026-11-01", "2026-11-30", false, None, &hs);
    assert!(file.contains("\n> Holidays: Diwali (Nov 4 to Nov 5), Founders (Nov 20)\n"), "{file}");
    let none = format_performance_file(&[], "2026-11-01", "2026-11-30", false, None, &[]);
    assert!(!none.contains("Holidays"));
}
```

`team.rs`: a test `no_pending_note_on_a_holiday`. Seed one `senior` member and call `build_performance(&conn, "2026-12-24", "2026-12-24", "2026-12-24", None, t("16:00"), false)`. The content contains `"haven't been recorded yet"` before adding a holiday on that date, and doesn't after.

- [ ] **Step 2: Run `cargo test`.** Expected: compile errors for `ritual_runs` and the new parameter.

- [ ] **Step 3: Implement**

- `tick`: replace the weekend check with `ritual_runs`. On `Err`, log with `eprintln!` and return, so a DB fault never pings people on a holiday. Lock the DB in its own block so the guard is dropped before any await.
- `backfill_missed`: skip dates where `holidays::on` is `Some`, next to the weekend skip.
- `performance`: drop dates inside any holiday in `[start, end]` from `recorded`, `leave_dates` and `sick_dates`. Missed columns follow, since they are limited to expected days.
- `format_performance_file`: add the holiday line before the old-rule note.
- `build_performance`: pass `holidays::list(conn, start, end)?`, and treat today as a ritual day only if `holidays::on(conn, today)?` is `None`.

- [ ] **Step 4: Run `cargo test`.** Expected: all pass.

- [ ] **Step 5: Commit** as `feat: skip the standup ritual on holidays`

---

### Task 3: `/team holiday` command and docs

**Files:**
- Modify: `src/discord/team.rs`, `src/discord/mod.rs`, `src/discord/help.rs`, `src/main.rs` (drop the `allow`), `docs/user-guide.md`, `CLAUDE.md`
- Test: inline in `team.rs` and `help.rs`

**Interfaces:**
- Consumes: everything Task 1 produces; `is_ritual_day`, `date_option`, `reply_in_chunks`, `status::split_into_messages`, `recap::resolve_month_or_range`
- Produces, in `team.rs`:
  - `pub fn group_subcommand<'a>(options: &'a [CommandDataOption], group: &str) -> Option<(&'a str, &'a [CommandDataOption])>`, replacing `leave_subcommand` at its three call sites
  - `pub async fn handle_holiday(ctx, command, sub, options, db, timezone, run_on_weekends)`, types as in `handle_leave`
  - `fn holiday_suggestions(holidays: Vec<Holiday>, today: &str, partial: &str) -> Vec<(String, String)>` (label, id)
  - `fn format_holiday_list(rows: &[Holiday], start: &str, end: &str) -> String`
  - `fn resumes_today(before: &Holiday, after: Option<&Holiday>, today: &str, run_on_weekends: bool) -> bool`

- [ ] **Step 1: Write the failing tests**

`h(id, name, start, end)` is a test helper building a `Holiday`.

```rust
#[test]
fn holiday_suggestions_put_upcoming_first_and_show_the_year() {
    let all = vec![
        h(1, "Christmas", "2025-12-25", "2025-12-25"),
        h(2, "Lebaran", "2026-03-20", "2026-03-24"),
        h(3, "Christmas", "2026-12-25", "2026-12-25"),
        h(4, "Lebaran", "2027-03-09", "2027-03-12"),
    ];
    let ids = |partial| -> Vec<String> {
        holiday_suggestions(all.clone(), "2026-12-25", partial).into_iter().map(|(_, id)| id).collect()
    };
    assert_eq!(ids(""), ["3", "4", "2", "1"]); // soonest upcoming, then most recent past
    assert_eq!(ids("christ"), ["3", "1"]);
    assert_eq!(ids("2027"), ["4"]);
    let top = &holiday_suggestions(all.clone(), "2026-12-25", "")[0];
    assert_eq!(top.0, "2026-12-25 · Christmas");
    let many = (0..30).map(|i| h(i, "X", "2027-01-01", "2027-01-01")).collect();
    assert_eq!(holiday_suggestions(many, "2026-12-25", "").len(), 25);
}

#[test]
fn holiday_list_formats_one_line_per_holiday() {
    let rows = [h(1, "Lebaran", "2027-03-09", "2027-03-12"), h(2, "Christmas", "2027-12-25", "2027-12-25")];
    assert_eq!(
        format_holiday_list(&rows, "2027-01-01", "2027-12-31"),
        "🎉 **Holidays 2027-01-01 to 2027-12-31**\n• Mar 9 to Mar 12 · Lebaran\n• Dec 25 · Christmas"
    );
    assert_eq!(
        format_holiday_list(&[], "2027-01-01", "2027-12-31"),
        "No holidays between 2027-01-01 and 2027-12-31."
    );
}

#[test]
fn today_resumes_only_when_a_working_day_stops_being_a_holiday() {
    let fri = h(1, "X", "2026-12-25", "2026-12-25");
    let thu = h(1, "X", "2026-12-24", "2026-12-24");
    assert!(resumes_today(&fri, None, "2026-12-25", false));
    assert!(resumes_today(&fri, Some(&thu), "2026-12-25", false));
    assert!(!resumes_today(&fri, Some(&fri), "2026-12-25", false));
    assert!(!resumes_today(&thu, None, "2026-12-25", false));
    let sat = h(1, "X", "2026-12-26", "2026-12-26");
    assert!(!resumes_today(&sat, None, "2026-12-26", false));
}
```

In `help.rs`, add `"/team holiday"` to the needles and assert `HELP_TEXT.chars().count() <= 2000`.

- [ ] **Step 2: Run `cargo test`.** Expected: compile errors for the new functions.

- [ ] **Step 3: Register the group** as `holiday_group()`, added after `leave_group()`

| Subcommand | Options (all String) |
|---|---|
| `add` | `name` required, `max_length(80)`; `start` required; `end` optional |
| `edit` | `holiday` required + autocomplete; `name` (`max_length(80)`), `start`, `end` optional |
| `remove` | `holiday` required + autocomplete |
| `list` | `start`, `end` optional, described as "default: this year" |

Add "holidays" to the `/team` description, keeping it within Discord's 100 characters.

- [ ] **Step 4: Implement `handle_holiday`, dispatch and autocomplete**

- Same permission gate, error handling and chunked reply as `handle_leave`.
- `holiday:` parses to `i64`; anything else replies `⚠️ Pick a holiday from the suggestions.`
- `list` with no dates covers Jan 1 to Dec 31 of today's year; otherwise `resolve_month_or_range(start, end, today, 366)`.
- Replies: `✅ Holiday added: Christmas (Dec 25).`, `✅ Holiday updated: ...`, `✅ Holiday removed: ...`.
- When `resumes_today`, append: `\nℹ️ Today is a working day again: reminders already due go out shortly and today's cut-offs apply.`
- `mod.rs`: a `"team"` arm for the `holiday` group beside the `leave` one.
- `handle_autocomplete`: `edit` and `remove` in the `holiday` group use `holiday_suggestions` over `holidays::list(&conn, "0000-01-01", "9999-12-31")`, checked before the member fallback.

- [ ] **Step 5: Update the text**

- `help.rs`: ``/team holiday add|edit|remove|list` - (tech lead only) team-wide days off; the bot stays silent``, formatted like its neighbours.
- `docs/user-guide.md`: a `/team holiday` section after `/team leave` with the four commands, what silence means (`/todo` and `/progress` still save and show in `/recap`), holiday beats leave, and removing today's holiday. Mention holidays in the automatic-reminders paragraph on leave and in the `/team performance` "days expected" bullet.
- `CLAUDE.md`: add `holidays.rs` to the layout, and update the `db/`, `followups.rs`, `performance.rs`, `team.rs` and `ticker.rs` entries.

- [ ] **Step 6: Full check**

Remove the `allow(dead_code)`. Run `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test && cargo build --release`. Expected: all clean.

- [ ] **Step 7: Commit** as `feat: add /team holiday (closes #35)`

- [ ] **Step 8: Live check (needs a real bot token and test guild; report it as not done if unavailable)**

Using `just testenv-run`: add a holiday for today and confirm no thread or ping appears past `thread_creation_time`. Edit it with a suggestion, list it, remove it, and confirm the reply's note and that due reminders then post.
