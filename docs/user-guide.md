# Using dispatchd

A quick guide for team members to the daily standup ritual dispatchd runs
in Discord. (If you're setting up the bot itself rather than just using
it, see `docs/discord-setup.md` instead.)

## The daily ritual

Every weekday (unless the tech lead has enabled weekend runs), dispatchd
posts into a "Standup: YYYY-MM-DD" thread in the team's standup channel:

1. **Thread opens** (7:00 by default) - the day's thread is created
   quietly, before the morning ping. You can already submit `/todo` at
   this point; see "Your submissions show up in the thread" below.
2. **Morning** (9:00 by default) - everyone gets pinged in that thread and
   prompted to submit their todo(s) for the day.
3. **Afternoon** (15:00 by default) - a reminder to post progress against
   what you said you'd do.
4. **Pre-meeting ping** (5 minutes before the meeting by default, so 15:55
   for a 16:00 meeting) - `@mentions` everyone that the daily meeting is
   about to start. The meeting happens by default; the tech lead can cancel
   it for the day with `/team skip-meeting` (see below), which posts a "no
   meeting today" note and suppresses this ping if it hasn't fired yet.
5. **Day progress summary** (16:00 by default - the same moment the meeting
   starts, unless you've changed one of the two times) - a short message
   with a `.md` file attached, containing a full-detail, column-aligned
   table of the day's todos and progress (same format as `/recap`, one
   day instead of a range) is posted into the thread. This fires on the
   clock, not once everyone's actually submitted - a still-open todo just
   shows as "no report yet" in the table. Right after it, a separate
   message `@mentions` anyone who submitted neither a
   todo nor a progress update today at all - skipped entirely if nobody
   qualifies. Either way, today's misses (per-member, `/todo` and
   `/progress` tracked independently) are recorded permanently, so the
   tech lead can review any date range later with `/team performance` (see below).
   With the [GitHub integration](github-setup.md) on, the message also
   gets a one-line team total (`GitHub: 3 PRs merged · 1 sub-issue closed
   (D.P.1.2) · 4 reviews`, no names), and the attachment gains a `SOW` and
   a `GitHub` column plus two sections: **GitHub work not on a todo** (PRs
   merged/opened and issues opened/closed today by a member, that no todo
   covers) and **Code reviews** (who reviewed which PRs today).

If you miss a step, dispatchd nags you with an `@mention` in the thread a
while after each of the two prompts above (default 30 minutes) - once per
person per day, not on every tick. The exact times and delays are
configurable per team, so treat the above as defaults, not guarantees.

### Cut-offs, alerts and the downtime waiver

Submitting late counts as missing. The morning ping opens with the standing
rules, including two deadlines (defaults shown, both configurable):

- **`/todo` cut-off, 11:00** - a todo submitted after this counts as a
  missed `/todo`.
- **`/progress` cut-off, 15:50** - every todo submitted before this needs
  at least one `/progress` report submitted before it, or it counts as a
  missed `/progress`.

`/todo` and `/progress` are tracked independently; one doesn't cover the
other. When a cut-off passes, dispatchd posts an alert in the thread that
`@mentions` everyone still missing it, and says the miss has been recorded.
Submitting afterwards doesn't undo the miss, but the work still shows up
as normal.

Each cut-off has its own downtime window. If the bot was offline at any
point between the morning ping and the `/todo` cut-off (09:00 to 11:00 by
default), the `/todo` cut-off is **waived** for the day; if it was offline
between the afternoon reminder and the `/progress` cut-off (15:00 to 15:50
by default), the `/progress` cut-off is waived. Morning downtime doesn't
waive `/progress`. A waived cut-off marks nobody as missing, and the thread
gets a notice with no mentions asking everyone to submit anyway. A short
restart doesn't trigger this: only a gap longer than about two ticker
intervals does. The tech lead can mark a member on leave or sick for a
day with `/team leave` (see below), which stops the nags and records no
miss for those days, or a day off for everyone with `/team holiday`, which
keeps the bot silent that day.

All of this happens automatically - you don't run any command to make the
thread or reminders appear. You only need the commands below to actually
submit your own todos and progress.

### Your submissions show up in the thread

