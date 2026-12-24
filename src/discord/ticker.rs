use std::sync::{Arc, Mutex};
use std::time::Duration;

use jiff::civil::{Time, Weekday};
use rusqlite::Connection;
use serenity::all::{
    ChannelId, ChannelType, CreateAllowedMentions, CreateAttachment, CreateMessage, CreateThread,
    Http,
};

use crate::config::Config;
use crate::{entries, followups, members, recap, reminders};

/// Pure time comparison - testable without a live clock or Discord types.
fn is_due(now: Time, trigger: Time) -> bool {
    now >= trigger
}

/// Pure weekday check - testable without a live clock or Discord types.
pub(super) fn is_weekend(day: Weekday) -> bool {
    matches!(day, Weekday::Saturday | Weekday::Sunday)
}

/// Runs forever, checking every `config.ticker_interval_seconds` whether
/// any of the three daily reminders are due. `tokio::time::interval` fires
/// immediately on its first tick, which doubles as the doc's "plus a check
/// on startup" - no special-casing needed.
/// Whether the standup ritual runs on `date`: not on a holiday, nor on a
/// weekend unless `run_on_weekends`.
fn ritual_runs(
    conn: &Connection,
    date: &str,
    weekday: Weekday,
    run_on_weekends: bool,
) -> anyhow::Result<bool> {
    Ok((run_on_weekends || !is_weekend(weekday)) && crate::holidays::on(conn, date)?.is_none())
}

pub async fn run(
    http: Arc<Http>,
    db: Arc<Mutex<Connection>>,
    channel_id: ChannelId,
    config: Config,
) {
    let rules = crate::cutoffs::Rules::from_config(&config);
    let span_id = {
        let today = entries::today_in(&config.timezone);
        let conn = db.lock().expect("db mutex poisoned");
        let span_id = match crate::cutoffs::start_span(&conn, jiff::Timestamp::now()) {
            Ok(id) => Some(id),
            Err(e) => {
                eprintln!("failed to start uptime span: {e}");
                None
            }
        };
        if let Err(e) = crate::cutoffs::ensure_rules_since(&conn, &today) {
            eprintln!("failed to record cut-off rules start date: {e}");
        }
        match followups::backfill_missed(&conn, &today, config.run_on_weekends, &rules) {
            Ok(dates) if !dates.is_empty() => {
                println!("backfilled missed submissions for {}", dates.join(", "))
            }
            Ok(_) => {}
            Err(e) => eprintln!("failed to backfill missed submissions: {e}"),
        }
        span_id
    };

    let every = Duration::from_secs(config.ticker_interval_seconds);
    // Uptime is bumped by its own task, not the tick, so a tick stuck on
    // slow or rate-limited Discord calls can't look like downtime and
    // waive a cut-off. Runs every day, weekends included; day_cutoffs
    // treats a window as waived unless this keeps up.
    if let Some(id) = span_id {
        let db = db.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(every);
            loop {
                interval.tick().await;
                let conn = db.lock().expect("db mutex poisoned");
                if let Err(e) = crate::cutoffs::touch_span(&conn, id, jiff::Timestamp::now()) {
                    eprintln!("failed to touch uptime span: {e}");
                }
            }
        });
    }

    let mut interval = tokio::time::interval(every);
    loop {
        interval.tick().await;
        tick(&http, &db, channel_id, &config, &rules).await;
    }
}

async fn tick(
    http: &Arc<Http>,
    db: &Arc<Mutex<Connection>>,
    channel_id: ChannelId,
    config: &Config,
    rules: &crate::cutoffs::Rules,
) {
    let now = jiff::Timestamp::now().to_zoned_datetime(config.timezone.clone());
    let date = now.date().to_string();
    let runs = {
        let conn = db.lock().expect("db mutex poisoned");
        ritual_runs(&conn, &date, now.weekday(), config.run_on_weekends)
    };
    match runs {
        Ok(true) => {}
        Ok(false) => return,
        Err(e) => {
            // Skip this tick: a late reminder beats pinging on a holiday.
            eprintln!("failed to check whether {date} is a holiday: {e:#}");
            return;
        }
    }
    let now_time = now.time();

    if is_due(now_time, config.thread_creation_time) {
        maybe_create_thread(http, db, channel_id, &date).await;
    }
    if is_due(now_time, config.todo_time) {
        maybe_fire_todo_reminder(http, db, &date, config).await;
    }
    if is_due(now_time, config.update_time) {
        maybe_fire_simple_reminder(
            http,
            db,
            &date,
            "update_reminder",
            "⏰ Time for your afternoon progress report! Submit via `/progress add`.",
        )
        .await;
    }
    let meeting_reminder_trigger = config.meeting_time
        - jiff::SignedDuration::from_mins(config.meeting_reminder_lead_minutes.into());
    if is_due(now_time, meeting_reminder_trigger) {
        maybe_fire_meeting_reminder(http, db, &date, config.meeting_reminder_lead_minutes).await;
    }
    if is_due(now_time, config.todo_cutoff_time) {
        maybe_fire_cutoff_alert(http, db, &date, CutoffKind::Todo, rules).await;
    }
    if is_due(now_time, config.progress_cutoff_time) {
        maybe_fire_cutoff_alert(http, db, &date, CutoffKind::Progress, rules).await;
    }
    if is_due(now_time, config.day_summary_time) {
        maybe_fire_day_summary(http, db, &date, config).await;
        maybe_fire_missing_submissions(http, db, &date).await;
        maybe_record_missed(db, &date, rules).await;
    }

    let todo_followup_trigger = config.todo_time
        + jiff::SignedDuration::from_mins(config.todo_followup_delay_minutes.into());
    let update_followup_trigger = config.update_time
        + jiff::SignedDuration::from_mins(config.update_followup_delay_minutes.into());

    if is_due(now_time, todo_followup_trigger) {
        maybe_fire_followups(
            http,
            db,
            &date,
            "todo_followup",
            followups::members_missing_todo,
            "📋 don't forget to submit your `/todo` for today!",
        )
        .await;
    }
    if is_due(now_time, update_followup_trigger) {
        maybe_fire_followups(
            http,
            db,
            &date,
            "update_followup",
            followups::members_missing_update,
            "⏰ don't forget to submit a `/progress add` report for today's todo(s)!",
        )
        .await;
    }

    maybe_sync_thread(http, db, &date).await;
}

