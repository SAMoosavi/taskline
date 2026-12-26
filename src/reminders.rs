use crate::tasks::{DATETIME, Task, snapshot, write_atomic};
use chrono::{Local, NaiveDateTime, TimeDelta};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions, TryLockError},
    io,
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;

const GRACE: TimeDelta = TimeDelta::minutes(15);
// Keep receipts across the repeated hour when local clocks fall back.
const KEEP_RECEIPTS: TimeDelta = TimeDelta::days(2);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
enum Moment {
    Start,
    End,
}

impl Moment {
    fn summary(self) -> &'static str {
        match self {
            Self::Start => "Task start",
            Self::End => "Task due",
        }
    }
}

#[derive(PartialEq, Eq, Hash, Serialize, Deserialize)]
struct Alert {
    id: Uuid,
    at: NaiveDateTime,
    moment: Moment,
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    name.into()
}

pub fn notify(path: &Path) -> io::Result<()> {
    deliver(path, Local::now().naive_local(), |task, alert| {
        let title = task
            .title
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let body = format!("{title}\n{}", alert.at.format(DATETIME));
        let result = Command::new("notify-send")
            .args(["--app-name=Taskline", "--", alert.moment.summary(), &body])
            .status()?;
        if result.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "notify-send exited with {result}"
            )))
        }
    })
}

fn deliver(
    path: &Path,
    now: NaiveDateTime,
    mut send: impl FnMut(&Task, &Alert) -> io::Result<()>,
) -> io::Result<()> {
    if !path.try_exists()? {
        return Ok(());
    }
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(sidecar(path, ".reminders.lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(()),
        Err(TryLockError::Error(error)) => return Err(error),
    }
    // The TUI saves by atomic replacement, so its editing lock is not needed for this read.
    let tasks = snapshot(path)?;
    let mut pending = Vec::new();
    for task in tasks.iter().filter(|task| !task.done) {
        for (moment, at) in [(Moment::Start, task.start), (Moment::End, task.end)] {
            if let Some(at) = at
                && at <= now
                && now - at <= GRACE
            {
                pending.push((
                    task,
                    Alert {
                        id: task.id,
                        at,
                        moment,
                    },
                ));
            }
        }
    }
    if pending.is_empty() {
        return Ok(());
    }
    pending.sort_by_key(|(_, alert)| alert.at);
    let state = sidecar(path, ".reminders.json");
    let mut sent: HashSet<Alert> = match fs::read(&state) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => HashSet::new(),
        Err(error) => return Err(error),
    };
    sent.retain(|alert| now - alert.at <= KEEP_RECEIPTS);
    for (task, alert) in pending {
        if !sent.contains(&alert) {
            send(task, &alert)?;
            sent.insert(alert);
            let bytes = serde_json::to_vec(&sent).map_err(io::Error::other)?;
            write_atomic(&state, &bytes, true)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::{Store, parse_date};

    fn at(value: &str) -> Option<NaiveDateTime> {
        parse_date(value, false).unwrap()
    }

    #[test]
    fn alerts_skip_future_old_and_done_tasks_and_retry_only_the_failed_alert() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasks.json");
        let mut store = Store::open(path.clone()).unwrap();
        store
            .update(|tasks| {
                let mut active = Task::new("Review".into());
                active.start = at("2026-12-26 10:00");
                active.end = at("2026-12-26 10:10");
                let mut done = Task::new("Completed".into());
                done.done = true;
                done.end = active.start;
                let mut old = Task::new("Old task".into());
                old.end = at("2026-12-26 09:00");
                let mut future = Task::new("Future task".into());
                future.start = at("2026-12-26 11:00");
                tasks.extend([active, done, old, future]);
                Ok(())
            })
            .unwrap();
        let mut delivered = Vec::new();
        let now = at("2026-12-26 10:12").unwrap();
        let result = deliver(&path, now, |task, alert| {
            if alert.moment == Moment::End {
                return Err(io::Error::other("temporary notification failure"));
            }
            delivered.push((task.title.clone(), alert.moment.summary()));
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(delivered, [("Review".into(), "Task start")]);
        for _ in 0..2 {
            deliver(&path, now, |task, alert| {
                delivered.push((task.title.clone(), alert.moment.summary()));
                Ok(())
            })
            .unwrap();
        }
        assert_eq!(
            delivered,
            [
                ("Review".into(), "Task start"),
                ("Review".into(), "Task due")
            ]
        );

        store
            .update(|tasks| {
                tasks[0].end = at("2026-12-26 10:13");
                Ok(())
            })
            .unwrap();
        deliver(&path, at("2026-12-26 10:14").unwrap(), |task, alert| {
            delivered.push((task.title.clone(), alert.moment.summary()));
            Ok(())
        })
        .unwrap();
        assert_eq!(delivered.len(), 3);
    }
}
