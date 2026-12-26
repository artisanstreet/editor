use crate::error::{AtStep as _, StorageError};
use crate::read;
use artisan_api::{Activity, Seq, ThreadId};
use rusqlite::Connection;
use std::collections::HashMap;

pub(crate) struct Tally {
    through: Seq,
    counted: HashMap<ThreadId, Activity>,
    total: Activity,
}

impl Tally {
    fn replace(&mut self, id: ThreadId, next: Activity) {
        if let Some(old) = self.counted.remove(&id) {
            self.total.unread -= old.unread;
            self.total.running -= old.running;
            self.total.questions -= old.questions;
            self.total.stopped -= old.stopped;
        }
        if next != Activity::default() {
            self.total.unread += next.unread;
            self.total.running += next.running;
            self.total.questions += next.questions;
            self.total.stopped += next.stopped;
            self.counted.insert(id, next);
        }
    }
}

fn projects_changed(conn: &Connection, after: Seq) -> Result<bool, StorageError> {
    let step = "state/projects_changed.sql";
    conn.prepare_cached(include_str!("sql/state/projects_changed.sql"))
        .at(step)?
        .query_row([after], |row| row.get(0))
        .at(step)
}

fn refresh(snapshot: &Connection, cached: Option<Tally>) -> Result<Tally, StorageError> {
    let through = read::max_seq(snapshot)?;
    let (mut tally, after) = match cached {
        Some(tally) if tally.through == through => return Ok(tally),
        Some(tally) if tally.through < through && !projects_changed(snapshot, tally.through)? => {
            let after = tally.through;
            (tally, Some(after))
        }
        Some(_) | None => (
            Tally {
                through,
                counted: HashMap::new(),
                total: Activity::default(),
            },
            None,
        ),
    };
    let step = "state/activity.sql";
    let mut statement = snapshot
        .prepare_cached(include_str!("sql/state/activity.sql"))
        .at(step)?;
    let changes = statement
        .query_map([after], |row| {
            let id = ThreadId::from(row.get::<_, String>(0)?);
            let activity = if row.get::<_, bool>(1)? {
                Activity {
                    unread: row.get(2)?,
                    running: row.get(3)?,
                    questions: row.get(4)?,
                    stopped: row.get(5)?,
                }
            } else {
                Activity::default()
            };
            Ok((id, activity))
        })
        .at(step)?;
    for change in changes {
        let (id, activity) = change.at(step)?;
        tally.replace(id, activity);
    }
    tally.through = through;
    Ok(tally)
}

pub(crate) fn recount(
    conn: &Connection,
    cached: &mut Option<Tally>,
) -> Result<Activity, StorageError> {
    let snapshot = conn
        .unchecked_transaction()
        .at("begin an activity snapshot")?;
    let tally = refresh(&snapshot, cached.take())?;
    snapshot.commit().at("end the activity snapshot")?;
    let total = tally.total;
    *cached = Some(tally);
    Ok(total)
}