/// Creates today's standup thread ahead of the actual todo prompt (see
/// `maybe_fire_todo_reminder` below), so early submissions have somewhere
/// to sync into even before the 9am ping fires. No message is posted here -
/// Discord's own "X started a thread: Standup: <date>" system line is
/// enough; the todo prompt still does the @mention/ping once it fires.
async fn maybe_create_thread(
    http: &Arc<Http>,
    db: &Arc<Mutex<Connection>>,
    channel_id: ChannelId,
    date: &str,
) {
    match already_sent(db, date, "thread_creation") {
        Ok(true) => return,
        Ok(false) => {}
        Err(e) => {
            eprintln!("failed to check thread_creation status: {e}");
            return;
        }
    }

    let thread = match channel_id
        .create_thread(
            http,
            CreateThread::new(format!("Standup: {date}")).kind(ChannelType::PublicThread),
        )
        .await
    {
        Ok(thread) => thread,
        Err(e) => {
            eprintln!("failed to create standup thread: {e}");
            return;
        }
    };

    let conn = db.lock().expect("db mutex poisoned");
    if let Err(e) = reminders::save_thread(&conn, date, &thread.id.to_string()) {
        eprintln!("failed to save standup thread id: {e}");
    }
    if let Err(e) = reminders::mark_sent(&conn, date, "thread_creation") {
        eprintln!("failed to mark thread_creation sent: {e}");
    }
}

/// Pings the team in today's thread with the `/todo add` prompt. The
/// thread itself is created separately by `maybe_create_thread` above (at
/// the earlier, independently configurable `thread_creation_time`) - this
/// only looks one up, skipping with a log line if none exists yet (bot was
/// down at both trigger times, or the channel was only just configured),
/// same as the 3pm/4pm reminders below.
async fn maybe_fire_todo_reminder(
    http: &Arc<Http>,
    db: &Arc<Mutex<Connection>>,
    date: &str,
    config: &Config,
) {
    match already_sent(db, date, "todo_reminder") {
        Ok(true) => return,
        Ok(false) => {}
        Err(e) => {
            eprintln!("failed to check todo_reminder status: {e}");
            return;
        }
    }

    let mentions = all_member_mentions(db);
    let message = standup_message(
        &mentions,
        config.todo_cutoff_time,
        config.progress_cutoff_time,
        config.carryover_lookback_days > 0,
    );
    maybe_fire_simple_reminder(http, db, date, "todo_reminder", &message).await;
}

/// The morning ping: mentions, the standing rules (cut-offs included), then
/// the prompt. Pure so the exact copy is unit-tested. The carry-over rule
/// is left out when carry-over is off (`lookback_days = 0`).
fn standup_message(
    mentions: &str,
    todo_cutoff: Time,
    progress_cutoff: Time,
    carryover: bool,
) -> String {
    let carryover = if carryover {
        "• Unfinished from yesterday? Carry it over with `/todo add carryover:`.\n"
    } else {
        ""
    };
    format!(
        "{mentions}\n📌 **Standup rules**\n\
         • `/todo` and `/progress` are both required every day. Submitting one doesn't cover the other.\n\
         • Every todo needs its own `/progress` report.\n\
         • `/todo` cut-off: {}\n\
         • `/progress` cut-off: {}\n\
         • Anything not submitted by its cut-off is recorded and reflected in your performance review.\n\
         • On leave or sick? Tell your lead before {}.\n\
         {carryover}📋 Time for today's standup! Submit your todo with `/todo add`.",
        todo_cutoff.strftime("%H:%M"),
        progress_cutoff.strftime("%H:%M"),
        todo_cutoff.strftime("%H:%M"),
    )
}

#[derive(Clone, Copy)]
enum CutoffKind {
    Todo,
    Progress,
}

/// Pure - the in-thread alert for a passed cut-off. `None` when nobody is
/// missing. A waived cut-off (bot was offline) posts a notice with no
/// mentions instead, since nothing was recorded against anyone.
fn cutoff_alert_message(
    kind: CutoffKind,
    cutoff: Time,
    missing: &[String],
    waived: bool,
) -> Option<String> {
    if missing.is_empty() {
        return None;
    }
    let at = cutoff.strftime("%H:%M");
    let (name, cmd) = match kind {
        CutoffKind::Todo => ("/todo", "/todo add"),
        CutoffKind::Progress => ("/progress", "/progress add"),
    };
    if waived {
        return Some(format!(
            "⚠️ The bot was offline before the `{name}` cut-off ({at}), so today's `{name}` cut-off is waived. Please still submit with `{cmd}`."
        ));
    }
    let mentions = missing
        .iter()
        .map(|id| format!("<@{id}>"))
        .collect::<Vec<_>>()
        .join(" ");
    let what = match kind {
        CutoffKind::Todo => "no `/todo` submitted before the cut-off",
        CutoffKind::Progress => "you have a todo with no `/progress` report",
    };
    Some(format!(
        "⛔ **{name} cut-off passed ({at}):** {mentions} - {what}. This has been recorded. Submit it now with `{cmd}`."
    ))
}

/// The message to post for `kind`'s cut-off on `date`, or `None`. Each kind
/// reads only its own waiver flag: crossing them would mention people for a
/// window the bot wasn't up for. `None` before the rules apply: nobody was
/// told about a cut-off that day.
fn cutoff_alert_for(
    conn: &Connection,
    rules: &crate::cutoffs::Rules,
    date: &str,
    kind: CutoffKind,
) -> anyhow::Result<Option<String>> {
    if !crate::cutoffs::rules_apply(conn, date)? {
        return Ok(None);
    }
    let day = crate::cutoffs::day_cutoffs(conn, rules, date)?;
    let (cutoff_time, waived, missing) = match kind {
        CutoffKind::Todo => (
            rules.todo_cutoff,
            day.todo_waived,
            followups::members_missing_todo(conn, date, &day.todo_cutoff)?,
        ),
        CutoffKind::Progress => (
            rules.progress_cutoff,
            day.progress_waived,
            followups::members_missing_update(conn, date, &day.progress_cutoff)?,
        ),
    };
    Ok(cutoff_alert_message(kind, cutoff_time, &missing, waived))
}

/// Posts the one-per-day cut-off alert once `kind`'s cut-off has passed.
/// Marked sent even when there's nothing to post, like the day summary's
/// "no submissions" message, so it isn't re-queried every tick.
async fn maybe_fire_cutoff_alert(
    http: &Arc<Http>,
    db: &Arc<Mutex<Connection>>,
    date: &str,
    kind: CutoffKind,
    rules: &crate::cutoffs::Rules,
) {
    let sent_kind = match kind {
        CutoffKind::Todo => "todo_cutoff",
        CutoffKind::Progress => "progress_cutoff",
    };
    match already_sent(db, date, sent_kind) {
        Ok(true) => return,
        Ok(false) => {}
        Err(e) => {
            eprintln!("failed to check {sent_kind} status: {e}");
            return;
        }
    }

    let message = {
        let conn = db.lock().expect("db mutex poisoned");
        cutoff_alert_for(&conn, rules, date, kind)
    };
    let message = match message {
        Ok(m) => m,
        Err(e) => {
            eprintln!("failed to build {sent_kind} alert for {date}: {e}");
            return;
        }
    };
    let Some(message) = message else {
        let conn = db.lock().expect("db mutex poisoned");
        if let Err(e) = reminders::mark_sent(&conn, date, sent_kind) {
            eprintln!("failed to mark {sent_kind} sent: {e}");
        }
        return;
    };
    maybe_fire_simple_reminder(http, db, date, sent_kind, &message).await;
}

