use std::sync::{Arc, Mutex};

use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use rusqlite::Connection;
use serenity::all::{
    AutocompleteChoice, ChannelId, CommandDataOption, CommandDataOptionValue, CommandInteraction,
    CommandInteraction as AutocompleteInteraction, CommandOptionType, Context as SerenityContext,
    CreateAttachment, CreateAutocompleteResponse, CreateCommand, CreateCommandOption,
    CreateInteractionResponse, CreateInteractionResponseFollowup, CreateInteractionResponseMessage,
    CreateMessage, Http, Permissions,
};

use crate::cutoffs::{self, Rules};
use crate::holidays::{self, Holiday};
use crate::leave::{self, LeaveDay, Reason};
use crate::{entries, followups, members, performance, recap, reminders, status};

use super::get_option_string;
use super::recap::{attachment_name, range_label};

pub fn command() -> CreateCommand {
    CreateCommand::new("team")
        .description(
            "Tech-lead tools: status, report, reminders, leave, holidays, GitHub, performance",
        )
        .default_member_permissions(Permissions::MANAGE_GUILD)
        .add_option(CreateCommandOption::new(
            CommandOptionType::SubCommand,
            "status",
            "One-line-per-member update summary for today",
        ))
        .add_option(CreateCommandOption::new(
            CommandOptionType::SubCommand,
            "report",
            "Full detail: everyone's todos and progress for today",
        ))
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::SubCommand,
                "remind",
                "Remind a team member to submit a todo or progress update",
            )
            .add_sub_option(
                CreateCommandOption::new(CommandOptionType::String, "member", "Who to remind")
                    .required(true)
                    .set_autocomplete(true),
            )
            .add_sub_option(
                CreateCommandOption::new(
                    CommandOptionType::String,
                    "kind",
                    "What to remind them about",
                )
                .required(true)
                .add_string_choice("Submit a todo", "todo")
                .add_string_choice("Post a progress update", "progress"),
            ),
        )
        .add_option(CreateCommandOption::new(
            CommandOptionType::SubCommand,
            "skip-meeting",
            "Cancel today's meeting and tell the team you're all caught up",
        ))
        .add_option(leave_group())
        .add_option(holiday_group())
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::SubCommand,
                "performance",
                "Per-member review: standup discipline and output for a period",
            )
            .add_sub_option(date_option(
                "start",
                "Start date YYYY-MM-DD (default: this month)",
            ))
            .add_sub_option(date_option(
                "end",
                "End date YYYY-MM-DD (default: this month)",
            ))
            .add_sub_option(
                date_option(
                    "month",
                    "A whole month YYYY-MM, instead of start/end (suggests the last 3)",
                )
                .set_autocomplete(true),
            ),
        )
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::SubCommand,
                "github",
                "Per-person GitHub activity: PRs, closed sub-issues, reviews",
            )
            .add_sub_option(
                CreateCommandOption::new(
                    CommandOptionType::String,
                    "start",
                    "Start date YYYY-MM-DD (alone: just that day; default: today)",
                )
                .required(false),
            )
            .add_sub_option(
                CreateCommandOption::new(
                    CommandOptionType::String,
                    "end",
                    "End date YYYY-MM-DD (alone: just that day; default: today)",
                )
                .required(false),
            ),
        )
}

fn date_option(name: &str, desc: &str) -> CreateCommandOption {
    CreateCommandOption::new(CommandOptionType::String, name, desc).required(false)
}

fn member_option(desc: &str) -> CreateCommandOption {
    CreateCommandOption::new(CommandOptionType::String, "member", desc)
        .required(true)
        .set_autocomplete(true)
}

fn leave_group() -> CreateCommandOption {
    let start = "Start date YYYY-MM-DD (alone: just that day; default: today)";
    let end = "End date YYYY-MM-DD (alone: just that day; default: today)";
    CreateCommandOption::new(
        CommandOptionType::SubCommandGroup,
        "leave",
        "Mark members on leave or sick",
    )
    .add_sub_option(
        CreateCommandOption::new(CommandOptionType::SubCommand, "add", "Mark a member away")
            .add_sub_option(member_option("Who is away"))
            .add_sub_option(
                CreateCommandOption::new(CommandOptionType::String, "reason", "Why")
                    .required(true)
                    .add_string_choice("Leave", "leave")
                    .add_string_choice("Sick", "sick"),
            )
            .add_sub_option(date_option("start", start))
            .add_sub_option(date_option("end", end)),
    )
    .add_sub_option(
        CreateCommandOption::new(
            CommandOptionType::SubCommand,
            "remove",
            "Clear a member's leave days",
        )
        .add_sub_option(member_option("Whose leave to clear"))
        .add_sub_option(date_option("start", start))
        .add_sub_option(date_option("end", end)),
    )
    .add_sub_option(
        CreateCommandOption::new(CommandOptionType::SubCommand, "list", "List leave days")
            .add_sub_option(date_option(
                "start",
                "Start date YYYY-MM-DD (default: this month)",
            ))
            .add_sub_option(date_option(
                "end",
                "End date YYYY-MM-DD (default: this month)",
            )),
    )
}

fn holiday_group() -> CreateCommandOption {
    let sub = |name, desc| CreateCommandOption::new(CommandOptionType::SubCommand, name, desc);
    let text = |name, desc| CreateCommandOption::new(CommandOptionType::String, name, desc);
    let pick = || {
        text("holiday", "Which holiday")
            .required(true)
            .set_autocomplete(true)
    };
    CreateCommandOption::new(
        CommandOptionType::SubCommandGroup,
        "holiday",
        "Team-wide days off: no standup, nothing recorded",
    )
    .add_sub_option(
        sub("add", "Add a holiday for the whole team")
            .add_sub_option(
                text("name", "Holiday name")
                    .required(true)
                    .max_length(holidays::MAX_NAME_CHARS as u16),
            )
            .add_sub_option(
                text("start", "Start date YYYY-MM-DD (alone: just that day)").required(true),
            )
            .add_sub_option(date_option(
                "end",
                "Last day YYYY-MM-DD, for more than one day",
            )),
    )
    .add_sub_option(
        sub("edit", "Change a holiday's name or dates")
            .add_sub_option(pick())
            .add_sub_option(
                text("name", "New name")
                    .required(false)
                    .max_length(holidays::MAX_NAME_CHARS as u16),
            )
            .add_sub_option(date_option(
                "start",
                "New start YYYY-MM-DD (alone: moves a one-day holiday)",
            ))
            .add_sub_option(date_option("end", "New last day YYYY-MM-DD")),
    )
    .add_sub_option(sub("remove", "Remove a holiday").add_sub_option(pick()))
    .add_sub_option(
        sub("list", "List holidays")
            .add_sub_option(date_option(
                "start",
                "Start date YYYY-MM-DD (default: this year)",
            ))
            .add_sub_option(date_option(
                "end",
                "End date YYYY-MM-DD (default: this year)",
            )),
    )
}

