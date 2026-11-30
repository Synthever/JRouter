use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Read-only SQLite access for the gateway.
///
/// Coexistence rule: the Next.js app owns every write. This pool opens the file
/// read-only (falling back to a query_only read-write handle when the file has
/// not been checkpointed yet) and never issues a statement that mutates state.
pub struct Db {
    path: PathBuf,
    pool: Mutex<Vec<Connection>>,
    max_idle: usize,
}

impl Db {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, String> {
        let path = path.into();
        if !path.exists() {
            return Err(format!("database not found: {}", path.display()));
        }
        let db = Self {
            path,
            pool: Mutex::new(Vec::new()),
            max_idle: 8,
        };
        // Fail fast with a clear message when the schema cannot be read.
        db.with(|conn| {
            conn.query_row("SELECT count(*) FROM sqlite_master", [], |_row| Ok(()))
        })?;
        Ok(db)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn connect(&self) -> Result<Connection, String> {
        let conn = match Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        ) {
            Ok(conn) => conn,
            // A WAL database whose -shm file is missing cannot be opened
            // read-only; fall back to a normal handle pinned to query_only.
            Err(_) => Connection::open(&self.path)
                .map_err(|e| format!("open {}: {e}", self.path.display()))?,
        };
        conn.busy_timeout(std::time::Duration::from_millis(3000))
            .map_err(|e| e.to_string())?;
        conn.pragma_update(None, "query_only", true)
            .map_err(|e| e.to_string())?;
        Ok(conn)
    }

    fn take(&self) -> Result<Connection, String> {
        let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(conn) = pool.pop() {
            return Ok(conn);
        }
        drop(pool);
        self.connect()
    }

    fn give_back(&self, conn: Connection) {
        let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        if pool.len() < self.max_idle {
            pool.push(conn);
        }
    }

    /// Run a blocking read on a pooled connection.
    pub fn with<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T, String> {
        let conn = self.take()?;
        let result = f(&conn).map_err(|e| format!("sqlite: {e}"));
        self.give_back(conn);
        result
    }

    /// SQLite's own change counter for commits made by *other* connections.
    /// This process never writes, so an unchanged value means the catalog the
    /// gateway would rebuild is byte-identical.
    pub fn data_version(&self) -> Result<i64, String> {
        self.with(|conn| conn.query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0)))
    }

    /// `SELECT key, value FROM kv WHERE scope = ?` as a JSON map.
    pub fn kv_scope(&self, scope: &str) -> Result<Vec<(String, String)>, String> {
        self.with(|conn| {
            let mut stmt = conn.prepare("SELECT key, value FROM kv WHERE scope = ?1")?;
            let rows = stmt.query_map([scope], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            rows.collect()
        })
    }
}

pub fn parse_json_or<T: serde::de::DeserializeOwned + Default>(raw: &str) -> T {
    serde_json::from_str(raw).unwrap_or_default()
}

pub fn parse_json_value(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kv_scope_on_missing_table_is_an_error_not_a_panic() {
        let dir = std::env::temp_dir().join(format!("jr-gw-db-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("tmp dir");
        let path = dir.join("empty.sqlite");
        {
            let conn = Connection::open(&path).expect("create");
            conn.execute_batch("CREATE TABLE other (id TEXT);")
                .expect("schema");
        }
        let db = Db::open(&path).expect("open");
        assert!(db.kv_scope("customModels").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