/// Space-joined `<@id>` mentions for every roster member, for the reminders
/// that ping the whole team. Empty string on a DB error (logged) so the
/// reminder still goes out, just without the pings.
fn all_member_mentions(db: &Arc<Mutex<Connection>>) -> String {
    let conn = db.lock().expect("db mutex poisoned");
    match members::all_member_ids(&conn) {
        Ok(ids) => ids
            .iter()
            .map(|id| format!("<@{id}>"))
            .collect::<Vec<_>>()
            .join(" "),
        Err(e) => {
            eprintln!("failed to list members for a team ping: {e}");
            String::new()
        }
    }
}

/// The pre-meeting reminder body (without the member mentions prepended).
/// Pure - `lead` is `config.meeting_reminder_lead_minutes`.
fn meeting_reminder_body(lead: u32) -> String {
    let unit = if lead == 1 { "minute" } else { "minutes" };
    format!("🗓️ Daily meeting starts in {lead} {unit}.")
}

/// Fires the pre-meeting reminder into today's thread, pinging every roster
/// member. The daily meeting happens by default; the tech lead cancels it
/// with `/team skip-meeting`, which also marks this reminder sent so it
/// won't fire afterwards.
async fn maybe_fire_meeting_reminder(
    http: &Arc<Http>,
    db: &Arc<Mutex<Connection>>,
    date: &str,
    lead: u32,
) {
    match already_sent(db, date, "meeting_reminder") {
        Ok(true) => return,
        Ok(false) => {}
        Err(e) => {
            eprintln!("failed to check meeting_reminder status: {e}");
            return;
        }
    }
    let mentions = all_member_mentions(db);
    let message = format!("{mentions}\n{}", meeting_reminder_body(lead));
    maybe_fire_simple_reminder(http, db, date, "meeting_reminder", &message).await;
}

/// Posts the full-detail day progress table into today's standup thread as
/// a column-aligned `.md` file attachment - the same per-day table
/// `/recap` renders (one row per todo, plus any ad-hoc updates), for just
/// today. A file sidesteps Discord's 2000-char message cap (and lets the
/// columns actually line up, which chat text can't) rather than chunking
/// the table across several messages. Fires on the clock at
/// `config.day_summary_time` like every other entry in `tick()`, not on
/// whether everyone has actually submitted yet - a still-open todo just
/// shows up as "no report yet" (see `recap::format_day_table_file`).
async fn maybe_fire_day_summary(
    http: &Arc<Http>,
    db: &Arc<Mutex<Connection>>,
    date: &str,
    config: &Config,
) {
    match already_sent(db, date, "day_summary") {
        Ok(true) => return,
        Ok(false) => {}
        Err(e) => {
            eprintln!("failed to check day_summary status: {e}");
            return;
        }
    }

    let thread_id = {
        let conn = db.lock().expect("db mutex poisoned");
        reminders::thread_for(&conn, date)
    };
    let thread_id = match thread_id {
        Ok(Some(id)) => id,
        Ok(None) => {
            eprintln!("no standup thread yet for {date}, skipping day_summary");
            return;
        }
        Err(e) => {
            eprintln!("failed to look up standup thread for day_summary: {e}");
            return;
        }
    };
    let Ok(raw_id) = thread_id.parse::<u64>() else {
        eprintln!("invalid stored thread_id {thread_id:?} for {date}");
        return;
    };
    let channel_id = ChannelId::new(raw_id);

    // With [github] configured the summary gains the GitHub headline and
    // sections (github::report::day_summary); without it, it's exactly the
    // pre-GitHub table.
    // A failing GitHub report falls back to that plain table rather than
    // costing the team the whole summary (and failing again every tick).
    let built = {
        let conn = db.lock().expect("db mutex poisoned");
        recap::today_recap(&conn, date).map(|day| {
            let github = config.github.as_ref().map(|_| {
                crate::github::report::day_summary(&conn, date, &config.timezone, day.as_ref())
            });
            match github {
                Some(Ok((headline, file))) => github_day_summary_content(date, headline, file),
                Some(Err(e)) => {
                    eprintln!(
                        "failed to build the GitHub day_summary for {date}, posting the plain one: {e:#}"
                    );
                    day_summary_content(date, day.as_ref())
                }
                None => day_summary_content(date, day.as_ref()),
            }
        })
    };
    let (content, file) = match built {
        Ok(built) => built,
        Err(e) => {
            eprintln!("failed to build day_summary for {date}: {e:#}");
            return;
        }
    };
    let mut msg = CreateMessage::new().content(content);
    if let Some(table) = file {
        msg = msg.add_file(CreateAttachment::bytes(
            table.into_bytes(),
            format!("day-summary-{date}.md"),
        ));
    }

    if let Err(e) = channel_id.send_message(http, msg).await {
        if super::is_unknown_channel_error(&e) {
            // The thread was deleted - marking sent anyway stops this from
            // retrying (and failing identically) every tick for the rest
            // of the day.
            eprintln!(
                "standup thread for {date} no longer exists (deleted?) - giving up on day_summary for today: {e}"
            );
            let conn = db.lock().expect("db mutex poisoned");
            if let Err(e) = reminders::mark_sent(&conn, date, "day_summary") {
                eprintln!("failed to mark day_summary sent: {e}");
            }
        } else {
            eprintln!("failed to post day_summary for {date}: {e}");
        }
        return;
    }

    let conn = db.lock().expect("db mutex poisoned");
    if let Err(e) = reminders::mark_sent(&conn, date, "day_summary") {
        eprintln!("failed to mark day_summary sent: {e}");
    }
}

