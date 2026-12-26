# Taskline

A local, keyboard-driven task planner for the terminal. Add tasks, plan a start and end, estimate a duration, and repeat work on a schedule. Tasks can also have notes, a list, tags, and a priority.

## Run

Requires Rust 1.89+ and an interactive terminal. From this repository:

```sh
cargo run --release --locked
```

To install the `taskline` command:

```sh
cargo install --path . --locked
taskline
```

## Shortcuts

| Key | Action |
|---|---|
| `a`, `e` | Add or edit a task. In the editor, `Tab` moves fields and `Enter` saves. |
| `↑` / `↓`, `j` / `k` | Move through tasks. |
| `Enter` | Read the selected task. |
| `Space` | Complete, advance a recurring task, or reopen a completed task. |
| `d` | Remove the selected task after confirmation. |
| `1`–`5`, `Tab` | Switch between Open, Today, Upcoming, Done, and All. |
| `/`, `l` | Search tasks or filter by exact list name. `Esc` clears both filters. |
| `i`, `o` | Import or export a JSON file. |
| `?`, `q` | Show help or quit. |

Use local dates as `YYYY-MM-DD HH:MM`, `YYYY-MM-DD`, `today`, or `tomorrow`. A date without a time starts at `00:00` or ends at `23:59`. The agenda groups overdue work, today's tasks, upcoming work, and tasks without dates. Wide terminals show a live task preview. Duration is an optional estimate in minutes; without an estimate, Taskline displays the scheduled span when both dates are set.

Repeat rules accept `daily`, `weekly`, `monthly`, `yearly`, or an interval like `2 weeks`. Completing one occurrence advances the schedule by exactly one interval, even if it is overdue. Monthly and yearly repeats fall back to the last day of a shorter month and return to the original day when possible.

## Data and backups

Taskline saves changes immediately to `$XDG_DATA_HOME/taskline/tasks.json`, or `~/.local/share/taskline/tasks.json`. To use another file, put `--data FILE` before the command.

```sh
taskline export ~/taskline-backup.json
taskline --data ~/restored-tasks.json import ~/taskline-backup.json
```

Close the TUI before running import or export on the same task file. Export creates a new file without overwriting an existing one. Import adds tasks by ID and keeps any already in the destination. Import into a new data file to restore a snapshot exactly. The JSON format is Taskline's own backup format.

## Desktop reminders on Linux

Taskline can send a desktop notification when an open task starts and when it is due, even with the TUI closed. This requires `notify-send`, a desktop notification service, and a systemd user session. From the repository:

```sh
cargo install --path . --locked --root "$HOME/.local"
install -Dm644 systemd/taskline-reminders.service "${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/taskline-reminders.service"
install -Dm644 systemd/taskline-reminders.timer "${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/taskline-reminders.timer"
systemctl --user daemon-reload
systemctl --user enable --now taskline-reminders.timer
```

The timer checks the default task file once per minute. Alerts up to 15 minutes old can still be sent after an interruption. Completed tasks are skipped; a recurring task's new occurrence gets its own alerts. To check a different task file manually, run `taskline --data FILE notify`. Disable automatic reminders with `systemctl --user disable --now taskline-reminders.timer`.
