use crate::tasks::{DATETIME, Repeat, Store, Task, parse_date};
use chrono::{Local, NaiveDateTime};
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers,
    },
    execute, queue,
    style::{Attribute, Print, SetAttribute},
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use std::{
    io::{self, Stdout, Write},
    path::Path,
    time::Duration,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use uuid::Uuid;

const HELP: &[&str] = &[
    "j/k or Up/Down   Move through tasks",
    "Home/End         First or last task",
    "1 Open   2 Today   3 Upcoming   4 Done   5 All",
    "Tab / Shift+Tab  Switch views",
    "Enter            Read task details",
    "a / e            Add / edit a task",
    "Space            Complete, recur, or reopen",
    "d / Delete       Remove with confirmation",
    "/                Search title, notes, list, and tags",
    "l                Filter by exact list name",
    "Esc              Clear filters or close a screen",
    "i / o            Import / export a JSON file",
    "? / q            Help / quit",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Open,
    Today,
    Upcoming,
    Done,
    All,
}

impl View {
    const ALL: [Self; 5] = [
        Self::Open,
        Self::Today,
        Self::Upcoming,
        Self::Done,
        Self::All,
    ];
    const NAMES: [&str; 5] = ["1 Open", "2 Today", "3 Upcoming", "4 Done", "5 All"];

    fn index(self) -> usize {
        Self::ALL.iter().position(|&view| view == self).unwrap()
    }

    fn includes(self, task: &Task, now: NaiveDateTime) -> bool {
        let today = now.date();
        let start = task.start.or(task.end).map(|date| date.date());
        match self {
            Self::Open => !task.done,
            Self::Today => {
                !task.done
                    && start.is_some_and(|date| date <= today)
                    && (task.end.is_some() || start == Some(today))
            }
            Self::Upcoming => !task.done && start.is_some_and(|date| date > today),
            Self::Done => task.done,
            Self::All => true,
        }
    }
}

#[derive(Default)]
struct Input {
    text: String,
    cursor: usize,
}

impl Input {
    fn new(text: String) -> Self {
        let cursor = text.len();
        Self { text, cursor }
    }

    fn paste(&mut self, text: &str, multiline: bool) {
        for ch in text.replace("\r\n", "\n").chars() {
            match ch {
                '\r' | '\n' if multiline => self.insert('\n'),
                '\r' | '\n' | '\t' => self.insert(' '),
                ch if !ch.is_control() => self.insert(ch),
                _ => {}
            }
        }
    }

    fn insert(&mut self, ch: char) {
        self.text.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
    }

    fn key(&mut self, key: KeyEvent, multiline: bool) {
        let previous = self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(i, _)| i);
        let next = self.text[self.cursor..]
            .chars()
            .next()
            .map(|ch| self.cursor + ch.len_utf8());
        match key.code {
            KeyCode::Left => self.cursor = previous.unwrap_or(self.cursor),
            KeyCode::Right => self.cursor = next.unwrap_or(self.cursor),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.text.len(),
            KeyCode::Backspace => {
                if let Some(previous) = previous {
                    self.text.drain(previous..self.cursor);
                    self.cursor = previous;
                }
            }
            KeyCode::Delete => {
                if let Some(next) = next {
                    self.text.drain(self.cursor..next);
                }
            }
            KeyCode::Char('u') if key.modifiers == KeyModifiers::CONTROL => *self = Self::default(),
            KeyCode::Char('j') if key.modifiers == KeyModifiers::CONTROL && multiline => {
                self.insert('\n')
            }
            KeyCode::Char(ch)
                if !ch.is_control()
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.insert(ch)
            }
            _ => {}
        }
    }
}

const FIELDS: [(&str, &str); 9] = [
    ("Title", "required"),
    ("Notes", "Ctrl+J adds a line break"),
    ("List", "blank means Inbox"),
    ("Tags", "separate tags with commas"),
    ("Priority", "0 none, 1 low, 2 medium, 3 high"),
    ("Start", "YYYY-MM-DD HH:MM, today, or tomorrow"),
    ("End", "YYYY-MM-DD HH:MM; date only means 23:59"),
    ("Duration", "estimate in minutes; optional"),
    ("Repeat", "daily, weekly, monthly, yearly, or e.g. 2 weeks"),
];

struct Editor {
    original: Option<Uuid>,
    inputs: [Input; FIELDS.len()],
    focus: usize,
}