/// `Some((sub, options))` when the top option is the subcommand group `group`.
pub fn group_subcommand<'a>(
    options: &'a [CommandDataOption],
    group: &str,
) -> Option<(&'a str, &'a [CommandDataOption])> {
    let top = options.first()?;
    match &top.value {
        CommandDataOptionValue::SubCommandGroup(nested) if top.name == group => subcommand(nested),
        _ => None,
    }
}

fn leave_added_reply(name: &str, reason: Reason, days: &[String]) -> String {
    if days.is_empty() {
        return "⚠️ No working days in that range - nothing recorded.".to_string();
    }
    let dates: Vec<String> = days.iter().map(|d| entries::short_date(d)).collect();
    format!(
        "✅ {name} marked {} for {}.",
        reason.label(),
        dates.join(", ")
    )
}

fn leave_removed_reply(name: &str, removed: usize) -> String {
    format!("✅ Removed {removed} leave day(s) for {name}.")
}

fn format_leave_list(rows: &[LeaveDay], start: &str, end: &str) -> String {
    if rows.is_empty() {
        return format!("No leave between {start} and {end}.");
    }
    let mut out = format!("🏖️ **Leave {start} to {end}**");
    for r in rows {
        out.push_str(&format!(
            "\n• {} · {} · {}",
            entries::short_date(&r.date),
            r.name,
            r.reason.label()
        ));
    }
    out
}

/// The fixed announcement `/team skip-meeting` posts into the standup
/// thread. Plain text, no mentions.
pub const SKIP_MEETING_MESSAGE: &str = "🗓️ **No meeting today.** I've reviewed everyone's progress and I'm all caught up: no follow-ups or clarifications needed. Thanks, team, and enjoy the rest of your day!";

