# Team-wide holidays (`/team holiday`)

Closes oxGrad/dispatchd#35. Size: small change.

## Why

On a public holiday the lead has to run `/team leave add` once per member.
Otherwise the bot pings everyone and records the whole team as missed,
which feeds `/team performance`. The workaround also inflates the Leave
column, and the bot still creates the thread and @mentions people on leave.

## Goals

- One command marks a named holiday, one day or several, for the whole team.
- The bot is completely silent on a holiday.
- A holiday never counts against anyone, and never counts as leave.

Non-goals: importing public holiday calendars, recurring holidays,
per-member or half-day holidays, announcing the holiday in Discord.

## Approaches

1. **One record per holiday: name, start, end (picked).** Rename or extend
   is one update; every reader asks "is this date in a holiday?". Needs a
   new table.
2. One record per date, like `member_leave`. Slightly simpler lookups, but
   `edit` has to regroup and rewrite rows.
3. A "holiday" `member_leave` row per member. Most reuse, but overwrites
   personal leave, misses later joiners, and still needs a separate check
   to silence the ticker.

## Commands

Tech lead only (`members::is_active_lead`), ephemeral, a subcommand group
next to `leave`.

| Command | Options |
|---|---|
| `/team holiday add` | `name` and `start` required, `end` optional |
| `/team holiday edit` | `holiday` required (autocomplete), then any of `name`, `start`, `end` |
| `/team holiday remove` | `holiday` required (autocomplete) |
| `/team holiday list` | `start`, `end` optional; default is this calendar year |

- `start` alone means a one-day holiday. Both dates are inclusive.
- Past, present and future dates are all allowed.
- An overlap with an existing holiday is refused, on `add` and `edit`; the
  reply names the existing one.
- `list` prints one line per holiday that touches the range:
  `• Dec 25 · Christmas`, `• Mar 9 to Mar 12 · Lebaran`.

## Behaviour

- **Ticker:** on a holiday `tick` returns early, exactly as it does on a
  weekend: no thread, reminders, cut-off alerts, follow-ups, summary, thread
  sync or miss recording. The uptime heartbeat and GitHub sync keep running.
  `/todo` and `/progress` still save and show in `/recap`.
- **`backfill_missed`:** skips holidays.
- **`/team performance`:** holidays are removed from Expected days, so
  misses on them disappear from the Missed columns and On time. The report
  header lists the holidays in the range.
- **Holiday beats leave:** a leave or sick day on a holiday isn't counted or
  listed in `/team performance`. The leave row stays, so it counts again if
  the holiday is removed.
- **Nothing is deleted:** `missed_submissions` rows are hidden when read,
  not cleared as #35 suggested. The visible result is the same, and removing
  a mistaken holiday restores the original results.
- **Removing today's holiday** restarts the day: reminders already due go
  out on the next tick and today's normal cut-offs apply. The reply says so.
  The same goes for an edit that moves a holiday off today.
- **Adding today as a holiday** silences the rest of the day. Messages
  already posted stay.

## Calls made while writing this

- `edit` with only `start` moves a one-day holiday to that day. On a longer
  holiday it changes just the start. An end before the start is refused.
- `name` is trimmed, must not be empty, and is at most 80 characters, so it
  fits an autocomplete choice together with its dates.
- A holiday is at most 60 days, the cap `resolve_day_or_range` already has.
- Autocomplete lists upcoming holidays first, then recent ones, filtered by
  the typed text, at most 25 (Discord's limit).
- Weekends inside a holiday need no special handling.
- The "today isn't recorded yet" note in `/team performance` is dropped on
  a holiday, since nothing will be recorded.
- If a database error prevents the holiday check, the tick is skipped and
  retried on the next one. A late reminder beats pinging people on a holiday.

## Known limits

- `carryover.lookback_days` still counts calendar days, so after a holiday
  longer than that (default 7) older unfinished todos are no longer offered.
- A removed past holiday stays unrecorded, except that a restart within 14
  days backfills it if anyone submitted that day. That is the normal rule
  for an unrecorded working day.

## Where it goes

- Migration `0010`: `holidays (id, name, start_date, end_date)`; the two
  table lists in `src/db/mod.rs` tests.
- New `src/holidays.rs`: serenity-free DB logic, unit-tested against a real
  file like `leave.rs`.
- `src/discord/team.rs` and `mod.rs`: command group, dispatch, autocomplete.
- `src/discord/ticker.rs`, `src/followups.rs`, `src/performance.rs`: the
  checks above.
- Docs: `/help`, `docs/user-guide.md`, `CLAUDE.md`.

## Testing

Unit tests cover add/edit/remove/list, overlap refusal, the one-day move,
the backfill skip, and performance (Expected, hidden misses, holiday over
leave, restore on removal). The Discord side needs one live check of all
four subcommands, plus a tick on a holiday.