impl Editor {
    fn new(existing: Option<&Task>) -> Self {
        let original = existing.map(|task| task.id);
        let values = if let Some(task) = existing {
            [
                task.title.clone(),
                task.notes.clone(),
                task.list.clone(),
                task.tags.join(", "),
                task.priority.to_string(),
                task.start
                    .map(|date| date.format(DATETIME).to_string())
                    .unwrap_or_default(),
                task.end
                    .map(|date| date.format(DATETIME).to_string())
                    .unwrap_or_default(),
                task.minutes.map(|n| n.to_string()).unwrap_or_default(),
                task.repeat
                    .map(|repeat| repeat.to_string())
                    .unwrap_or_default(),
            ]
        } else {
            Default::default()
        };
        Self {
            original,
            inputs: values.map(Input::new),
            focus: 0,
        }
    }

    fn save(&self, store: &mut Store) -> Result<Uuid, String> {
        let [
            title,
            notes,
            list,
            tags,
            priority,
            start,
            end,
            duration,
            repeat,
        ] = self.inputs.each_ref().map(|input| input.text.trim());
        let mut task = self
            .original
            .and_then(|id| store.tasks().iter().find(|task| task.id == id))
            .cloned()
            .unwrap_or_else(|| Task::new(String::new()));
        task.title = title.into();
        task.notes = notes.into();
        task.list = list.into();
        task.tags = tags
            .split(',')
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned)
            .collect();
        task.priority = if priority.is_empty() {
            0
        } else {
            priority.parse().map_err(|_| "Priority must be 0 to 3")?
        };
        let start = parse_date(start, false).map_err(|error| format!("Start: {error}"))?;
        let end = parse_date(end, true).map_err(|error| format!("End: {error}"))?;
        let repeat = Repeat::parse(repeat)?;
        if (task.end.or(task.start), task.repeat) != (end.or(start), repeat) {
            task.repeat_day = None;
        }
        task.start = start;
        task.end = end;
        task.minutes = if duration.is_empty() {
            None
        } else {
            Some(
                duration
                    .parse()
                    .map_err(|_| "Duration must be a positive number of minutes")?,
            )
        };
        task.repeat = repeat;
        task.validate()?;
        let id = task.id;
        store.update(|tasks| {
            if let Some(existing) = tasks.iter_mut().find(|task| task.id == id) {
                *existing = task;
            } else {
                tasks.push(task);
            }
            Ok(id)
        })
    }
}

enum Prompt {
    Search,
    List,
    Import,
    Export,
}

impl Prompt {
    fn label(&self) -> &'static str {
        match self {
            Self::Search => "Search tasks",
            Self::List => "Filter by list (e.g. Inbox)",
            Self::Import => "Import JSON from file",
            Self::Export => "Export JSON to a new file",
        }
    }
}

enum Screen {
    Browse,
    Edit(Box<Editor>),
    Prompt(Prompt, Input),
    Remove(Uuid),
    Detail(Uuid, usize),
    Help(usize),
}

struct App {
    store: Store,
    screen: Screen,
    view: View,
    cursor: usize,
    search: String,
    list: String,
    status: String,
}

impl App {
    fn visible(&self, now: NaiveDateTime) -> Vec<usize> {
        let search = self.search.to_lowercase();
        let list = self.list.to_lowercase();
        let mut visible: Vec<_> = self
            .store
            .tasks()
            .iter()
            .enumerate()
            .filter(|(_, task)| {
                self.view.includes(task, now)
                    && (list.is_empty() || task.list_name().to_lowercase() == list)
                    && (search.is_empty()
                        || [&task.title[..], &task.notes, task.list_name()]
                            .into_iter()
                            .chain(task.tags.iter().map(String::as_str))
                            .any(|value| value.to_lowercase().contains(&search)))
            })
            .map(|(index, _)| index)
            .collect();
        visible.sort_by_key(|&index| {
            let task = &self.store.tasks()[index];
            let date = task.end.or(task.start);
            (
                task.done,
                date.is_none(),
                date,
                std::cmp::Reverse(task.priority),
                index,
            )
        });
        visible
    }

    fn get(&self, id: Uuid) -> Option<&Task> {
        self.store.tasks().iter().find(|task| task.id == id)
    }

    fn message(&mut self, result: Result<impl Into<String>, impl std::fmt::Display>) {
        self.status = match result {
            Ok(message) => message.into(),
            Err(error) => format!("Error: {error}"),
        };
    }