/// Posts a separate "no submissions today" message - @mentions every
/// member with neither a todo nor a progress update for `date` at all
/// (`followups::members_with_no_activity`). Same trigger as
/// `maybe_fire_day_summary` (fires at `day_summary_time`) but its own
/// message and its own `reminders_sent` marker, so a failure in one never
/// blocks the other. Silently skipped (but still tracked, so it isn't
/// re-checked every tick) when nobody qualifies.
async fn maybe_fire_missing_submissions(http: &Arc<Http>, db: &Arc<Mutex<Connection>>, date: &str) {
    match already_sent(db, date, "day_summary_missing") {
        Ok(true) => return,
        Ok(false) => {}
        Err(e) => {
            eprintln!("failed to check day_summary_missing status: {e}");
            return;
        }
    }

    let missing = {
        let conn = db.lock().expect("db mutex poisoned");
        followups::members_with_no_activity(&conn, date)
    };
    let missing = match missing {
        Ok(ids) => ids,
        Err(e) => {
            eprintln!("failed to list members with no activity for {date}: {e}");
            return;
        }
    };

    let Some(message) = missing_submissions_message(&missing) else {
        let conn = db.lock().expect("db mutex poisoned");
        if let Err(e) = reminders::mark_sent(&conn, date, "day_summary_missing") {
            eprintln!("failed to mark day_summary_missing sent: {e}");
        }
        return;
    };

    maybe_fire_simple_reminder(http, db, date, "day_summary_missing", &message).await;
}

/// Records `date`'s miss snapshot into `missed_submissions`
/// (`followups::record_missed`) so `/team performance` can report on it later.
/// Independent of - and gated separately from - the two posts above: a
/// deleted standup thread (which stops both messages from ever sending)
/// must never stop this from being recorded, since the record itself
/// doesn't depend on the thread existing at all.
async fn maybe_record_missed(
    db: &Arc<Mutex<Connection>>,
    date: &str,
    rules: &crate::cutoffs::Rules,
) {
    match already_sent(db, date, "missed_recorded") {
        Ok(true) => return,
        Ok(false) => {}
        Err(e) => {
            eprintln!("failed to check missed_recorded status: {e}");
            return;
        }
    }

    // record_missed writes the missed_recorded marker itself, atomically.
    let conn = db.lock().expect("db mutex poisoned");
    let recorded = crate::cutoffs::day_cutoffs(&conn, rules, date)
        .and_then(|day| followups::record_missed(&conn, date, &day));
    if let Err(e) = recorded {
        eprintln!("failed to record missed submissions for {date}: {e}");
    }
}

/// Pure - builds the day-summary message content and, when there's any
/// activity to show, the column-aligned `.md` file content for `date`
/// (`recap::format_day_table_file`), given the already-fetched recap row
/// for that day (`None` when there's no activity yet - no file needed, the
/// message says so directly). Split out from `maybe_fire_day_summary` so
/// the formatting is unit-testable without a live Discord connection - same
/// split as `format_sync_message` above.
fn day_summary_content(date: &str, day: Option<&recap::DayRecap>) -> (String, Option<String>) {
    match day {
        Some(day) => (
            format!("📊 **Day progress — {date}**"),
            Some(recap::format_day_table_file(day)),
        ),
        None => (
            format!("📊 **Day progress — {date}**\nNo activity today."),
            None,
        ),
    }
}

/// Pure - `day_summary_content` for the GitHub-era summary: the same header,
/// plus the team's GitHub headline line when there is one, plus the
/// attachment `github::report::day_summary` built (standup table with SOW
/// and GitHub columns, then the GitHub sections) when there's anything to
/// show.
fn github_day_summary_content(
    date: &str,
    headline: Option<String>,
    file: Option<String>,
) -> (String, Option<String>) {
    let mut content = format!("📊 **Day progress — {date}**");
    // GitHub work the headline counts but no section lists (a sub-issue
    // credited to its assignee) isn't "no activity".
    let no_file_note = if headline.is_some() {
        "\nNo `/todo` or `/progress` submissions today."
    } else {
        "\nNo activity today."
    };
    if let Some(headline) = headline {
        content.push('\n');
        content.push_str(&headline);
    }
    if file.is_none() {
        content.push_str(no_file_note);
    }
    (content, file)
}

/// Pure - builds the "no submissions today" message @mentioning every
/// member in `missing` (submitted neither a todo nor a progress update
/// today at all - see `followups::members_with_no_activity`). Deliberately
/// firmer than the other reminders in this file - this is the daily
/// ritual's actual compliance nag, not a friendly heads-up. `None` when
/// `missing` is empty, so the caller posts nothing rather than an empty
/// callout.
fn missing_submissions_message(missing: &[String]) -> Option<String> {
    if missing.is_empty() {
        return None;
    }
    let mentions = missing
        .iter()
        .map(|id| format!("<@{id}>"))
        .collect::<Vec<_>>()
        .join(" ");
    Some(format!(
        "🚫 **No submissions today:** {mentions} - you have not submitted a `/todo` or `/progress` update. This is required daily. Submit now."
    ))
}

async fn maybe_fire_simple_reminder(
    http: &Arc<Http>,
    db: &Arc<Mutex<Connection>>,
    date: &str,
    kind: &str,
    message: &str,
) {
    match already_sent(db, date, kind) {
        Ok(true) => return,
        Ok(false) => {}
        Err(e) => {
            eprintln!("failed to check {kind} status: {e}");
            return;
        }
    }

    let thread_id = {
        let conn = db.lock().expect("db mutex poisoned");
        reminders::thread_for(&conn, date)
    };
    let thread_id = match thread_id {
        Ok(Some(id)) => id,
        Ok(None) => {
            // Today's thread hasn't been created yet (bot was down, or the
            // standup channel was only just configured) - skip rather
            // than inventing a late thread.
            eprintln!("no standup thread yet for {date}, skipping {kind}");
            return;
        }
        Err(e) => {
            eprintln!("failed to look up standup thread for {kind}: {e}");
            return;
        }
    };

    let Ok(raw_id) = thread_id.parse::<u64>() else {
        eprintln!("invalid stored thread_id {thread_id:?} for {date}");
        return;
    };

    if let Err(e) = ChannelId::new(raw_id)
        .send_message(http, CreateMessage::new().content(message))
        .await
    {
        if super::is_unknown_channel_error(&e) {
            // The thread was deleted - marking sent anyway stops this from
            // retrying (and failing identically) every tick for the rest
            // of the day.
            eprintln!(
                "standup thread for {date} no longer exists (deleted?) - giving up on {kind} for today: {e}"
            );
            let conn = db.lock().expect("db mutex poisoned");
            if let Err(e) = reminders::mark_sent(&conn, date, kind) {
                eprintln!("failed to mark {kind} sent: {e}");
            }
        } else {
            eprintln!("failed to post {kind}: {e}");
        }
        return;
    }

    let conn = db.lock().expect("db mutex poisoned");
    if let Err(e) = reminders::mark_sent(&conn, date, kind) {
        eprintln!("failed to mark {kind} sent: {e}");
    }
}

