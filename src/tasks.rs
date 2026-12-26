use chrono::{Datelike, Days, Duration, Local, Months, NaiveDate, NaiveDateTime, Timelike};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub const DATETIME: &str = "%Y-%m-%d %H:%M";
const SIZE_LIMIT: usize = 32 * 1024 * 1024;
const VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    Day,
    Week,
    Month,
    Year,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repeat {
    pub every: u32,
    pub unit: Unit,
}

impl std::fmt::Display for Repeat {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let unit = match self.unit {
            Unit::Day => "day",
            Unit::Week => "week",
            Unit::Month => "month",
            Unit::Year => "year",
        };
        write!(
            out,
            "{} {unit}{}",
            self.every,
            if self.every == 1 { "" } else { "s" }
        )
    }
}

impl Repeat {
    pub fn parse(text: &str) -> Result<Option<Self>, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "" | "none" => return Ok(None),
            "daily" => {
                return Ok(Some(Self {
                    every: 1,
                    unit: Unit::Day,
                }));
            }
            "weekly" => {
                return Ok(Some(Self {
                    every: 1,
                    unit: Unit::Week,
                }));
            }
            "monthly" => {
                return Ok(Some(Self {
                    every: 1,
                    unit: Unit::Month,
                }));
            }
            "yearly" => {
                return Ok(Some(Self {
                    every: 1,
                    unit: Unit::Year,
                }));
            }
            _ => {}
        }
        let error = || "Repeat: use daily, weekly, monthly, yearly, or e.g. 2 weeks".to_owned();
        let mut parts = text.split_whitespace();
        let every = parts
            .next()
            .and_then(|n| n.parse().ok())
            .ok_or_else(error)?;
        let unit = match parts.next().map(str::to_ascii_lowercase).as_deref() {
            Some("day" | "days") => Unit::Day,
            Some("week" | "weeks") => Unit::Week,
            Some("month" | "months") => Unit::Month,
            Some("year" | "years") => Unit::Year,
            _ => return Err(error()),
        };
        if parts.next().is_some() || !(1..=365).contains(&every) {
            return Err(error());
        }
        Ok(Some(Self { every, unit }))
    }

    fn next(self, anchor: NaiveDateTime, anchor_day: u32) -> Option<NaiveDateTime> {
        match self.unit {
            Unit::Day => anchor.checked_add_days(Days::new(u64::from(self.every))),
            Unit::Week => anchor.checked_add_days(Days::new(u64::from(self.every) * 7)),
            Unit::Month | Unit::Year => {
                let months = if self.unit == Unit::Year {
                    self.every * 12
                } else {
                    self.every
                };
                let next = anchor.checked_add_months(Months::new(months))?;
                (1..=anchor_day).rev().find_map(|day| next.with_day(day))
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub id: Uuid,
    pub title: String,
    pub notes: String,
    pub list: String,
    pub tags: Vec<String>,
    pub priority: u8,
    pub start: Option<NaiveDateTime>,
    pub end: Option<NaiveDateTime>,
    pub minutes: Option<u32>,
    pub repeat: Option<Repeat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_day: Option<u32>,
    pub done: bool,
    pub last_completed: Option<NaiveDateTime>,
}

impl Task {
    pub fn new(title: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            title,
            notes: String::new(),
            list: String::new(),
            tags: Vec::new(),
            priority: 0,
            start: None,
            end: None,
            minutes: None,
            repeat: None,
            repeat_day: None,
            done: false,
            last_completed: None,
        }
    }

    pub fn list_name(&self) -> &str {
        if self.list.is_empty() {
            "Inbox"
        } else {
            &self.list
        }
    }

    pub fn overdue(&self, now: NaiveDateTime) -> bool {
        !self.done && self.end.is_some_and(|end| (now - end).num_minutes() >= 1)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.title.trim().is_empty() {
            return Err("Title is required".into());
        }
        if [&self.title, &self.list]
            .into_iter()
            .chain(&self.tags)
            .any(|s| s.chars().any(char::is_control))
            || self.notes.chars().any(|c| c.is_control() && c != '\n')
            || self
                .tags
                .iter()
                .any(|tag| tag.trim().is_empty() || tag.contains(','))
        {
            return Err("Remove control characters, empty tags, and commas inside tags".into());
        }
        if self.priority > 3 {
            return Err("Priority must be 0 to 3".into());
        }
        if self.minutes == Some(0) {
            return Err("Duration must be a positive number of minutes".into());
        }
        if [self.start, self.end]
            .into_iter()
            .flatten()
            .any(|date| date.second() != 0 || date.nanosecond() != 0)
        {
            return Err("Start and end must be specified to the minute".into());
        }
        if matches!((self.start, self.end), (Some(start), Some(end)) if end < start) {
            return Err("End cannot be before start".into());
        }
        if let Some(repeat) = self.repeat {
            if !(1..=365).contains(&repeat.every) {
                return Err("Repeat interval must be 1 to 365".into());
            }
            if self.start.or(self.end).is_none() {
                return Err("Repeating tasks need a start or end date".into());
            }
        }
        if self.repeat_day.is_some_and(|day| !(1..=31).contains(&day)) {
            return Err("Repeat anchor day must be 1 to 31".into());
        }
        Ok(())
    }

    pub fn toggle(&mut self, now: NaiveDateTime) -> Result<&'static str, String> {
        if self.done {
            self.done = false;
            self.last_completed = None;
            return Ok("Task reopened");
        }
        if let Some(repeat) = self.repeat {
            let anchor = self
                .end
                .or(self.start)
                .ok_or("Repeating task needs a date")?;
            let anchor_day = self.repeat_day.unwrap_or_else(|| anchor.day());
            let next = repeat
                .next(anchor, anchor_day)
                .ok_or("Next occurrence is outside the date range")?;
            let shift: Duration = next - anchor;
            let advance = |date: Option<NaiveDateTime>| {
                date.map(|value| {
                    value
                        .checked_add_signed(shift)
                        .ok_or("Next occurrence is outside the date range")
                })
                .transpose()
            };
            let start = advance(self.start)?;
            let end = advance(self.end)?;
            self.start = start;
            self.end = end;
            if matches!(repeat.unit, Unit::Month | Unit::Year) {
                self.repeat_day = Some(anchor_day);
            }
            self.last_completed = Some(now);
            return Ok("Occurrence completed; dates moved to the next one");
        }
        self.done = true;
        self.last_completed = Some(now);
        Ok("Task completed")
    }
}