    fn key(&mut self, key: KeyEvent, visible: &[usize], now: NaiveDateTime) -> bool {
        if key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL {
            return false;
        }
        match &mut self.screen {
            Screen::Edit(editor) => match key.code {
                KeyCode::Esc => {
                    self.screen = Screen::Browse;
                    self.status.clear();
                }
                KeyCode::Tab | KeyCode::Down => editor.focus = (editor.focus + 1) % FIELDS.len(),
                KeyCode::BackTab | KeyCode::Up => {
                    editor.focus = (editor.focus + FIELDS.len() - 1) % FIELDS.len()
                }
                KeyCode::Enter => match editor.save(&mut self.store) {
                    Ok(id) => {
                        self.screen = Screen::Browse;
                        if let Some(index) = self
                            .visible(now)
                            .iter()
                            .position(|&i| self.store.tasks()[i].id == id)
                        {
                            self.cursor = index;
                            self.status = "Task saved".into();
                        } else {
                            self.status = "Task saved outside the current view or filters".into();
                        }
                    }
                    Err(error) => self.message(Err::<String, _>(error)),
                },
                _ => editor.inputs[editor.focus].key(key, editor.focus == 1),
            },
            Screen::Prompt(prompt, input) => match key.code {
                KeyCode::Esc => {
                    self.screen = Screen::Browse;
                    self.status.clear();
                }
                KeyCode::Enter => {
                    let value = input.text.trim();
                    let result = match prompt {
                        Prompt::Search => {
                            self.search = value.into();
                            self.cursor = 0;
                            Ok("Search updated".into())
                        }
                        Prompt::List => {
                            self.list = value.into();
                            self.cursor = 0;
                            Ok("List filter updated".into())
                        }
                        Prompt::Import if !value.is_empty() => {
                            self.store.import(Path::new(value)).map(|(added, skipped)| {
                                format!("Imported {added}; skipped {skipped} existing IDs")
                            })
                        }
                        Prompt::Export if !value.is_empty() => self
                            .store
                            .export(Path::new(value))
                            .map(|_| format!("Exported {} task(s)", self.store.tasks().len())),
                        _ => Err(io::Error::other("Enter a file path")),
                    };
                    if result.is_ok() {
                        self.screen = Screen::Browse;
                    }
                    self.message(result);
                }
                _ => input.key(key, false),
            },
            Screen::Remove(id) => {
                let id = *id;
                match key.code {
                    KeyCode::Char('y' | 'Y') => {
                        let result = self.store.update(|tasks| {
                            tasks.retain(|task| task.id != id);
                            Ok("Task removed")
                        });
                        if result.is_ok() {
                            self.screen = Screen::Browse;
                        }
                        self.message(result);
                    }
                    KeyCode::Esc | KeyCode::Char('n' | 'N') => {
                        self.screen = Screen::Browse;
                        self.status.clear();
                    }
                    _ => {}
                }
            }
            Screen::Help(offset) | Screen::Detail(_, offset) => match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q' | '?') => {
                    self.screen = Screen::Browse
                }
                KeyCode::Down | KeyCode::Char('j') => *offset = offset.saturating_add(1),
                KeyCode::Up | KeyCode::Char('k') => *offset = offset.saturating_sub(1),
                KeyCode::Home => *offset = 0,
                _ => {}
            },
            Screen::Browse => return self.browse(key, visible, now),
        }
        true
    }

    fn browse(&mut self, key: KeyEvent, visible: &[usize], now: NaiveDateTime) -> bool {
        let selected = visible
            .get(self.cursor)
            .map(|&index| &self.store.tasks()[index]);
        let last = visible.len().saturating_sub(1);
        self.status.clear();
        let view = match key.code {
            KeyCode::Tab => Some((self.view.index() + 1) % View::ALL.len()),
            KeyCode::BackTab => Some((self.view.index() + View::ALL.len() - 1) % View::ALL.len()),
            KeyCode::Char(ch @ '1'..='5') => Some(ch as usize - '1' as usize),
            _ => None,
        };
        if let Some(view) = view {
            self.view = View::ALL[view];
            self.cursor = 0;
            return true;
        }
        match key.code {
            KeyCode::Char('q') => return false,
            KeyCode::Esc => {
                self.search.clear();
                self.list.clear();
                self.cursor = 0;
            }
            KeyCode::Up | KeyCode::Char('k') => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.cursor = (self.cursor + 1).min(last),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = last,
            KeyCode::Char('?') => self.screen = Screen::Help(0),
            KeyCode::Char('a') => self.screen = Screen::Edit(Box::new(Editor::new(None))),
            KeyCode::Char('/') => {
                self.screen = Screen::Prompt(Prompt::Search, Input::new(self.search.clone()))
            }
            KeyCode::Char('l') => {
                self.screen = Screen::Prompt(Prompt::List, Input::new(self.list.clone()))
            }
            KeyCode::Char('i') => self.screen = Screen::Prompt(Prompt::Import, Input::default()),
            KeyCode::Char('o') => self.screen = Screen::Prompt(Prompt::Export, Input::default()),
            _ => {
                if let Some(task) = selected {
                    let id = task.id;
                    match key.code {
                        KeyCode::Enter => self.screen = Screen::Detail(id, 0),
                        KeyCode::Char('e') => {
                            self.screen = Screen::Edit(Box::new(Editor::new(Some(task))))
                        }
                        KeyCode::Char('d') | KeyCode::Delete => self.screen = Screen::Remove(id),
                        KeyCode::Char(' ') => {
                            let result = self.store.update(|tasks| {
                                tasks
                                    .iter_mut()
                                    .find(|task| task.id == id)
                                    .ok_or("Task no longer exists")?
                                    .toggle(now)
                            });
                            self.message(result);
                        }
                        _ => {}
                    }
                }
            }
        }
        true
    }
}

