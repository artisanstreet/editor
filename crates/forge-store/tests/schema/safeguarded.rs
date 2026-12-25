use super::{Kept, Permit, Upgrading, file_database};
use crate::DataLock;
use crate::schema::{MIGRATIONS, SchemaError, Upgrade, safeguard_to, upgrade_to};
use rusqlite::Connection;

pub(crate) fn migrate(conn: &mut Connection, upgrade: &Upgrade) -> Result<(), SchemaError> {
    migrate_to(conn, MIGRATIONS.len(), upgrade)
}

pub(crate) fn migrate_to(
    conn: &mut Connection,
    target: usize,
    upgrade: &Upgrade,
) -> Result<(), SchemaError> {
    let Some(database) = file_database(conn) else {
        let version = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(SchemaError::Version)?;
        let in_memory = Upgrading::Allowed(Permit::of(version, Kept::NothingStored));
        return upgrade_to(conn, target, &in_memory, upgrade);
    };
    let dir = database.parent().expect("the database is in a folder");
    let lock = DataLock::acquire(dir).expect("no Forge holds the test's data folder");
    let upgrading = safeguard_to(&lock, &database, target, &upgrade.pace)?;
    upgrade_to(conn, target, &upgrading, upgrade)
}