fn already_sent(db: &Arc<Mutex<Connection>>, date: &str, kind: &str) -> anyhow::Result<bool> {
    let conn = db.lock().expect("db mutex poisoned");
    reminders::already_sent(&conn, date, kind)
}

/// Posts every `/todo`/`/progress` submission since the last tick into
/// today's thread, so the team actually sees each other's activity (the
/// bot's replies to those commands are otherwise ephemeral - private to the
/// submitter). Runs every tick unconditionally; a no-op when there's no
/// thread yet or nothing new to post.
async fn maybe_sync_thread(http: &Arc<Http>, db: &Arc<Mutex<Connection>>, date: &str) {
    let thread_id = {
        let conn = db.lock().expect("db mutex poisoned");
        reminders::thread_for(&conn, date)
    };
    let thread_id = match thread_id {
        Ok(Some(id)) => id,
        Ok(None) => return,
        Err(e) => {
            eprintln!("failed to look up standup thread for sync: {e}");
            return;
        }
    };
    let Ok(raw_id) = thread_id.parse::<u64>() else {
        eprintln!("invalid stored thread_id {thread_id:?} for {date}");
        return;
    };
    let channel_id = ChannelId::new(raw_id);

    let cursor = {
        let conn = db.lock().expect("db mutex poisoned");
        reminders::sync_cursor(&conn, date)
    };
    let cursor = match cursor {
        Ok(c) => c,
        Err(e) => {
            eprintln!("failed to read sync cursor for {date}: {e}");
            return;
        }
    };

    let new_entries = {
        let conn = db.lock().expect("db mutex poisoned");
        entries::entries_since(&conn, date, cursor)
    };
    let new_entries = match new_entries {
        Ok(rows) if rows.is_empty() => return,
        Ok(rows) => rows,
        Err(e) => {
            eprintln!("failed to list new entries to sync for {date}: {e}");
            return;
        }
    };

    // Best-effort, at-most-once, same stance as the reminders above: every
    // entry gets exactly one send attempt, then the cursor moves past it
    // regardless of outcome - a transient failure (or a deleted thread)
    // just drops that one entry from the thread rather than retrying it
    // forever.
    let mut synced_through = cursor;
    for entry in &new_entries {
        let content = format_sync_message(entry);
        // No pings at all: task/notes/progress are free text a member typed,
        // so a `<@id>`/`<@&role>`/`@everyone` in them must render inert.
        let msg = CreateMessage::new()
            .content(content)
            .allowed_mentions(CreateAllowedMentions::new());
        if let Err(e) = channel_id.send_message(http, msg).await {
            if super::is_unknown_channel_error(&e) {
                eprintln!(
                    "standup thread for {date} no longer exists (deleted?) - skipping sync for entry {}: {e}",
                    entry.id
                );
            } else {
                eprintln!("failed to sync entry {} to thread: {e}", entry.id);
            }
        }
        synced_through = entry.id;
    }

    if synced_through > cursor {
        let conn = db.lock().expect("db mutex poisoned");
        if let Err(e) = reminders::advance_sync_cursor(&conn, date, synced_through) {
            eprintln!("failed to advance sync cursor for {date}: {e}");
        }
    }
}

/// Pure, unit-testable without any serenity types - same style as
/// `is_due`/`is_weekend` above.
fn format_sync_message(entry: &entries::SyncEntry) -> String {
    match entry.entry_type.as_str() {
        "todo" => {
            let mut message = format!(
                "📋 <@{}> added a todo: **{}**",
                entry.discord_user_id, entry.task
            );
            if let Some(sow_ref) = &entry.sow_ref {
                message.push_str(&format!(" [{sow_ref}]"));
            }
            if let Some(notes) = non_empty(&entry.notes) {
                message.push_str(&quote_block(&format!("_{notes}_")));
            }
            message
        }
        _ => {
            // Same glyphs as `/progress list` and `/team report`
            // (status.rs / progress.rs) so a status reads identically
            // wherever it's shown.
            let (emoji, label) = match entry.status.as_deref() {
                Some("done") => ("✅", "Done"),
                Some("blocked") => ("⛔", "Blocked"),
                _ => ("⏳", "In Progress"),
            };
            let mut message = format!(
                "{emoji} <@{}> progress on **{}**: {label}",
                entry.discord_user_id, entry.task
            );
            if let Some(progress) = non_empty(&entry.progress) {
                message.push_str(&quote_block(progress));
            }
            if let Some(blocker) = non_empty(&entry.blocker) {
                message.push_str(&quote_block(&format!("blocked on: {blocker}")));
            }
            message
        }
    }
}