struct Area {
    x: u16,
    width: u16,
}

impl Area {
    fn line(&self, out: &mut Stdout, y: u16, text: &str, style: Attribute) -> io::Result<()> {
        let clean = text.replace(char::is_control, " ");
        let text = clip(&clean, self.width.into());
        queue!(
            out,
            MoveTo(self.x, y),
            SetAttribute(style),
            Print(text),
            SetAttribute(Attribute::Reset)
        )
    }

    fn input(&self, out: &mut Stdout, y: u16, label: &str, input: &Input) -> io::Result<()> {
        let capacity = usize::from(self.width.saturating_sub(label.width() as u16 + 1));
        let prefix = input.text[..input.cursor].replace(char::is_control, " ");
        let before = suffix(&prefix, capacity);
        let after = input.text[input.cursor..].replace(char::is_control, " ");
        self.line(out, y, &format!("{label}{before}{after}"), Attribute::Reset)?;
        queue!(
            out,
            MoveTo(self.x + (label.width() + before.width()) as u16, y),
            Show
        )
    }
}

fn clip(text: &str, limit: usize) -> &str {
    let mut columns = 0;
    for (index, ch) in text.char_indices() {
        columns += ch.width().unwrap_or(0);
        if columns > limit {
            return &text[..index];
        }
    }
    text
}

fn suffix(text: &str, limit: usize) -> &str {
    let mut columns = 0;
    for (index, ch) in text.char_indices().rev() {
        columns += ch.width().unwrap_or(0);
        if columns > limit {
            return &text[index + ch.len_utf8()..];
        }
    }
    text
}

fn date_text(date: Option<NaiveDateTime>) -> String {
    date.map(|value| value.format(DATETIME).to_string())
        .unwrap_or_else(|| "-".into())
}

fn details(task: &Task, now: NaiveDateTime) -> Vec<String> {
    let state = if task.done {
        "Done"
    } else if task.overdue(now) {
        "Overdue"
    } else {
        "Open"
    };
    let duration = task
        .minutes
        .map(|minutes| format!("{minutes} min (estimate)"))
        .or_else(|| {
            task.start
                .zip(task.end)
                .map(|(start, end)| format!("{} min (scheduled)", (end - start).num_minutes()))
        })
        .unwrap_or_else(|| "-".into());
    let mut lines = vec![
        task.title.clone(),
        String::new(),
        format!(
            "{state}  |  {}  |  Priority {}",
            task.list_name(),
            task.priority
        ),
        format!("Start     {}", date_text(task.start)),
        format!("End       {}", date_text(task.end)),
        format!("Duration  {duration}"),
        format!(
            "Repeat    {}",
            task.repeat
                .map(|repeat| repeat.to_string())
                .unwrap_or_else(|| "-".into())
        ),
        format!(
            "Tags      {}",
            if task.tags.is_empty() {
                "-".into()
            } else {
                task.tags.join(", ")
            }
        ),
    ];
    if task.last_completed.is_some() {
        lines.push(format!("Last done {}", date_text(task.last_completed)));
    }
    if !task.notes.is_empty() {
        lines.extend([String::new(), "Notes".into()]);
        lines.extend(task.notes.lines().map(str::to_owned));
    }
    lines
}