/// Discord nests a subcommand's own options one level under an entry named
/// after the subcommand - this pulls out `(subcommand_name, its_options)`.
/// (Same shape as `todo::subcommand`.)
pub fn subcommand(options: &[CommandDataOption]) -> Option<(&str, &[CommandDataOption])> {
    let top = options.first()?;
    match &top.value {
        CommandDataOptionValue::SubCommand(nested) => Some((top.name.as_str(), nested)),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemindKind {
    Todo,
    Progress,
}

impl RemindKind {
    pub fn parse(s: &str) -> Option<RemindKind> {
        match s {
            "todo" => Some(RemindKind::Todo),
            "progress" => Some(RemindKind::Progress),
            _ => None,
        }
    }

    pub fn reminder_text(&self, user_id: &str) -> String {
        match self {
            RemindKind::Todo => format!(
                "👋 <@{user_id}>, reminder from the tech lead: please submit your `/todo` for today."
            ),
            RemindKind::Progress => format!(
                "👋 <@{user_id}>, reminder from the tech lead: please post a `/progress` update for today's todo(s)."
            ),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum SendOutcome {
    Sent,
    NoThread,
    ThreadGone,
    Failed,
}

/// Posts `content` into today's standup thread. Shared by `/team remind`
/// and `/team skip-meeting`. Independent of the ticker's automated
/// follow-ups - never reads or writes `followups_sent`.
pub async fn post_to_standup_thread(
    http: &Arc<Http>,
    db: &Arc<Mutex<Connection>>,
    timezone: &TimeZone,
    content: &str,
) -> SendOutcome {
    let date = entries::today_in(timezone);

    let thread_id = {
        let conn = db.lock().expect("db mutex poisoned");
        crate::reminders::thread_for(&conn, &date)
    };
    let thread_id = match thread_id {
        Ok(Some(id)) => id,
        Ok(None) => return SendOutcome::NoThread,
        Err(e) => {
            eprintln!("failed to look up standup thread for a /team post: {e}");
            return SendOutcome::Failed;
        }
    };
    let Ok(raw_id) = thread_id.parse::<u64>() else {
        eprintln!("invalid stored thread_id {thread_id:?} for {date}");
        return SendOutcome::Failed;
    };

    match ChannelId::new(raw_id)
        .send_message(http, CreateMessage::new().content(content))
        .await
    {
        Ok(_) => SendOutcome::Sent,
        Err(e) if super::is_unknown_channel_error(&e) => SendOutcome::ThreadGone,
        Err(e) => {
            eprintln!("failed to post a /team message to the standup thread: {e}");
            SendOutcome::Failed
        }
    }
}

/// Posts a manual reminder for `member_id` into today's standup thread.
pub async fn send_reminder(
    http: &Arc<Http>,
    db: &Arc<Mutex<Connection>>,
    timezone: &TimeZone,
    member_id: &str,
    kind: RemindKind,
) -> SendOutcome {
    post_to_standup_thread(http, db, timezone, &kind.reminder_text(member_id)).await
}

pub async fn handle_status(
    ctx: &SerenityContext,
    command: &CommandInteraction,
    db: &Arc<Mutex<Connection>>,
    timezone: &TimeZone,
    carryover_lookback_days: u32,
) {
    let discord_user_id = command.user.id.to_string();
    let date = entries::today_in(timezone);

    let reply_text = {
        let conn = db.lock().expect("db mutex poisoned");
        match members::is_lead(&conn, &discord_user_id) {
            Ok(false) => "⛔ This command is restricted to the tech lead.".to_string(),
            Ok(true) => match status::team_status(&conn, &date, carryover_lookback_days as i64) {
                Ok(rows) if rows.is_empty() => {
                    "No team members configured yet - see members.toml.".to_string()
                }
                Ok(rows) => rows
                    .iter()
                    .map(status::format_status_line)
                    .collect::<Vec<_>>()
                    .join("\n"),
                Err(e) => {
                    eprintln!("failed to fetch team status: {e}");
                    "⚠️ Something went wrong fetching team status.".to_string()
                }
            },
            Err(e) => {
                eprintln!("failed to check is_lead: {e}");
                "⚠️ Something went wrong checking permissions.".to_string()
            }
        }
    };

    let reply = CreateInteractionResponseMessage::new()
        .content(reply_text)
        .ephemeral(true);
    if let Err(e) = command
        .create_response(&ctx.http, CreateInteractionResponse::Message(reply))
        .await
    {
        eprintln!("failed to respond to /team status: {e}");
    }
}

pub async fn handle_report(
    ctx: &SerenityContext,
    command: &CommandInteraction,
    db: &Arc<Mutex<Connection>>,
    timezone: &TimeZone,
    carryover_lookback_days: u32,
) {
    let discord_user_id = command.user.id.to_string();
    let date = entries::today_in(timezone);

    let body = {
        let conn = db.lock().expect("db mutex poisoned");
        match members::is_lead(&conn, &discord_user_id) {
            Ok(false) => Err("⛔ This command is restricted to the tech lead.".to_string()),
            Ok(true) => match status::team_report(&conn, &date, carryover_lookback_days as i64) {
                Ok(reports) if reports.is_empty() => {
                    Err("No team members configured yet - see members.toml.".to_string())
                }
                Ok(reports) => {
                    let full = reports
                        .iter()
                        .map(status::format_report)
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    // 1900, not Discord's 2000 cap: headroom in case a non-BMP
                    // emoji in user text counts as 2 against the limit.
                    Ok(status::split_into_messages(&full, 1900))
                }
                Err(e) => {
                    eprintln!("failed to fetch team report: {e}");
                    Err("⚠️ Something went wrong fetching the team report.".to_string())
                }
            },
            Err(e) => {
                eprintln!("failed to check is_lead: {e}");
                Err("⚠️ Something went wrong checking permissions.".to_string())
            }
        }
    };

    reply_in_chunks(ctx, command, body, "No activity today.", "/team report").await;
}

/// The ephemeral reply shared by `/team report` and `/team github`: the
/// first chunk (or `empty` when there are none) as the response, the rest
/// as follow-ups; an `Err` is a single-message reply.
async fn reply_in_chunks(
    ctx: &SerenityContext,
    command: &CommandInteraction,
    body: Result<Vec<String>, String>,
    empty: &str,
    command_name: &str,
) {
    let mut chunks = match body {
        Ok(chunks) => chunks.into_iter(),
        Err(message) => vec![message].into_iter(),
    };
    let first = chunks.next().unwrap_or_else(|| empty.to_string());

    let reply = CreateInteractionResponseMessage::new()
        .content(first)
        .ephemeral(true);
    if let Err(e) = command
        .create_response(&ctx.http, CreateInteractionResponse::Message(reply))
        .await
    {
        eprintln!("failed to respond to {command_name}: {e}");
        return;
    }

    for chunk in chunks {
        if let Err(e) = command
            .create_followup(
                &ctx.http,
                CreateInteractionResponseFollowup::new()
                    .content(chunk)
                    .ephemeral(true),
            )
            .await
        {
            eprintln!("failed to send {command_name} follow-up: {e}");
        }
    }
}

/// `/team github [start] [end]`: per-person GitHub activity
/// (`github::report::team_github`) for a day or range, same date rule as
/// `/recap`. Same lead/viewer gate as `/team status`/`report`; ephemeral.
pub async fn handle_github(
    ctx: &SerenityContext,
    command: &CommandInteraction,
    options: &[CommandDataOption],
    db: &Arc<Mutex<Connection>>,
    timezone: &TimeZone,
    github_configured: bool,
) {
    let discord_user_id = command.user.id.to_string();
    let today = entries::today_in(timezone);
    let start = get_option_string(options, "start");
    let end = get_option_string(options, "end");

    let body = {
        let conn = db.lock().expect("db mutex poisoned");
        match members::is_lead(&conn, &discord_user_id) {
            Ok(false) => Err("⛔ This command is restricted to the tech lead.".to_string()),
            Ok(true) if !github_configured => Err(
                "GitHub isn't configured - see docs/github-setup.md to set up the GitHub App."
                    .to_string(),
            ),
            Ok(true) => {
                match crate::recap::resolve_day_or_range(start.as_deref(), end.as_deref(), &today) {
                    Err(msg) => Err(msg),
                    Ok((start, end)) => {
                        match crate::github::report::team_github(&conn, &start, &end, timezone) {
                            Ok(text) => Ok(status::split_into_messages(&text, 1900)),
                            Err(e) => {
                                eprintln!("failed to build /team github: {e:#}");
                                Err("⚠️ Something went wrong building the GitHub summary."
                                    .to_string())
                            }
                        }
                    }
                }
            }
            Err(e) => {
                eprintln!("failed to check is_lead: {e}");
                Err("⚠️ Something went wrong checking permissions.".to_string())
            }
        }
    };

    reply_in_chunks(ctx, command, body, "No GitHub activity.", "/team github").await;
}

/// `/team performance [start] [end] [month]`: the per-member review report
/// (`performance::performance`) as a `.md` attachment; no dates = this
/// month, `month` = that whole month. The "Expected" days come from the
/// ticker's `missed_recorded` markers, so a range that includes today
/// before the snapshot gets `pending_today_note`.
#[allow(clippy::too_many_arguments)]
pub async fn handle_performance(
    ctx: &SerenityContext,
    command: &CommandInteraction,
    options: &[CommandDataOption],
    db: &Arc<Mutex<Connection>>,
    timezone: &TimeZone,
    github_on: bool,
    day_summary_time: Time,
    run_on_weekends: bool,
) {
    let discord_user_id = command.user.id.to_string();
    let today = entries::today_in(timezone);
    let start = get_option_string(options, "start");
    let end = get_option_string(options, "end");
    let range = match (get_option_string(options, "month"), &start, &end) {
        (Some(month), None, None) => recap::month_range(month.trim(), &today),
        (Some(_), _, _) => Err("⚠️ Use either month or start/end, not both.".to_string()),
        (None, _, _) => {
            recap::resolve_month_or_range(start.as_deref(), end.as_deref(), &today, 366)
        }
    };

    let body = {
        let conn = db.lock().expect("db mutex poisoned");
        match members::is_lead(&conn, &discord_user_id) {
            Ok(false) => Err("⛔ This command is restricted to the tech lead.".to_string()),
            Ok(true) => match range {
                Err(msg) => Err(msg),
                Ok((start, end)) => build_performance(
                    &conn,
                    &today,
                    &start,
                    &end,
                    github_on.then_some(timezone),
                    day_summary_time,
                    run_on_weekends,
                )
                .map_err(|e| {
                    eprintln!("failed to build /team performance: {e:#}");
                    "⚠️ Something went wrong building the report.".to_string()
                }),
            },
            Err(e) => {
                eprintln!("failed to check is_lead: {e}");
                Err("⚠️ Something went wrong checking permissions.".to_string())
            }
        }
    };

    let (content, file) = match body {
        Ok(Some((content, file, name))) => (content, Some((file, name))),
        Ok(None) => ("No team members to report on.".to_string(), None),
        Err(message) => (message, None),
    };
    let mut reply = CreateInteractionResponseMessage::new()
        .content(content)
        .ephemeral(true);
    if let Some((file, name)) = file {
        reply = reply.add_file(CreateAttachment::bytes(file.into_bytes(), name));
    }
    if let Err(e) = command
        .create_response(&ctx.http, CreateInteractionResponse::Message(reply))
        .await
    {
        eprintln!("failed to respond to /team performance: {e}");
    }
}

/// `(reply text, file content, file name)`, or `None` for an empty roster.
fn build_performance(
    conn: &Connection,
    today: &str,
    start: &str,
    end: &str,
    github: Option<&TimeZone>,
    day_summary_time: Time,
    run_on_weekends: bool,
) -> anyhow::Result<Option<(String, String, String)>> {
    let rows = performance::performance(conn, start, end, github)?;
    if rows.is_empty() {
        return Ok(None);
    }
    let rules_since = cutoffs::rules_since(conn)?;
    let file = performance::format_performance_file(
        &rows,
        start,
        end,
        github.is_some(),
        rules_since.as_deref(),
        &holidays::list(conn, start, end)?,
    );
    // A DB error here only costs the note, not the report.
    let recorded = reminders::already_sent(conn, today, "missed_recorded").unwrap_or_else(|e| {
        eprintln!("failed to check missed_recorded status: {e}");
        true
    });
    let includes_today = start <= today && today <= end;
    let note = pending_today_note(
        includes_today,
        recorded,
        is_ritual_day(today, run_on_weekends) && holidays::on(conn, today)?.is_none(),
        day_summary_time,
    );
    let mut content = format!(
        "📈 **Team performance ({})** - see attached.",
        range_label(start, end)
    );
    if let Some(note) = note {
        content.push('\n');
        content.push_str(&note);
    }
    Ok(Some((
        content,
        file,
        attachment_name("performance", start, end),
    )))
}

/// Whether the ticker records misses for `today` at all - it skips
/// weekends unless `run_on_weekends`, so promising a snapshot "at 16:00"
/// on a Saturday would be wrong.
fn is_ritual_day(today: &str, run_on_weekends: bool) -> bool {
    run_on_weekends
        || Date::strptime("%Y-%m-%d", today)
            .map(|d| !super::ticker::is_weekend(d.weekday()))
            .unwrap_or(true)
}

/// Pure - the "today isn't in yet" caveat appended to a performance reply
/// whose range includes today before the ticker has taken today's
/// snapshot. `None` when today is out of range, already recorded, or a day
/// the ritual doesn't run.
fn pending_today_note(
    includes_today: bool,
    recorded: bool,
    ritual_day: bool,
    day_summary_time: Time,
) -> Option<String> {
    if !includes_today || recorded || !ritual_day {
        return None;
    }
    Some(format!(
        "ℹ️ Today's misses haven't been recorded yet - that happens at {}.",
        day_summary_time.strftime("%H:%M")
    ))
}

pub async fn handle_autocomplete(
    ctx: &SerenityContext,
    autocomplete: &AutocompleteInteraction,
    db: &Arc<Mutex<Connection>>,
    timezone: &TimeZone,
) {
    let opts = &autocomplete.data.options;
    let response = match subcommand(opts) {
        // holiday's only autocomplete option is `holiday` (edit, remove)
        _ if group_subcommand(opts, "holiday").is_some() => holiday_choices(opts, db, timezone),
        // performance's only autocomplete option is `month`
        Some(("performance", sub_opts)) => month_choices(sub_opts, timezone),
        _ => member_choices(opts, db),
    };

    if let Err(e) = autocomplete
        .create_response(&ctx.http, CreateInteractionResponse::Autocomplete(response))
        .await
    {
        eprintln!("failed to respond to /team autocomplete: {e}");
    }
}

/// The last 3 months matching what's typed so far (by name or `YYYY-MM`).
/// No match = no suggestions, so Discord submits the typed month instead
/// of swapping in a suggestion on Enter.
fn month_suggestions(today: &str, partial: &str) -> Result<Vec<(String, String)>, String> {
    let partial = partial.trim().to_lowercase();
    let mut months = recap::previous_months(today, 3)?;
    months.retain(|(name, value)| {
        name.to_lowercase().contains(&partial) || value.starts_with(&partial)
    });
    Ok(months)
}

fn month_choices(opts: &[CommandDataOption], timezone: &TimeZone) -> CreateAutocompleteResponse {
    let partial = get_option_string(opts, "month").unwrap_or_default();
    match month_suggestions(&entries::today_in(timezone), &partial) {
        Ok(months) => CreateAutocompleteResponse::new().set_choices(
            months
                .into_iter()
                .map(|(name, value)| AutocompleteChoice::new(name, value))
                .collect(),
        ),
        Err(e) => {
            eprintln!("failed to list months for /team performance autocomplete: {e}");
            CreateAutocompleteResponse::new()
        }
    }
}

/// `(label, "id:<id>")` for up to 25 holidays matching what's typed: upcoming ones
/// soonest first, then past ones latest first. The label leads with the start
/// date, since names repeat every year; the prefix keeps a typed number from
/// passing as a pick.
fn holiday_suggestions(
    mut holidays: Vec<Holiday>,
    today: &str,
    partial: &str,
) -> Vec<(String, String)> {
    let partial = partial.trim().to_lowercase();
    holidays
        .retain(|h| h.name.to_lowercase().contains(&partial) || h.start_date.starts_with(&partial));
    holidays.sort_by(|a, b| a.start_date.cmp(&b.start_date));
    let (upcoming, past): (Vec<_>, Vec<_>) = holidays
        .into_iter()
        .partition(|h| h.end_date.as_str() >= today);
    upcoming
        .into_iter()
        .chain(past.into_iter().rev())
        .take(25)
        .map(|h| {
            (
                format!("{} · {}", h.start_date, h.name),
                format!("id:{}", h.id),
            )
        })
        .collect()
}

fn holiday_choices(
    opts: &[CommandDataOption],
    db: &Arc<Mutex<Connection>>,
    timezone: &TimeZone,
) -> CreateAutocompleteResponse {
    let partial = group_subcommand(opts, "holiday")
        .and_then(|(_, opts)| get_option_string(opts, "holiday"))
        .unwrap_or_default();
    let all = {
        let conn = db.lock().expect("db mutex poisoned");
        holidays::list(&conn, "0000-01-01", "9999-12-31")
    };
    match all {
        Ok(all) => CreateAutocompleteResponse::new().set_choices(
            holiday_suggestions(all, &entries::today_in(timezone), &partial)
                .into_iter()
                .map(|(label, id)| AutocompleteChoice::new(label, id))
                .collect(),
        ),
        Err(e) => {
            eprintln!("failed to list holidays for /team holiday autocomplete: {e:#}");
            CreateAutocompleteResponse::new()
        }
    }
}

fn member_choices(
    opts: &[CommandDataOption],
    db: &Arc<Mutex<Connection>>,
) -> CreateAutocompleteResponse {
    let partial = group_subcommand(opts, "leave")
        .or_else(|| subcommand(opts))
        .and_then(|(_, opts)| get_option_string(opts, "member"))
        .unwrap_or_default()
        .to_lowercase();

    let roster = {
        let conn = db.lock().expect("db mutex poisoned");
        members::roster(&conn)
    };

    match roster {
        Ok(rows) => {
            let choices = rows
                .into_iter()
                .filter(|(_, name)| name.to_lowercase().contains(&partial))
                .take(25)
                .map(|(id, name)| AutocompleteChoice::new(name, id))
                .collect();
            CreateAutocompleteResponse::new().set_choices(choices)
        }
        Err(e) => {
            eprintln!("failed to load roster for /team member autocomplete: {e}");
            CreateAutocompleteResponse::new()
        }
    }
}

pub async fn handle_remind(
    ctx: &SerenityContext,
    command: &CommandInteraction,
    options: &[CommandDataOption],
    db: &Arc<Mutex<Connection>>,
    timezone: &TimeZone,
) {
    let discord_user_id = command.user.id.to_string();
    let member = get_option_string(options, "member");
    let kind = get_option_string(options, "kind");

    let reply_text = 'reply: {
        let (member, kind) = match (member, kind) {
            (Some(m), Some(k)) => (m, k),
            _ => break 'reply "⚠️ Provide both a member and a kind.".to_string(),
        };
        let Some(kind) = RemindKind::parse(&kind) else {
            break 'reply "⚠️ Unknown reminder kind.".to_string();
        };

        let name = {
            let conn = db.lock().expect("db mutex poisoned");
            match members::is_active_lead(&conn, &discord_user_id) {
                Ok(false) => {
                    break 'reply "⛔ This command is restricted to the tech lead.".to_string();
                }
                Ok(true) => {}
                Err(e) => {
                    eprintln!("failed to check is_active_lead: {e}");
                    break 'reply "⚠️ Something went wrong checking permissions.".to_string();
                }
            }
            match members::name_of(&conn, &member) {
                Ok(Some(name)) => name,
                Ok(None) => break 'reply "⚠️ That user isn't on the team roster.".to_string(),
                Err(e) => {
                    eprintln!("failed to look up member name: {e}");
                    break 'reply "⚠️ Something went wrong looking up that member.".to_string();
                }
            }
        };

        match send_reminder(&ctx.http, db, timezone, &member, kind).await {
            SendOutcome::Sent => format!("✅ Reminder sent to {name} in today's standup thread."),
            SendOutcome::NoThread => {
                "⚠️ Today's standup thread hasn't been created yet - try again once it's posted."
                    .to_string()
            }
            SendOutcome::ThreadGone => {
                "⚠️ Today's standup thread appears to have been deleted.".to_string()
            }
            SendOutcome::Failed => "⚠️ Something went wrong sending the reminder.".to_string(),
        }
    };

    let reply = CreateInteractionResponseMessage::new()
        .content(reply_text)
        .ephemeral(true);
    if let Err(e) = command
        .create_response(&ctx.http, CreateInteractionResponse::Message(reply))
        .await
    {
        eprintln!("failed to respond to /team remind: {e}");
    }
}

/// `/team leave add|remove|list`. Lead-only, ephemeral.
#[allow(clippy::too_many_arguments)]
pub async fn handle_leave(
    ctx: &SerenityContext,
    command: &CommandInteraction,
    sub: &str,
    options: &[CommandDataOption],
    db: &Arc<Mutex<Connection>>,
    timezone: &TimeZone,
    rules: &Rules,
    run_on_weekends: bool,
) {
    let user_id = command.user.id.to_string();
    let today = entries::today_in(timezone);
    let start = get_option_string(options, "start");
    let end = get_option_string(options, "end");

    let reply_text = 'reply: {
        let conn = db.lock().expect("db mutex poisoned");
        match members::is_active_lead(&conn, &user_id) {
            Ok(true) => {}
            Ok(false) => {
                break 'reply "⛔ This command is restricted to the tech lead.".to_string();
            }
            Err(e) => {
                eprintln!("failed to check is_active_lead: {e}");
                break 'reply "⚠️ Something went wrong checking permissions.".to_string();
            }
        }
        let failed = |e: anyhow::Error| {
            eprintln!("/team leave {sub} failed: {e:#}");
            "⚠️ Something went wrong - please try again.".to_string()
        };

        if sub == "list" {
            let range = match (start.as_deref(), end.as_deref()) {
                (None, None) => crate::recap::month_bounds(&today),
                (s, e) => crate::recap::resolve_month_or_range(s, e, &today, 366),
            };
            let (s, e) = match range {
                Ok(r) => r,
                Err(msg) => break 'reply msg,
            };
            break 'reply match leave::list(&conn, &s, &e) {
                Ok(rows) => format_leave_list(&rows, &s, &e),
                Err(e) => failed(e),
            };
        }

        let Some(member) = get_option_string(options, "member") else {
            break 'reply "⚠️ Provide a member.".to_string();
        };
        let reason = match sub {
            "add" => match get_option_string(options, "reason").and_then(|r| Reason::parse(&r)) {
                Some(r) => Some(r),
                None => break 'reply "⚠️ Provide a reason (leave or sick).".to_string(),
            },
            _ => None,
        };
        match members::role_of(&conn, &member) {
            Ok(Some(role)) if role != "viewer" => {}
            Ok(_) => {
                break 'reply "⚠️ That member isn't tracked (not on the roster, or a viewer)."
                    .to_string();
            }
            Err(e) => break 'reply failed(e),
        }
        let name = match members::name_of(&conn, &member) {
            Ok(Some(n)) => n,
            Ok(None) => member.clone(),
            Err(e) => break 'reply failed(e),
        };
        let (s, e) =
            match crate::recap::resolve_day_or_range(start.as_deref(), end.as_deref(), &today) {
                Ok(r) => r,
                Err(msg) => break 'reply msg,
            };
        let days = match leave::ritual_days(&s, &e, run_on_weekends) {
            Ok(d) => d,
            Err(e) => break 'reply failed(e),
        };

        match followups::change_leave(&conn, &member, &days, reason, rules) {
            Ok(changed) => match reason {
                Some(reason) => leave_added_reply(&name, reason, &days),
                None => leave_removed_reply(&name, changed.len()),
            },
            Err(e) => failed(e),
        }
    };

    let chunks = status::split_into_messages(&reply_text, 1900);
    reply_in_chunks(ctx, command, Ok(chunks), "No leave.", "/team leave").await;
}

/// `/team holiday`'s string options, as typed.
struct HolidayOptions<'a> {
    picked: Option<&'a str>,
    name: Option<&'a str>,
    start: Option<&'a str>,
    end: Option<&'a str>,
}

fn format_holiday_list(rows: &[Holiday], start: &str, end: &str) -> String {
    if rows.is_empty() {
        return format!("No holidays between {start} and {end}.");
    }
    let mut out = format!("🎉 **Holidays {start} to {end}**");
    for h in rows {
        out.push_str(&format!("\n• {} · {}", h.dates(), h.name));
    }
    out
}

/// Whether a change turns today from a holiday back into a working day, so
/// the ticker picks the ritual up again on its next tick.
fn resumes_today(
    before: &Holiday,
    after: Option<&Holiday>,
    today: &str,
    run_on_weekends: bool,
) -> bool {
    is_ritual_day(today, run_on_weekends)
        && before.contains(today)
        && !after.is_some_and(|h| h.contains(today))
}

/// Runs `/team holiday <sub>` and returns the reply; `Err` is a DB fault.
fn holiday_reply(
    conn: &Connection,
    sub: &str,
    given: &HolidayOptions,
    today: &str,
    run_on_weekends: bool,
) -> anyhow::Result<String> {
    let (start, end) = (given.start, given.end);
    if sub == "list" {
        let range = if start.is_none() && end.is_none() {
            let year = &today[..4];
            Ok((format!("{year}-01-01"), format!("{year}-12-31")))
        } else {
            recap::resolve_month_or_range(start, end, today, 366)
        };
        return Ok(match range {
            Ok((s, e)) => format_holiday_list(&holidays::list(conn, &s, &e)?, &s, &e),
            Err(msg) => msg,
        });
    }
    if sub == "add" {
        let (Some(name), Some(start)) = (given.name, start) else {
            return Ok("⚠️ Provide a name and a start date.".to_string());
        };
        return Ok(match holidays::add(conn, name, start, end)? {
            Ok(h) => format!("✅ Holiday added: {} ({}).", h.name, h.full_dates()),
            Err(msg) => msg,
        });
    }

    let Some(id) = given
        .picked
        .and_then(|p| p.strip_prefix("id:")?.parse::<i64>().ok())
    else {
        return Ok("⚠️ Pick a holiday from the suggestions.".to_string());
    };
    let (verb, before, after) = if sub == "edit" {
        match holidays::edit(conn, id, given.name, start, end)? {
            Ok((before, after)) => ("updated", before, Some(after)),
            Err(msg) => return Ok(msg),
        }
    } else {
        match holidays::remove(conn, id)? {
            Some(before) => ("removed", before, None),
            None => return Ok(holidays::GONE.to_string()),
        }
    };
    let shown = after.as_ref().unwrap_or(&before);
    let mut reply = format!(
        "✅ Holiday {verb}: {} ({}).",
        shown.name,
        shown.full_dates()
    );
    if resumes_today(&before, after.as_ref(), today, run_on_weekends) {
        reply.push_str(
            "\nℹ️ Today is a working day again: reminders already due go out shortly and today's cut-offs apply.",
        );
    }
    Ok(reply)
}

/// `/team holiday add|edit|remove|list`. Lead-only, ephemeral.
pub async fn handle_holiday(
    ctx: &SerenityContext,
    command: &CommandInteraction,
    sub: &str,
    options: &[CommandDataOption],
    db: &Arc<Mutex<Connection>>,
    timezone: &TimeZone,
    run_on_weekends: bool,
) {
    let user_id = command.user.id.to_string();
    let today = entries::today_in(timezone);
    let [picked, name, start, end] =
        ["holiday", "name", "start", "end"].map(|o| get_option_string(options, o));
    let given = HolidayOptions {
        picked: picked.as_deref(),
        name: name.as_deref(),
        start: start.as_deref(),
        end: end.as_deref(),
    };

    let reply_text = {
        let conn = db.lock().expect("db mutex poisoned");
        match members::is_active_lead(&conn, &user_id) {
            Ok(true) => {
                holiday_reply(&conn, sub, &given, &today, run_on_weekends).unwrap_or_else(|e| {
                    eprintln!("/team holiday {sub} failed: {e:#}");
                    "⚠️ Something went wrong - please try again.".to_string()
                })
            }
            Ok(false) => "⛔ This command is restricted to the tech lead.".to_string(),
            Err(e) => {
                eprintln!("failed to check is_active_lead: {e}");
                "⚠️ Something went wrong checking permissions.".to_string()
            }
        }
    };

    let chunks = status::split_into_messages(&reply_text, 1900);
    reply_in_chunks(ctx, command, Ok(chunks), "No holidays.", "/team holiday").await;
}

pub async fn handle_skip_meeting(
    ctx: &SerenityContext,
    command: &CommandInteraction,
    db: &Arc<Mutex<Connection>>,
    timezone: &TimeZone,
) {
    let discord_user_id = command.user.id.to_string();
    let date = entries::today_in(timezone);

    let reply_text = 'reply: {
        {
            let conn = db.lock().expect("db mutex poisoned");
            match members::is_active_lead(&conn, &discord_user_id) {
                Ok(false) => {
                    break 'reply "⛔ This command is restricted to the tech lead.".to_string();
                }
                Ok(true) => {}
                Err(e) => {
                    eprintln!("failed to check is_active_lead: {e}");
                    break 'reply "⚠️ Something went wrong checking permissions.".to_string();
                }
            }
            match crate::reminders::already_sent(&conn, &date, "meeting_skip") {
                Ok(true) => {
                    break 'reply "ℹ️ The meeting is already marked skipped for today.".to_string();
                }
                Ok(false) => {}
                Err(e) => {
                    eprintln!("failed to check meeting_skip status: {e}");
                    break 'reply "⚠️ Something went wrong.".to_string();
                }
            }
        }

        match post_to_standup_thread(&ctx.http, db, timezone, SKIP_MEETING_MESSAGE).await {
            SendOutcome::Sent => {
                let conn = db.lock().expect("db mutex poisoned");
                if let Err(e) = crate::reminders::mark_sent(&conn, &date, "meeting_skip") {
                    eprintln!("failed to record meeting_skip: {e}");
                }
                // Suppress the automated pre-meeting ping if it hasn't fired yet.
                match crate::reminders::already_sent(&conn, &date, "meeting_reminder") {
                    Ok(false) => {
                        if let Err(e) =
                            crate::reminders::mark_sent(&conn, &date, "meeting_reminder")
                        {
                            eprintln!("failed to suppress meeting_reminder: {e}");
                        }
                    }
                    Ok(true) => {}
                    Err(e) => eprintln!("failed to check meeting_reminder status: {e}"),
                }
                "✅ Meeting skipped for today - the team has been notified in the standup thread."
                    .to_string()
            }
            SendOutcome::NoThread => {
                "⚠️ Today's standup thread hasn't been created yet - try again once it's posted."
                    .to_string()
            }
            SendOutcome::ThreadGone => {
                "⚠️ Today's standup thread appears to have been deleted.".to_string()
            }
            SendOutcome::Failed => {
                "⚠️ Something went wrong posting to the standup thread.".to_string()
            }
        }
    };

    let reply = CreateInteractionResponseMessage::new()
        .content(reply_text)
        .ephemeral(true);
    if let Err(e) = command
        .create_response(&ctx.http, CreateInteractionResponse::Message(reply))
        .await
    {
        eprintln!("failed to respond to /team skip-meeting: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> Time {
        Time::strptime("%H:%M", s).unwrap()
    }

    #[test]
    fn month_suggestions_filter_by_what_is_typed() {
        let values = |partial| -> Vec<String> {
            month_suggestions("2026-12-02", partial)
                .unwrap()
                .into_iter()
                .map(|(_, v)| v)
                .collect()
        };
        assert_eq!(values(""), ["2026-11", "2026-10", "2026-09"]);
        assert_eq!(values("Oct"), ["2026-10"]);
        assert_eq!(values("2026-1"), ["2026-11", "2026-10"]);
        // a month outside the suggestions: none, so the typed value is sent
        assert!(values("2026-05").is_empty());
    }

    #[test]
    fn pending_today_note_explains_an_unrecorded_today() {
        assert_eq!(
            pending_today_note(true, false, true, t("16:00")),
            Some(
                "ℹ️ Today's misses haven't been recorded yet - that happens at 16:00.".to_string()
            )
        );
    }

    #[test]
    fn pending_today_note_is_none_once_recorded_or_out_of_range_or_off_day() {
        assert_eq!(pending_today_note(true, true, true, t("16:00")), None);
        assert_eq!(pending_today_note(false, false, true, t("16:00")), None);
        assert_eq!(pending_today_note(true, false, false, t("16:00")), None);
    }

    #[test]
    fn is_ritual_day_skips_weekends_unless_configured() {
        // 2026-10-17 is a Saturday, 2026-10-15 a Thursday.
        assert!(!is_ritual_day("2026-10-17", false));
        assert!(is_ritual_day("2026-10-17", true));
        assert!(is_ritual_day("2026-10-15", false));
    }

    #[test]
    fn leave_replies() {
        assert_eq!(
            leave_added_reply(
                "Bima",
                Reason::Sick,
                &["2026-11-20".into(), "2026-11-23".into()]
            ),
            "✅ Bima marked Sick for Nov 20, Nov 23."
        );
        assert_eq!(
            leave_added_reply("Bima", Reason::Leave, &[]),
            "⚠️ No working days in that range - nothing recorded."
        );
        assert_eq!(
            leave_removed_reply("Bima", 2),
            "✅ Removed 2 leave day(s) for Bima."
        );
    }

    #[test]
    fn long_leave_list_splits_within_discord_limit() {
        let rows: Vec<LeaveDay> = (1..=28)
            .flat_map(|d| {
                (0..4).map(move |m| LeaveDay {
                    date: format!("2026-11-{d:02}"),
                    discord_user_id: m.to_string(),
                    name: format!("Member{m}"),
                    reason: Reason::Leave,
                })
            })
            .collect();
        let text = format_leave_list(&rows, "2026-11-01", "2026-11-30");
        assert!(text.len() > 2000);
        let chunks = status::split_into_messages(&text, 2000);
        assert!(chunks.len() > 1);
        assert!(chunks.iter().all(|c| c.chars().count() <= 2000));
        let joined = chunks.join("\n");
        for line in text.lines() {
            assert!(joined.contains(line), "missing {line}");
        }
    }

    #[test]
    fn leave_list_formats_one_line_per_day() {
        let rows = vec![LeaveDay {
            date: "2026-11-20".into(),
            discord_user_id: "1".into(),
            name: "Bima".into(),
            reason: Reason::Sick,
        }];
        assert_eq!(
            format_leave_list(&rows, "2026-11-01", "2026-11-30"),
            "🏖️ **Leave 2026-11-01 to 2026-11-30**\n• Nov 20 · Bima · Sick"
        );
        assert_eq!(
            format_leave_list(&[], "2026-11-01", "2026-11-30"),
            "No leave between 2026-11-01 and 2026-11-30."
        );
    }

    #[test]
    fn remind_kind_parses_known_values_only() {
        assert!(matches!(RemindKind::parse("todo"), Some(RemindKind::Todo)));
        assert!(matches!(
            RemindKind::parse("progress"),
            Some(RemindKind::Progress)
        ));
        assert!(RemindKind::parse("").is_none());
        assert!(RemindKind::parse("TODO").is_none());
        assert!(RemindKind::parse("nope").is_none());
    }

    #[test]
    fn skip_meeting_message_is_plain_and_closes_warmly() {
        assert!(!SKIP_MEETING_MESSAGE.contains('—'));
        assert!(!SKIP_MEETING_MESSAGE.contains("<@"));
        assert!(SKIP_MEETING_MESSAGE.contains("No meeting today"));
        assert!(SKIP_MEETING_MESSAGE.contains("enjoy the rest of your day"));
    }

    #[test]
    fn reminder_text_mentions_the_user_and_the_right_command() {
        let todo = RemindKind::Todo.reminder_text("123");
        assert!(todo.contains("<@123>"));
        assert!(todo.contains("/todo"));

        let progress = RemindKind::Progress.reminder_text("456");
        assert!(progress.contains("<@456>"));
        assert!(progress.contains("/progress"));
    }

    #[test]
    fn no_pending_note_on_a_holiday() {
        const DAY: &str = "2026-12-24"; // a Thursday
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.keep().join("d.sqlite3")).unwrap();
        conn.execute(
            "INSERT INTO members (discord_user_id, name, role, is_lead) VALUES ('1', 'A', 'senior', 0)",
            [],
        )
        .unwrap();
        let content = || {
            build_performance(&conn, DAY, DAY, DAY, None, t("16:00"), false)
                .unwrap()
                .unwrap()
                .0
        };
        assert!(content().contains("haven't been recorded yet"));
        crate::holidays::add(&conn, "H", DAY, None)
            .unwrap()
            .unwrap();
        assert!(!content().contains("haven't been recorded yet"));
    }

    fn h(id: i64, name: &str, start: &str, end: &str) -> Holiday {
        Holiday {
            id,
            name: name.into(),
            start_date: start.into(),
            end_date: end.into(),
        }
    }

    #[test]
    fn holiday_suggestions_put_upcoming_first_and_show_the_year() {
        let all = vec![
            h(1, "Christmas", "2025-12-25", "2025-12-25"),
            h(2, "Lebaran", "2026-03-20", "2026-03-24"),
            h(3, "Christmas", "2026-12-25", "2026-12-25"),
            h(4, "Lebaran", "2027-03-09", "2027-03-12"),
        ];
        let ids = |partial| -> Vec<String> {
            holiday_suggestions(all.clone(), "2026-12-25", partial)
                .into_iter()
                .map(|(_, id)| id)
                .collect()
        };
        assert_eq!(ids(""), ["id:3", "id:4", "id:2", "id:1"]); // soonest upcoming, then most recent past
        assert_eq!(ids("christ"), ["id:3", "id:1"]);
        assert_eq!(ids("2027"), ["id:4"]);
        let top = &holiday_suggestions(all.clone(), "2026-12-25", "")[0];
        assert_eq!(top.0, "2026-12-25 · Christmas");
        let many = (0..30)
            .map(|i| h(i, "X", "2027-01-01", "2027-01-01"))
            .collect();
        assert_eq!(holiday_suggestions(many, "2026-12-25", "").len(), 25);
    }

    #[test]
    fn holiday_list_formats_one_line_per_holiday() {
        let rows = [
            h(1, "Lebaran", "2027-03-09", "2027-03-12"),
            h(2, "Christmas", "2027-12-25", "2027-12-25"),
        ];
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

    #[test]
    fn a_holiday_that_was_typed_rather_than_picked_gets_a_clear_reply() {
        let conn = {
            let dir = tempfile::tempdir().unwrap();
            crate::db::open(&dir.keep().join("d.sqlite3")).unwrap()
        };
        let run = |sub, picked| {
            let given = HolidayOptions {
                picked: Some(picked),
                name: Some("Y"),
                start: None,
                end: None,
            };
            holiday_reply(&conn, sub, &given, "2026-12-25", false).unwrap()
        };
        let added = holidays::add(&conn, "X", "2026-12-25", None)
            .unwrap()
            .unwrap();
        // A bare number must not be taken for whichever holiday has that id.
        let bare_id = added.id.to_string();
        for sub in ["edit", "remove"] {
            for typed in ["Christmas", bare_id.as_str()] {
                assert_eq!(run(sub, typed), "⚠️ Pick a holiday from the suggestions.");
            }
        }
        let id = format!("id:{}", added.id);
        assert_eq!(run("edit", &id), "✅ Holiday updated: Y (2026-12-25).");
        let removed = run("remove", &id);
        assert!(
            removed.starts_with(
                "✅ Holiday removed: Y (2026-12-25).\nℹ️ Today is a working day again"
            ),
            "{removed}"
        );
        assert_eq!(run("remove", &id), "⚠️ That holiday no longer exists.");
    }
}