/// The trimmed inner text of an optional field, or `None` when it is
/// absent or whitespace-only.
fn non_empty(field: &Option<String>) -> Option<&str> {
    field.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// Renders `text` as a Discord blockquote appended below the current line:
/// a leading newline, then every line of `text` prefixed with `> `.
fn quote_block(text: &str) -> String {
    format!("\n> {}", text.replace('\n', "\n> "))
}

/// Nags each member `query` returns as missing something for `date`, one
/// in-thread `@mention` per person, skipping anyone already nagged today
/// (per the doc's "at most once" framing - a restart mid-way through
/// nagging several people won't re-nag the ones already done). Asks
/// "anything yet?" (`NO_CUTOFF`), not "anything on time?", so a nag that
/// fires after the cut-off doesn't tell a late submitter to submit again.
async fn maybe_fire_followups(
    http: &Arc<Http>,
    db: &Arc<Mutex<Connection>>,
    date: &str,
    kind: &str,
    query: fn(&Connection, &str, &str) -> anyhow::Result<Vec<String>>,
    message: &str,
) {
    let missing = {
        let conn = db.lock().expect("db mutex poisoned");
        query(&conn, date, crate::cutoffs::NO_CUTOFF)
    };
    let missing = match missing {
        Ok(ids) if ids.is_empty() => return,
        Ok(ids) => ids,
        Err(e) => {
            eprintln!("failed to list members missing {kind}: {e}");
            return;
        }
    };

    let thread_id = {
        let conn = db.lock().expect("db mutex poisoned");
        reminders::thread_for(&conn, date)
    };
    let thread_id = match thread_id {
        Ok(Some(id)) => id,
        Ok(None) => {
            eprintln!("no standup thread yet for {date}, skipping {kind}");
            return;
        }
        Err(e) => {
            eprintln!("failed to look up standup thread for {kind}: {e}");
            return;
        }
    };
    let Ok(raw_id) = thread_id.parse::<u64>() else {
        eprintln!("invalid stored thread_id {thread_id:?} for {date}");
        return;
    };
    let channel_id = ChannelId::new(raw_id);

    // Set once the thread is found gone - every remaining member this tick
    // is then marked sent without another doomed send, instead of each one
    // failing identically against the same deleted thread.
    let mut thread_gone = false;

    for discord_user_id in missing {
        let already = {
            let conn = db.lock().expect("db mutex poisoned");
            followups::already_sent(&conn, date, &discord_user_id, kind)
        };
        match already {
            Ok(true) => continue,
            Ok(false) => {}
            Err(e) => {
                eprintln!("failed to check {kind} status for {discord_user_id}: {e}");
                continue;
            }
        }

        if !thread_gone {
            let content = format!("<@{discord_user_id}> {message}");
            if let Err(e) = channel_id
                .send_message(http, CreateMessage::new().content(content))
                .await
            {
                if super::is_unknown_channel_error(&e) {
                    eprintln!(
                        "standup thread for {date} no longer exists (deleted?) - giving up on {kind} for the rest of today: {e}"
                    );
                    thread_gone = true;
                } else {
                    eprintln!("failed to post {kind} to {discord_user_id}: {e}");
                    continue;
                }
            }
        }

        // Reached with a successful send, or after just detecting the
        // thread is gone (marking here, not retrying, stops the
        // per-person per-tick retry loop for the rest of today).
        let conn = db.lock().expect("db mutex poisoned");
        if let Err(e) = followups::mark_sent(&conn, date, &discord_user_id, kind) {
            eprintln!("failed to mark {kind} sent for {discord_user_id}: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_due_before_trigger_time_is_false() {
        let trigger = jiff::civil::time(9, 0, 0, 0);
        let now = jiff::civil::time(8, 59, 59, 0);
        assert!(!is_due(now, trigger));
    }

    #[test]
    fn is_due_at_or_after_trigger_time_is_true() {
        let trigger = jiff::civil::time(9, 0, 0, 0);
        assert!(is_due(trigger, trigger));
        assert!(is_due(jiff::civil::time(9, 0, 1, 0), trigger));
        assert!(is_due(jiff::civil::time(15, 0, 0, 0), trigger));
    }

    #[test]
    fn is_weekend_is_true_only_for_saturday_and_sunday() {
        assert!(is_weekend(Weekday::Saturday));
        assert!(is_weekend(Weekday::Sunday));
        assert!(!is_weekend(Weekday::Monday));
        assert!(!is_weekend(Weekday::Tuesday));
        assert!(!is_weekend(Weekday::Wednesday));
        assert!(!is_weekend(Weekday::Thursday));
        assert!(!is_weekend(Weekday::Friday));
    }

    #[test]
    fn meeting_reminder_body_uses_the_configured_lead_and_pluralizes() {
        assert_eq!(
            meeting_reminder_body(5),
            "🗓️ Daily meeting starts in 5 minutes."
        );
        assert_eq!(
            meeting_reminder_body(1),
            "🗓️ Daily meeting starts in 1 minute."
        );
    }

    #[test]
    fn meeting_reminder_trigger_is_lead_minutes_before_the_meeting() {
        let meeting = jiff::civil::time(16, 0, 0, 0);
        let trigger = meeting - jiff::SignedDuration::from_mins(5);
        assert_eq!(trigger, jiff::civil::time(15, 55, 0, 0));
        assert!(!is_due(jiff::civil::time(15, 54, 0, 0), trigger));
        assert!(is_due(jiff::civil::time(15, 55, 0, 0), trigger));
    }

    #[test]
    fn day_summary_content_reports_no_activity_and_no_file_when_theres_nothing_yet() {
        let (content, file) = day_summary_content("2026-09-19", None);
        assert_eq!(
            content,
            "📊 **Day progress — 2026-09-19**\nNo activity today."
        );
        assert_eq!(file, None);
    }

    #[test]
    fn github_day_summary_content_adds_the_headline_line() {
        let (content, file) = github_day_summary_content(
            "2026-10-15",
            Some("GitHub: 3 PRs merged · 4 reviews".into()),
            Some("# 2026-10-15".into()),
        );
        assert_eq!(
            content,
            "📊 **Day progress — 2026-10-15**\nGitHub: 3 PRs merged · 4 reviews"
        );
        assert_eq!(file.as_deref(), Some("# 2026-10-15"));
    }

    #[test]
    fn github_day_summary_content_with_a_headline_but_no_file_isnt_no_activity() {
        let (content, file) = github_day_summary_content(
            "2026-10-15",
            Some("GitHub: 1 sub-issue closed".into()),
            None,
        );
        assert_eq!(
            content,
            "📊 **Day progress — 2026-10-15**\nGitHub: 1 sub-issue closed\nNo `/todo` or `/progress` submissions today."
        );
        assert_eq!(file, None);
    }

    #[test]
    fn github_day_summary_content_with_no_activity_at_all() {
        let (content, file) = github_day_summary_content("2026-10-15", None, None);
        assert_eq!(
            content,
            "📊 **Day progress — 2026-10-15**\nNo activity today."
        );
        assert_eq!(file, None);
    }

    #[test]
    fn day_summary_content_attaches_the_aligned_day_table_when_theres_activity() {
        let day = recap::DayRecap {
            date: "2026-09-19".to_string(),
            rows: vec![recap::RecapRow {
                member: "Alice".to_string(),
                task: "Ship it".to_string(),
                status: Some("done".to_string()),
                progress: Some("shipped".to_string()),
                blocker: None,
                ..Default::default()
            }],
        };
        let (content, file) = day_summary_content("2026-09-19", Some(&day));
        assert_eq!(content, "📊 **Day progress — 2026-09-19**");
        let file = file.expect("activity today should attach a file");
        assert_eq!(file, recap::format_day_table_file(&day));
        assert!(file.contains("Alice"));
        assert!(file.contains("Ship it"));
    }

    #[test]
    fn missing_submissions_message_is_none_when_nobody_is_missing() {
        assert_eq!(missing_submissions_message(&[]), None);
    }

    #[test]
    fn missing_submissions_message_mentions_every_missing_member() {
        let missing = vec!["111".to_string(), "222".to_string()];
        assert_eq!(
            missing_submissions_message(&missing),
            Some(
                "🚫 **No submissions today:** <@111> <@222> - you have not submitted a `/todo` or `/progress` update. This is required daily. Submit now."
                    .to_string()
            )
        );
    }

    fn sync_entry(
        entry_type: &str,
        task: &str,
        notes: Option<&str>,
        status: Option<&str>,
        blocker: Option<&str>,
    ) -> entries::SyncEntry {
        sync_entry_with_sow_ref(entry_type, task, notes, status, blocker, None)
    }

    fn sync_entry_with_sow_ref(
        entry_type: &str,
        task: &str,
        notes: Option<&str>,
        status: Option<&str>,
        blocker: Option<&str>,
        sow_ref: Option<&str>,
    ) -> entries::SyncEntry {
        entries::SyncEntry {
            id: 1,
            discord_user_id: "42".to_string(),
            entry_type: entry_type.to_string(),
            task: task.to_string(),
            notes: notes.map(str::to_string),
            status: status.map(str::to_string),
            progress: None,
            blocker: blocker.map(str::to_string),
            sow_ref: sow_ref.map(str::to_string),
        }
    }

    /// An `'update'` `SyncEntry` carrying a `/progress` writeup - the case
    /// the sync-message progress line depends on.
    fn sync_update(
        task: &str,
        status: &str,
        progress: &str,
        blocker: Option<&str>,
    ) -> entries::SyncEntry {
        entries::SyncEntry {
            progress: Some(progress.to_string()),
            ..sync_entry_with_sow_ref("update", task, None, Some(status), blocker, None)
        }
    }

    #[test]
    fn format_sync_message_for_todo_without_notes() {
        let entry = sync_entry("todo", "Write tests", None, None, None);
        assert_eq!(
            format_sync_message(&entry),
            "📋 <@42> added a todo: **Write tests**"
        );
    }

    #[test]
    fn format_sync_message_for_todo_with_notes() {
        let entry = sync_entry("todo", "Write tests", Some("keep it simple"), None, None);
        assert_eq!(
            format_sync_message(&entry),
            "📋 <@42> added a todo: **Write tests**\n> _keep it simple_"
        );
    }

    #[test]
    fn format_sync_message_for_todo_with_sow_ref() {
        let entry = sync_entry_with_sow_ref("todo", "Write tests", None, None, None, Some("M1D2"));
        assert_eq!(
            format_sync_message(&entry),
            "📋 <@42> added a todo: **Write tests** [M1D2]"
        );
    }

    #[test]
    fn format_sync_message_for_todo_with_notes_and_sow_ref() {
        let entry = sync_entry_with_sow_ref(
            "todo",
            "Write tests",
            Some("keep it simple"),
            None,
            None,
            Some("M1D2"),
        );
        assert_eq!(
            format_sync_message(&entry),
            "📋 <@42> added a todo: **Write tests** [M1D2]\n> _keep it simple_"
        );
    }

    #[test]
    fn format_sync_message_for_progress_ignores_sow_ref() {
        let entry = sync_entry_with_sow_ref(
            "update",
            "Write tests",
            None,
            Some("done"),
            None,
            Some("M1"),
        );
        assert_eq!(
            format_sync_message(&entry),
            "✅ <@42> progress on **Write tests**: Done"
        );
    }

    #[test]
    fn format_sync_message_for_progress_done() {
        let entry = sync_entry("update", "Write tests", None, Some("done"), None);
        assert_eq!(
            format_sync_message(&entry),
            "✅ <@42> progress on **Write tests**: Done"
        );
    }

    #[test]
    fn format_sync_message_for_progress_in_progress() {
        let entry = sync_entry("update", "Ship release", None, Some("in_progress"), None);
        assert_eq!(
            format_sync_message(&entry),
            "⏳ <@42> progress on **Ship release**: In Progress"
        );
    }

    #[test]
    fn format_sync_message_progress_includes_the_writeup() {
        let entry = sync_update(
            "Ship release",
            "in_progress",
            "cut the RC, smoke tests green",
            None,
        );
        assert_eq!(
            format_sync_message(&entry),
            "⏳ <@42> progress on **Ship release**: In Progress\n> cut the RC, smoke tests green"
        );
    }

    #[test]
    fn format_sync_message_blocked_shows_writeup_then_blocker() {
        let entry = sync_update(
            "Fix bug",
            "blocked",
            "traced it to the cache",
            Some("waiting on ops"),
        );
        assert_eq!(
            format_sync_message(&entry),
            "⛔ <@42> progress on **Fix bug**: Blocked\n> traced it to the cache\n> blocked on: waiting on ops"
        );
    }

    #[test]
    fn format_sync_message_multiline_writeup_is_fully_quoted() {
        let entry = sync_update("Refactor", "done", "line one\nline two", None);
        assert_eq!(
            format_sync_message(&entry),
            "✅ <@42> progress on **Refactor**: Done\n> line one\n> line two"
        );
    }

    #[test]
    fn format_sync_message_blank_writeup_adds_no_quote_line() {
        let entry = sync_update("Refactor", "done", "   ", None);
        assert_eq!(
            format_sync_message(&entry),
            "✅ <@42> progress on **Refactor**: Done"
        );
    }

    #[test]
    fn format_sync_message_for_progress_blocked_with_blocker() {
        let entry = sync_entry(
            "update",
            "Fix bug",
            None,
            Some("blocked"),
            Some("waiting on ops"),
        );
        assert_eq!(
            format_sync_message(&entry),
            "⛔ <@42> progress on **Fix bug**: Blocked\n> blocked on: waiting on ops"
        );
    }

    #[test]
    fn format_sync_message_for_progress_blocked_without_blocker() {
        let entry = sync_entry("update", "Fix bug", None, Some("blocked"), None);
        assert_eq!(
            format_sync_message(&entry),
            "⛔ <@42> progress on **Fix bug**: Blocked"
        );
    }

    #[test]
    fn standup_message_leads_with_the_rules() {
        assert_eq!(
            standup_message(
                "<@1> <@2>",
                jiff::civil::time(11, 0, 0, 0),
                jiff::civil::time(15, 50, 0, 0),
                true
            ),
            "<@1> <@2>\n📌 **Standup rules**\n\
             • `/todo` and `/progress` are both required every day. Submitting one doesn't cover the other.\n\
             • Every todo needs its own `/progress` report.\n\
             • `/todo` cut-off: 11:00\n\
             • `/progress` cut-off: 15:50\n\
             • Anything not submitted by its cut-off is recorded and reflected in your performance review.\n\
             • On leave or sick? Tell your lead before 11:00.\n\
             • Unfinished from yesterday? Carry it over with `/todo add carryover:`.\n\
             📋 Time for today's standup! Submit your todo with `/todo add`."
        );
    }

    #[test]
    fn cutoff_alerts_mention_the_missing() {
        let t = jiff::civil::time(11, 0, 0, 0);
        assert_eq!(
            cutoff_alert_message(CutoffKind::Todo, t, &["1".into(), "2".into()], false).unwrap(),
            "⛔ **/todo cut-off passed (11:00):** <@1> <@2> - no `/todo` submitted before the cut-off. This has been recorded. Submit it now with `/todo add`."
        );
        let p = jiff::civil::time(15, 50, 0, 0);
        assert_eq!(
            cutoff_alert_message(CutoffKind::Progress, p, &["3".into()], false).unwrap(),
            "⛔ **/progress cut-off passed (15:50):** <@3> - you have a todo with no `/progress` report. This has been recorded. Submit it now with `/progress add`."
        );
        assert_eq!(cutoff_alert_message(CutoffKind::Todo, t, &[], false), None);
    }

    #[test]
    fn a_waived_cutoff_posts_a_notice_without_mentions() {
        assert_eq!(
            cutoff_alert_message(
                CutoffKind::Progress,
                jiff::civil::time(15, 50, 0, 0),
                &["1".into()],
                true
            )
            .unwrap(),
            "⚠️ The bot was offline before the `/progress` cut-off (15:50), so today's `/progress` cut-off is waived. Please still submit with `/progress add`."
        );
        assert_eq!(
            cutoff_alert_message(
                CutoffKind::Todo,
                jiff::civil::time(11, 0, 0, 0),
                &["1".into()],
                true
            )
            .unwrap(),
            "⚠️ The bot was offline before the `/todo` cut-off (11:00), so today's `/todo` cut-off is waived. Please still submit with `/todo add`."
        );
        assert_eq!(
            cutoff_alert_message(CutoffKind::Todo, jiff::civil::time(11, 0, 0, 0), &[], true),
            None
        );
    }

    #[test]
    fn standup_message_uses_the_configured_todo_cutoff_for_the_leave_rule() {
        let m = standup_message(
            "<@1>",
            jiff::civil::time(10, 30, 0, 0),
            jiff::civil::time(15, 50, 0, 0),
            true,
        );
        assert!(m.contains("• `/todo` cut-off: 10:30\n"), "{m}");
        assert!(m.contains("Tell your lead before 10:30."), "{m}");
        assert!(!m.contains("11:00"), "{m}");
    }

    #[test]
    fn standup_message_drops_the_carryover_rule_when_carryover_is_off() {
        let t = jiff::civil::time(11, 0, 0, 0);
        let m = standup_message("<@1>", t, jiff::civil::time(15, 50, 0, 0), false);
        assert!(!m.contains("carryover"), "{m}");
        assert!(
            m.contains("Tell your lead before 11:00.\n📋 Time for today's standup!"),
            "{m}"
        );
    }

    const D: &str = "2026-09-29";

    /// UTC rules (09:00/11:00/15:00/15:50) in force from `rules_since`, one
    /// uptime span `from`..`to` on D. Member 1 has an early todo and no
    /// report; member 2 has nothing.
    fn alert_db(from: &str, to: &str, rules_since: &str) -> (Connection, crate::cutoffs::Rules) {
        use jiff::civil::time;
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.keep().join("d.sqlite3")).unwrap();
        for id in ["1", "2"] {
            conn.execute(
                "INSERT INTO members (discord_user_id, name, role, is_lead) VALUES (?1, 'n', 'senior', 0)",
                [id],
            )
            .unwrap();
        }
        let todo = entries::insert_todo(&conn, "1", D, "t", None, None).unwrap();
        conn.execute(
            "UPDATE entries SET created_at = ?1 WHERE id = ?2",
            rusqlite::params![format!("{D}T08:00:00Z"), todo],
        )
        .unwrap();
        let id =
            crate::cutoffs::start_span(&conn, format!("{D}T{from}:00Z").parse().unwrap()).unwrap();
        crate::cutoffs::touch_span(&conn, id, format!("{D}T{to}:00Z").parse().unwrap()).unwrap();
        crate::cutoffs::ensure_rules_since(&conn, rules_since).unwrap();
        let rules = crate::cutoffs::Rules {
            tz: jiff::tz::TimeZone::UTC,
            todo_time: time(9, 0, 0, 0),
            todo_cutoff: time(11, 0, 0, 0),
            update_time: time(15, 0, 0, 0),
            progress_cutoff: time(15, 50, 0, 0),
            tolerance: jiff::SignedDuration::from_secs(120),
        };
        (conn, rules)
    }

    #[test]
    fn alerts_waive_only_the_window_the_bot_missed_progress_covered() {
        let (conn, rules) = alert_db("14:00", "16:00", "2000-01-03");
        let todo = cutoff_alert_for(&conn, &rules, D, CutoffKind::Todo)
            .unwrap()
            .unwrap();
        assert!(todo.starts_with("⚠️") && !todo.contains("<@"), "{todo}");
        let prog = cutoff_alert_for(&conn, &rules, D, CutoffKind::Progress)
            .unwrap()
            .unwrap();
        assert!(prog.starts_with("⛔") && prog.contains("<@1>"), "{prog}");
    }

    #[test]
    fn alerts_waive_only_the_window_the_bot_missed_todo_covered() {
        let (conn, rules) = alert_db("08:00", "12:00", "2000-01-03");
        let todo = cutoff_alert_for(&conn, &rules, D, CutoffKind::Todo)
            .unwrap()
            .unwrap();
        assert!(
            todo.starts_with("⛔") && todo.contains("<@2>") && !todo.contains("<@1>"),
            "{todo}"
        );
        let prog = cutoff_alert_for(&conn, &rules, D, CutoffKind::Progress)
            .unwrap()
            .unwrap();
        assert!(prog.starts_with("⚠️") && !prog.contains("<@"), "{prog}");
    }

    #[test]
    fn no_cutoff_alert_before_the_rules_took_effect() {
        // Fully covered day, member 2 has no todo - but the rules start tomorrow.
        let (conn, rules) = alert_db("08:00", "17:00", "2026-09-30");
        for kind in [CutoffKind::Todo, CutoffKind::Progress] {
            assert_eq!(cutoff_alert_for(&conn, &rules, D, kind).unwrap(), None);
        }
    }

    #[test]
    fn the_ritual_stops_on_weekends_and_holidays() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.keep().join("d.sqlite3")).unwrap();
        crate::holidays::add(&conn, "Christmas", "2026-12-25", None)
            .unwrap()
            .unwrap();
        let runs = |date, day, weekends| ritual_runs(&conn, date, day, weekends).unwrap();
        assert!(runs("2026-12-24", Weekday::Thursday, false));
        assert!(!runs("2026-12-25", Weekday::Friday, false));
        assert!(!runs("2026-12-25", Weekday::Friday, true));
        assert!(!runs("2026-12-26", Weekday::Saturday, false));
        assert!(runs("2026-12-26", Weekday::Saturday, true));
    }
}