`/todo`'s and `/progress`'s own replies are private (see "ephemeral" below)
- but what you submitted still shows up for everyone, because dispatchd
separately posts it into today's thread on its own, usually within a
minute or two (however often the ticker checks, which is configurable).
So after you run `/todo add`, expect to see something like:
```
📋 <@you> added a todo: **Write tests**
```
show up publicly a little after your private confirmation. An SOW ref
(see `/todo` below) is appended to the header - `` **Write tests** [M1D2] ``
- and any Notes you added show up as a quoted line below it:
```
📋 <@you> added a todo: **Write tests** [M1D2]
> _start with the parser, then the encoder_
```
Same idea for `/progress add` (which never shows the SOW ref, even if the
todo it's against has one) - the Progress writeup, and the Blocker if you
set one, follow as quoted lines:
```
✅ <@you> progress on **Write tests**: Done
> all the unit tests pass now
```
This is a one-way sync, not a live view - editing a todo or a progress
report (or deleting a todo) after it's already been posted to the thread
doesn't change or remove that post.

## `/todo` - your task list for the day

- **`/todo add`** - opens a form: **Task** (required, short), **Notes**
  (optional, longer), and **SOW Ref** (optional, short) - a free-text tag
  cross-referencing your scope-of-work document, e.g. `M1D2` for
  milestone 1, deliverable 2, or just `M1` when only the milestone
  applies. It's purely informational - dispatchd doesn't validate it
  against anything. Submit the form once per todo - call `/todo add`
  again for a second todo, a third, etc. There's no single "todo list"
  input; each todo is its own submission.
- **`/todo list`** - shows today's todos with their ids, and their SOW
  ref if one was set, e.g.:
  ```
  **Today's todos:**
  `12` Write tests [M1D2]
  `13` Ship the release
  ```
  Use this when you need an id for `edit`/`delete` below.
  Still-open todos from earlier days appear below this in a read-only
  **Not carried over yet** section - see "Carrying work over" below.
- **`/todo edit id:<...>`** - the `id` field autocompletes over today's
  todos as you type (pick from the suggestions rather than typing a
  number by hand). Opens the same form as `add`, pre-filled with the
  current Task/Notes/SOW Ref, so you can fix a typo, add detail, or tag
  it after the fact.
- **`/todo delete id:<...>`** - same autocomplete. Deletes it immediately
  (no confirmation prompt) and echoes back what was deleted, so double
  check the reply if you're not sure you picked the right one. If you've
  already posted a `/progress` report against that todo, delete is
  blocked - edit it instead, or just leave it as-is.
- **`/todo help`** - a quick in-Discord reminder of the above.

## `/progress` - report progress against a todo

- **`/progress add task:<...> status:<...>`** - two options, then a form:
  - **`task`** - autocompletes over today's todos that don't have a
    progress report yet. Pick one, or ignore the suggestions and type
    something else entirely for unplanned/ad-hoc work that wasn't on your
    todo list (e.g. "Fixed a prod outage"). Only today's todos are
    offered - carry an older one over first with `/todo add carryover:`.
  - **`status`** - Done / In Progress / Blocked, pick from the dropdown.

  That opens a form with **Progress** (required - what actually happened)
  and **Blocker** (optional - fill this in if you picked Blocked).

  Posting progress against a given todo more than once is fine - if you
  reported Blocked earlier and you're now Done, just run `/progress add`
  against the same task again. Both reports are kept, so the tech lead
  sees the progression. To *correct* a report rather than add to it, use
  `/progress edit`.

- **`/progress edit report:<...> [status:<...>]`** - the `report` field
  autocompletes over today's own progress reports (shown as
  `Task — Status`). Opens the same form pre-filled with what you
  reported, so you can fix a mistake. `status` is optional here - leave
  it off to keep the current status, or set it to change it. This edits
  the existing report in place; it does **not** post a fresh message to
  the standup thread (the thread keeps whatever was synced originally).

- **`/progress list`** - your progress reports for today, with their ids:
  ```
  **Today's progress reports:**
  `41` ✅ Write tests — all the unit tests pass now
  `42` ⛔ Fix prod outage — rolled back the deploy (blocker: waiting on ops)
  ```

- **`/progress help`** - a quick in-Discord reminder of the above.

Your private confirmation reads back exactly what was recorded - the
`Blocker:` line is always shown, `none` when you left it blank.