fn show_lines(
    out: &mut Stdout,
    area: &Area,
    lines: &[String],
    offset: &mut usize,
    rows: u16,
) -> io::Result<()> {
    let mut wrapped = Vec::new();
    for line in lines {
        let mut rest = line.as_str();
        loop {
            let head = clip(rest, area.width.into());
            wrapped.push(head);
            rest = &rest[head.len()..];
            if rest.is_empty() {
                break;
            }
        }
    }
    *offset = (*offset).min(wrapped.len().saturating_sub(rows.into()));
    for (row, line) in wrapped
        .into_iter()
        .skip(*offset)
        .take(rows.into())
        .enumerate()
    {
        area.line(
            out,
            2 + row as u16,
            line,
            if row == 0 && *offset == 0 {
                Attribute::Bold
            } else {
                Attribute::Reset
            },
        )?;
    }
    Ok(())
}

fn draw_browse(
    app: &App,
    out: &mut Stdout,
    width: u16,
    height: u16,
    visible: &[usize],
    now: NaiveDateTime,
) -> io::Result<()> {
    let wide = width >= 90;
    let list = Area {
        x: 0,
        width: if wide { width * 3 / 5 } else { width },
    };
    let full = Area { x: 0, width };
    let mut tabs = String::new();
    for (index, name) in View::NAMES.iter().enumerate() {
        if index == app.view.index() {
            tabs.push_str(&format!("[{name}] "));
        } else {
            tabs.push_str(&format!("{name} "));
        }
    }
    if tabs.width() > width.into() {
        tabs = format!("[{}]  Tab: views", View::NAMES[app.view.index()]);
    }
    full.line(out, 1, &tabs, Attribute::Bold)?;
    let filter = [
        (!app.list.is_empty()).then(|| format!("list: {}", app.list)),
        (!app.search.is_empty()).then(|| format!("search: {}", app.search)),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("  |  ");
    full.line(
        out,
        2,
        &format!("{} task(s)   {filter}", visible.len()),
        Attribute::Reset,
    )?;

    let rows = height - 6;
    let offset = app.cursor.saturating_sub(usize::from(rows - 1));
    for (row, &index) in visible.iter().enumerate().skip(offset).take(rows.into()) {
        let task = &app.store.tasks()[index];
        let selected = row == app.cursor;
        let marker = if selected { ">" } else { " " };
        let check = if task.done { "[x]" } else { "[ ]" };
        let priority = match task.priority {
            3 => "!!!",
            2 => "!! ",
            1 => "!  ",
            _ => "   ",
        };
        let deadline = task
            .end
            .or(task.start)
            .map(|value| value.format("%m-%d").to_string())
            .unwrap_or_else(|| "     ".into());
        let overdue = if task.overdue(now) { "*" } else { " " };
        list.line(
            out,
            4 + (row - offset) as u16,
            &format!(
                "{marker} {check} {priority} {overdue}{deadline}  {}",
                task.title
            ),
            if selected {
                Attribute::Reverse
            } else {
                Attribute::Reset
            },
        )?;
    }
    if visible.is_empty() {
        list.line(
            out,
            4,
            "No tasks here. Press a to add one.",
            Attribute::Reset,
        )?;
    }
    if wide && let Some(&index) = visible.get(app.cursor) {
        let detail = Area {
            x: list.width + 3,
            width: width - list.width - 3,
        };
        detail.line(out, 3, "Selected task  /  Enter to read", Attribute::Bold)?;
        for (row, line) in details(&app.store.tasks()[index], now)
            .iter()
            .take(rows.into())
            .enumerate()
        {
            detail.line(
                out,
                4 + row as u16,
                line,
                if row == 0 {
                    Attribute::Bold
                } else {
                    Attribute::Reset
                },
            )?;
        }
    }
    let shortcuts = if width >= 46 {
        "a Add  e Edit  Space Done  d Remove  ? Help"
    } else {
        "a Add  e Edit  ? Help"
    };
    full.line(out, height - 1, shortcuts, Attribute::Bold)
}

fn draw(app: &mut App, out: &mut Stdout, visible: &[usize], now: NaiveDateTime) -> io::Result<()> {
    let (width, height) = terminal::size()?;
    queue!(out, Hide, Clear(ClearType::All))?;
    let area = Area { x: 0, width };
    if width < 28 || height < 8 {
        area.line(out, 0, "Resize to at least 28x8.", Attribute::Bold)?;
        return out.flush();
    }
    let heading = match &app.screen {
        Screen::Browse => format!("TASKLINE  /  {}", now.format("%a %d %b %Y")),
        Screen::Edit(editor) => if editor.original.is_some() {
            "TASKLINE  /  Edit task"
        } else {
            "TASKLINE  /  Add task"
        }
        .into(),
        Screen::Prompt(prompt, _) => format!("TASKLINE  /  {}", prompt.label()),
        Screen::Remove(_) => "TASKLINE  /  Remove task".into(),
        Screen::Help(_) => "TASKLINE  /  Keyboard shortcuts".into(),
        Screen::Detail(_, _) => "TASKLINE  /  Task details".into(),
    };
    area.line(out, 0, &heading, Attribute::Bold)?;
    area.line(out, height - 2, &app.status, Attribute::Reset)?;
    match &app.screen {
        Screen::Browse => draw_browse(app, out, width, height, visible, now)?,
        Screen::Edit(editor) => {
            let count = usize::from(height - 6);
            let offset = editor.focus.saturating_sub(count - 1);
            let y = 2 + (editor.focus - offset) as u16;
            area.line(out, height - 4, FIELDS[editor.focus].1, Attribute::Reset)?;
            area.line(
                out,
                height - 1,
                "Tab Next  Enter Save  Esc",
                Attribute::Bold,
            )?;
            for (index, (name, _)) in FIELDS.iter().enumerate().skip(offset).take(count) {
                if index != editor.focus {
                    area.line(
                        out,
                        2 + (index - offset) as u16,
                        &format!("  {name:<9} {}", editor.inputs[index].text),
                        Attribute::Reset,
                    )?;
                }
            }
            area.input(
                out,
                y,
                &format!("> {:<9} ", FIELDS[editor.focus].0),
                &editor.inputs[editor.focus],
            )?;
        }
        Screen::Prompt(_, input) => {
            area.line(out, height - 1, "Enter Apply  Esc Cancel", Attribute::Bold)?;
            area.input(out, 2, "> ", input)?;
        }
        Screen::Remove(id) => {
            if let Some(task) = app.get(*id) {
                area.line(out, 2, &task.title, Attribute::Bold)?;
            }
            area.line(out, 4, "Remove this task permanently?", Attribute::Reset)?;
            area.line(out, height - 1, "y Remove  n / Esc Cancel", Attribute::Bold)?;
        }
        Screen::Detail(id, offset) => {
            let mut offset = *offset;
            if let Some(task) = app.get(*id) {
                show_lines(out, &area, &details(task, now), &mut offset, height - 4)?;
            }
            app.screen = Screen::Detail(*id, offset);
            area.line(out, height - 1, "Up/Down Scroll  Esc Back", Attribute::Bold)?;
        }
        Screen::Help(offset) => {
            let mut offset = *offset;
            let help: Vec<_> = HELP.iter().map(|line| (*line).to_owned()).collect();
            show_lines(out, &area, &help, &mut offset, height - 4)?;
            app.screen = Screen::Help(offset);
            area.line(out, height - 1, "Up/Down Scroll  Esc Back", Attribute::Bold)?;
        }
    }
    out.flush()
}

struct Terminal(Stdout);

impl Terminal {
    fn open() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        let mut term = Self(io::stdout());
        execute!(term.0, EnterAlternateScreen, EnableBracketedPaste, Hide)?;
        Ok(term)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = execute!(self.0, Show, DisableBracketedPaste, LeaveAlternateScreen);
        let _ = terminal::disable_raw_mode();
    }
}

pub fn run(store: Store) -> io::Result<()> {
    let mut term = Terminal::open()?;
    let mut app = App {
        store,
        screen: Screen::Browse,
        view: View::Open,
        cursor: 0,
        search: String::new(),
        list: String::new(),
        status: String::new(),
    };
    loop {
        let now = Local::now().naive_local();
        let visible = app.visible(now);
        app.cursor = app.cursor.min(visible.len().saturating_sub(1));
        draw(&mut app, &mut term.0, &visible, now)?;
        if !event::poll(Duration::from_secs(30))? {
            continue;
        }
        match event::read()? {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                if !app.key(key, &visible, Local::now().naive_local()) {
                    return Ok(());
                }
            }
            Event::Paste(text) => match &mut app.screen {
                Screen::Edit(editor) => editor.inputs[editor.focus].paste(&text, editor.focus == 1),
                Screen::Prompt(_, input) => input.paste(&text, false),
                _ => {}
            },
            _ => {}
        }
    }
}