pub fn parse_date(text: &str, end: bool) -> Result<Option<NaiveDateTime>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let today = Local::now().date_naive();
    let day = match text.to_ascii_lowercase().as_str() {
        "today" => Some(today),
        "tomorrow" => today.succ_opt(),
        _ => NaiveDate::parse_from_str(text, "%Y-%m-%d").ok(),
    };
    if let Some(day) = day {
        return Ok(day.and_hms_opt(if end { 23 } else { 0 }, if end { 59 } else { 0 }, 0));
    }
    NaiveDateTime::parse_from_str(text, DATETIME)
        .map(Some)
        .map_err(|_| "Use YYYY-MM-DD HH:MM, YYYY-MM-DD, today, or tomorrow".into())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Book {
    version: u32,
    tasks: Vec<Task>,
}

fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

fn read(file: File) -> io::Result<Book> {
    let mut bytes = Vec::new();
    file.take(SIZE_LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > SIZE_LIMIT {
        return Err(invalid("task file exceeds 32 MiB"));
    }
    let book: Book = serde_json::from_slice(&bytes).map_err(invalid)?;
    if book.version != VERSION {
        return Err(invalid(format!(
            "unsupported task file version {}",
            book.version
        )));
    }
    let mut ids = HashSet::with_capacity(book.tasks.len());
    for task in &book.tasks {
        task.validate()
            .map_err(|error| invalid(format!("task {}: {error}", task.id)))?;
        if !ids.insert(task.id) {
            return Err(invalid(format!("duplicate task ID {}", task.id)));
        }
    }
    Ok(book)
}

pub fn snapshot(path: &Path) -> io::Result<Vec<Task>> {
    match File::open(path) {
        Ok(file) => Ok(read(file)?.tasks),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn write(path: &Path, tasks: &[Task], replace: bool) -> io::Result<()> {
    #[derive(Serialize)]
    struct Snapshot<'a> {
        version: u32,
        tasks: &'a [Task],
    }
    let mut bytes = serde_json::to_vec_pretty(&Snapshot {
        version: VERSION,
        tasks,
    })
    .map_err(invalid)?;
    if bytes.len() + 1 > SIZE_LIMIT {
        return Err(invalid("task file would exceed 32 MiB"));
    }
    bytes.push(b'\n');
    write_atomic(path, &bytes, replace)
}

pub fn write_atomic(path: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(parent(path))?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    if replace {
        temp.persist(path)?;
    } else {
        temp.persist_noclobber(path)?;
    }
    Ok(())
}

pub struct Store {
    path: PathBuf,
    tasks: Vec<Task>,
    _lock: File,
}

impl Store {
    pub fn open(path: PathBuf) -> io::Result<Self> {
        let name = path
            .file_name()
            .ok_or_else(|| invalid("task path must name a file"))?;
        let lock_path = parent(&path).join(format!(".{}.lock", name.to_string_lossy()));
        fs::create_dir_all(parent(&path))?;
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        lock.try_lock().map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => {
                io::Error::other("task file is in use by another Taskline session")
            }
            std::fs::TryLockError::Error(error) => error,
        })?;
        let tasks = snapshot(&path)?;
        Ok(Self {
            path,
            tasks,
            _lock: lock,
        })
    }

    pub fn tasks(&self) -> &[Task] {
        &self.tasks
    }

    pub fn update<R>(
        &mut self,
        change: impl FnOnce(&mut Vec<Task>) -> Result<R, String>,
    ) -> Result<R, String> {
        let mut tasks = self.tasks.clone();
        let output = change(&mut tasks)?;
        write(&self.path, &tasks, true)
            .map_err(|error| format!("Could not save tasks: {error}"))?;
        self.tasks = tasks;
        Ok(output)
    }

    pub fn export(&self, path: &Path) -> io::Result<()> {
        write(path, &self.tasks, false)
    }

    pub fn import(&mut self, path: &Path) -> io::Result<(usize, usize)> {
        let mut imported = read(File::open(path)?)?.tasks;
        let ids: HashSet<_> = self.tasks.iter().map(|task| task.id).collect();
        let total = imported.len();
        imported.retain(|task| !ids.contains(&task.id));
        let added = imported.len();
        if added > 0 {
            self.update(|tasks| {
                tasks.append(&mut imported);
                Ok(())
            })
            .map_err(io::Error::other)?;
        }
        Ok((added, total - added))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(value: &str) -> NaiveDateTime {
        parse_date(value, false).unwrap().unwrap()
    }

    #[test]
    fn dates_and_repeats_are_validated() {
        assert!(parse_date("2026-02-29", false).is_err());
        assert_eq!(
            parse_date("2026-02-28", true).unwrap(),
            Some(date("2026-02-28 23:59"))
        );
        assert!(Repeat::parse("0 days").is_err());
        assert!(Repeat::parse("2 weeks extra").is_err());
        let mut task = Task::new("Weekly review".into());
        task.repeat = Repeat::parse("weekly").unwrap();
        assert!(task.validate().is_err());
        task.start = Some(date("2026-12-27 09:00"));
        task.end = Some(date("2026-12-26 09:00"));
        assert!(task.validate().is_err());
        task.end = task.start;
        assert!(task.validate().is_ok());
    }

    #[test]
    fn monthly_repeat_keeps_the_anchor_and_the_scheduled_span() {
        let mut task = Task::new("Month end".into());
        task.start = Some(date("2026-01-30 09:30"));
        task.end = Some(date("2026-01-31 16:00"));
        task.repeat = Repeat::parse("monthly").unwrap();
        task.toggle(date("2026-01-31 15:00")).unwrap();
        assert_eq!(task.start, Some(date("2026-02-27 09:30")));
        assert_eq!(task.end, Some(date("2026-02-28 16:00")));
        assert!(!task.done);
        task.toggle(date("2026-02-28 15:00")).unwrap();
        assert_eq!(task.start, Some(date("2026-03-30 09:30")));
        assert_eq!(task.end, Some(date("2026-03-31 16:00")));
    }

    #[test]
    fn task_can_be_completed_and_reopened() {
        let mut task = Task::new("One-time task".into());
        let now = date("2026-12-26");
        task.toggle(now).unwrap();
        assert!(task.done);
        assert_eq!(task.last_completed, Some(now));
        task.toggle(now).unwrap();
        assert!(!task.done);
        assert_eq!(task.last_completed, None);
    }

    #[test]
    fn export_import_is_additive_and_rejects_bad_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasks.json");
        let mut store = Store::open(path.clone()).unwrap();
        assert!(Store::open(path.clone()).is_err());
        let task = Task::new("Keep me".into());
        let id = task.id;
        store
            .update(|tasks| {
                tasks.push(task);
                Ok(())
            })
            .unwrap();
        let backup = dir.path().join("backup.json");
        store.export(&backup).unwrap();
        let mut restored = Store::open(dir.path().join("restored.json")).unwrap();
        assert_eq!(restored.import(&backup).unwrap(), (1, 0));
        assert_eq!(restored.tasks()[0].id, id);
        assert_eq!(restored.import(&backup).unwrap(), (0, 1));
        assert_eq!(
            restored.export(&backup).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let invalid = dir.path().join("invalid.json");
        fs::write(&invalid, br#"{"version":99,"tasks":[]}"#).unwrap();
        assert!(restored.import(&invalid).is_err());
        assert_eq!(restored.tasks().len(), 1);
        drop(store);
        assert_eq!(Store::open(path).unwrap().tasks()[0].id, id);
    }

    #[test]
    fn failed_write_does_not_change_open_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasks.json");
        let mut store = Store::open(path.clone()).unwrap();
        fs::create_dir(path).unwrap();
        assert!(
            store
                .update(|tasks| {
                    tasks.push(Task::new("Unsaved".into()));
                    Ok(())
                })
                .is_err()
        );
        assert!(store.tasks().is_empty());
    }
}