Example - reporting against something on your todo list:
```
/progress add task:"Write tests" status:Done
  → Progress: "Finished all the unit tests, all green"
  → Blocker: (left blank)
  → ✅ Progress saved: Write tests
     Status: Done
     Progress: Finished all the unit tests, all green
     Blocker: none
```

Example - unplanned work, nothing on your todo list matched:
```
/progress add task:"Fixed a prod outage" status:Blocked
  → Progress: "Rolled back the bad deploy"
  → Blocker: "waiting on ops to confirm root cause"
  → ✅ Progress saved: Fixed a prod outage
     Status: Blocked
     Progress: Rolled back the bad deploy
     Blocker: waiting on ops to confirm root cause
```

## Carrying work over

A todo you don't finish doesn't vanish at midnight, but it doesn't move
to the next day by itself either: you carry it over explicitly. A todo
from the last 7 days with no **Done** report and not yet carried is a
candidate (the tech lead can change the window in `config.toml`, or set
it to `0` to switch this off):

- **`/todo add carryover:<...>`** autocompletes over your candidates,
  marked `· from <date>`. Picking one opens the add form prefilled with
  its task, notes and SOW ref - edit if you like and submit, and today's
  todo is created, linked to the original. A todo can be carried over
  only once; deleting the carried copy makes the original a candidate
  again.
- **`/progress add`** lists today's todos only, so carry an older todo
  over first, then report against today's copy.
- **`/todo list`** shows candidates in a read-only **Not carried over
  yet** block below today's todos. You can't `edit` or `delete` them.
- The tech lead sees them in **`/team status`** (a `+N to carry` marker on
  your line) and **`/team report`** (a **Not carried over yet** block per
  person, showing each todo's latest status). Once you carry a todo it
  leaves these lists and counts as one of today's todos.

Carry-over is per-person and only ever looks at your own todos.

## `/team status` - tech lead only

Shows one line per team member: how many of today's todos have a matching
progress report, e.g. `✅ Alice - 3/3 updated`, `⚠️ Budi - 1/2 updated`,
`❌ Citra - no todo posted`. If any of that member's todos were tagged
with an SOW ref, the unique refs are appended, e.g. `✅ Alice - 3/3
updated (M1D1, M1D2, M2)` - handy for the tech lead to see which
milestones/deliverables got touched today without opening `/todo list`
for each person. If a member has unfinished todos carried over from the
last few days that they haven't carried over yet, their line ends with
`+N to carry` (or reads `❌ ... - no todo posted (N to carry)` when they
haven't posted anything today - an uncarried todo isn't today's `/todo`). Everyone else gets
an "restricted to the tech lead" reply if they try it - it's not meant as
a general team overview. A member with `role = "viewer"` also passes this
check (see below), so `/team status` and `/team report` aren't strictly
tech-lead-only - just restricted to `lead`/`viewer`.

## `/team report` - tech lead only

The full picture in one message: every member's todos for today, each with
its notes, SOW ref, and the progress report(s) filed against it, plus any
unplanned work. Long reports are split across follow-up messages (Discord
caps a message at 2000 characters). Ephemeral - only you see it.

Any unfinished todos from earlier days that haven't been carried over yet
(still open, no Done report) appear in a **Not carried over yet** block at
the end of each member's section, with their latest status.

## `/team github` - tech lead only

Needs the [GitHub integration](github-setup.md). `/team github
start:<date> end:<date>` (same dates as `/recap`, so no dates = today)
shows the team's GitHub totals, then one line per member: PRs merged,
PRs opened and still open, sub-issues closed (with their SOW refs),
issues opened, and PRs reviewed. For a single day each count lists the
items (`2 PRs merged (api#210, api#224)`); for a range it's counts only.
Credit always goes to the PR's **author** - never to whoever clicked
merge - and a sub-issue closed by a PR is credited to that PR's author
(to its assignees if it was closed by hand). A member without a
`github_user` shows "no GitHub account linked"; one added since the last
sync shows "not resolved yet". Ephemeral, split across messages when
long. Same `lead`/`viewer` gate as `/team status`.

## `/team remind` - tech lead only

`/team remind member:<name> kind:<todo|progress>` posts a reminder that
mentions the chosen member in today's standup thread, asking them to
submit a `/todo` or a `/progress` update. It's separate from the
automated follow-up nags - sending one by hand doesn't stop the scheduled
one, and vice versa. If today's thread hasn't been created yet, the bot
tells you so and posts nothing. Unlike `/team status`/`report`, this one
stays strictly `role = "lead"` - a `viewer` gets "restricted to the tech
lead" here, since nudging a member isn't a view-only action.

## `/team leave` - tech lead only

`/team leave add member:<name> reason:<leave|sick> [start] [end]` marks
working days as leave or sick: the member isn't reminded or nagged and the
day isn't recorded as a miss (changing leave for an already-recorded day
re-derives that member's misses). Dates work like `/recap` (none = today,
one = that day); weekends are skipped unless the ritual runs on weekends.
`/team leave remove member:<name> [start] [end]` clears them, and
`/team leave list [start] [end]` shows leave days (default: this month,
up to 366 days). Viewers and non-roster users can't be marked. Replies are
ephemeral.

## `/team holiday` - tech lead only

Marks days off for the whole team, so nobody needs their own
`/team leave`:

- `/team holiday add name:<name> start:<date> [end:<date>]` - `start` alone
  is a one-day holiday; add `end` for a longer one (up to 60 days). Holidays
  can't overlap.
- `/team holiday edit holiday:<pick> [name] [start] [end]` - changes only
  what you fill in. A new `start` alone moves a one-day holiday.
- `/team holiday remove holiday:<pick>`
- `/team holiday list [start] [end]` - default: this year.

On a holiday the bot posts nothing: no thread, reminders, cut-off alerts or
day summary, and no misses are recorded. `/todo` and `/progress` still work
and show up in `/recap`. In `/team performance` a holiday isn't an expected
day, and leave on it isn't counted as leave.

You can add a holiday after the fact: misses already recorded that day stop
counting, and count again if you remove it. Removing today's holiday starts
the day again: reminders already due go out at once and today's cut-offs
apply. Replies are ephemeral.

## `/team skip-meeting` - tech lead only

Cancels today's meeting. Posts a fixed note into the standup thread -
*"No meeting today. I've reviewed everyone's progress and I'm all caught
up..."* - with no `@mentions`, and marks the automated pre-meeting ping as
sent so it won't also fire. Running it a second time the same day just
tells you it's already skipped. Needs today's thread to exist. Same
`role = "lead"`-only gate as `/team remind` - a `viewer` can't cancel the
meeting.

## `/recap` and `/recap-biweekly` - tech lead only

`/recap start:<date> end:<date>` replies with a short message and a
`.md` file attached, containing one column-aligned table per day in the
range - each row a todo (or an "(unplanned)" ad-hoc update) with its
latest status, progress, and blocker - the same detail `/team report`
shows for today, but across as many days back as you need. Both dates
are optional:

| `start` | `end` | Covers |
|---|---|---|
| — | — | today |
| set | — | just that day |
| — | set | just that day |
| set | set | `start` to `end`, inclusive (at most 60 days) |

`/recap-biweekly` takes no options and covers the 14 days ending
yesterday (run on Oct 1, that's Sep 17 to Sep 30) - today is left out
since it's still in progress. That's the one to run for the biweekly
recap. Days with no activity at all are left out rather than shown
empty. It's an attachment rather than chat text so a long
range's table isn't squeezed into (or split across) Discord's
2000-character message limit, and so the columns actually line up.

With the [GitHub integration](github-setup.md) on, both commands produce
the stakeholder report instead: a **Deliverables** table (one row per SOW
deliverable with activity in the range: sub-issues closed out of total as
of `end`, `(+N)` closed within the range, PRs merged, todos done), then a
section per deliverable listing its sub-issues by state (blocked, not
started, in progress, closed) with their PRs and last activity. Work not
linked to any deliverable gets its own row. **It has no names in it**, so
it can go to stakeholders as is. Both commands take an optional
`include_member_detail` (default off): turn it on to append the per-day
tables (standup, GitHub work not on a todo, code reviews) with names, for
your own use.

## `/team performance` - tech lead only

`/team performance start:<date> end:<date>` is the per-member review for a
period: no dates = this month, one date = just that day, both = the range
(up to a year). For a whole past month, use `month:` instead: it suggests
the last 3 months by name, or type any month as `YYYY-MM` (the current
month runs to today). `month:` can't be combined with `start:`/`end:`.
The reply is a short message with a `.md` file attached, holding:

- **Standup discipline** - per member: days expected (working days the bot
  recorded, minus holidays, leave and sick days), leave and sick day counts, missed
  `/todo` and missed `/progress` counts, and the share of expected days
  submitted on time. Misses follow the cut-off rules above, and a day whose
  cut-off was waived for downtime is not counted against anyone.
- **Output** - tasks, how many were done, and days spent blocked; with the
  [GitHub integration](github-setup.md) on, also PRs merged and open,
  reviews and sub-issues closed.
- A per-member list of the exact dates behind each count.

A day only counts as expected once the bot has taken its end-of-day
snapshot (at `day_summary_time`), so if the range includes today and that
hasn't happened yet, the reply says so. If the range starts before the
cut-offs were introduced, the file notes that earlier misses were judged by
the old end-of-day rule.

## View-only access - the `viewer` role

A member with `role = "viewer"` in `members.toml` passes the same
`/team status`/`/team report` check as `lead` - full visibility into the
team's progress - but isn't a participant: they're never pinged by the
automated `/todo`/`/progress` reminders or nagged by the follow-up checks
for not submitting either, and `/team remind`/`/team skip-meeting` stay
off-limits to them. Meant for someone (e.g. a manager) who wants to watch
the team's standup activity without being treated as a team member
themselves.

## Bot operator - the `is_admin` flag

A member with `is_admin = true` in `members.toml` gets the `/admin`
command group, for whoever operates the bot's host - hidden from everyone
else. It's set independently of `role`, so it doesn't grant `/team`
access on its own; give them `role = "lead"` (or `"viewer"`, see below)
too if they need both.

### `/admin status` - admin only

Ephemeral. The same systemd + Discord health `dispatchd status` prints on
the host (unit installed / enabled / active, whether the upgrade helper
is installed, Discord round-trip latency), plus a version line: the
running version against the latest GitHub release -
`0.5.0 (up to date)` or `0.5.0 - update available: 0.6.0`. Each part
degrades on its own if something can't be reached (e.g. `latest unknown`
when GitHub is unreachable) rather than failing the whole reply.

### `/admin upgrade [version] [restart]` - admin only

Upgrades dispatchd to the latest release, or to the `version` tag you pin
(which may be older, to downgrade). `restart` defaults to true.

The bot runs unprivileged, so it hands the actual work to a root systemd
helper installed by `sudo dispatchd service install`. You watch per-step
progress in the ephemeral reply:

```
**Upgrade progress**
✓ checking for updates
✓ latest is 0.6.0 (current 0.5.0)
✓ downloading dispatchd-aarch64-unknown-linux-musl.tar.gz
✓ checksum verified
✓ binary swapped
↻ Restarting dispatchd now — the new instance will confirm in this channel.
```

A successful upgrade restarts the bot, so the **freshly-started instance**
posts a public confirmation into the channel you ran the command in:

```
✅ dispatchd upgraded v0.5.0 → v0.6.0 (requested by @you).
```

**If that confirmation never appears** after "Restarting dispatchd now",
the upgrade did not complete - check `journalctl -u dispatchd-upgrade` on
the host.

Guards: if `/admin upgrade` replies that the helper isn't installed, run
`sudo dispatchd service install` on the host once, then `sudo systemctl
restart dispatchd` (the restart is what creates the bot's
`/run/dispatchd` runtime directory - `service install` alone doesn't).
This is also needed on any deployment that predates this feature. If an
upgrade is already running, it refuses a second one.

### `/admin help` - admin only

Ephemeral. A quick in-Discord reminder of the `/admin` subcommands above.

## `/help` and `/ping`

`/help` lists every command in one place; `/ping` just confirms dispatchd
is online and responding.

## A few things worth knowing

- Every reply from dispatchd is **ephemeral** - only you see it, even in
  a busy thread. Nobody else sees your `/todo` or `/progress` confirmations
  (or your mistakes) - what they do see is the separate public post
  dispatchd makes into the thread shortly after (see above).
- Todos and progress reports are scoped to **today** (in the team's
  configured timezone) - a fresh thread starts each day and you can only
  edit today's todos. Unfinished todos from earlier days still *show up*
  (read-only in `/todo list`, pickable in `/progress add`) - see
  "Carrying work over" above.
- Everything you submit is retained for the tech lead's biweekly recap -
  there's no "delete my history," only deleting an individual todo before
  it's been reported against (see `/todo delete` above).
