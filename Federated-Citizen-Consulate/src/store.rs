//! What the consulate keeps: a record of each citizen it made.
//!
//! The records are in the consulate's `instance` database, which is this
//! consulate's alone, its one agent's, and outlives the container.
//!
//! The rules:
//!
//! 1. **A record** is a citizen: the civilization it is on, its name
//!    there, its template and index there, whether it takes structured
//!    decisions, and its passport here, once made.
//! 2. **A civilization and a name are one citizen**: a second record of
//!    the same two is refused.
//! 3. **A record carries why it failed**, where its last step failed, and
//!    whether it is being deleted, so a delete that did not finish is
//!    finished later.
//!
//! A test keeps the same in memory ([`Store::memory`]).

use std::collections::BTreeMap;

use diverge_sdk::container_proxy::inside::Scope;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tokio::sync::{Mutex, OnceCell};

use crate::civilization;

/// The table, made on first use.
const CREATE: &str = "CREATE TABLE IF NOT EXISTS consulate_citizens (\
    id bigserial PRIMARY KEY, \
    civilization text NOT NULL, \
    name text NOT NULL, \
    foreign_template text NOT NULL, \
    foreign_index bigint NOT NULL, \
    structured_decisions boolean NOT NULL, \
    passport text, \
    status text, \
    deleting boolean NOT NULL DEFAULT false, \
    created timestamptz NOT NULL DEFAULT now(), \
    UNIQUE (civilization, name))";

/// One citizen (rule 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// Its id here.
    pub id: i64,
    /// The civilization it is on, by this civilization's record of it.
    pub civilization: String,
    /// Its name there.
    pub name: String,
    /// Its agent template there.
    pub foreign_template: String,
    /// Its index there.
    pub foreign_index: u64,
    /// Whether it takes structured decisions.
    pub structured_decisions: bool,
    /// Its passport's tool template here, once made.
    pub passport: Option<String>,
    /// Why its last step failed (rule 3).
    pub status: Option<String>,
    /// Whether it is being deleted (rule 3).
    pub deleting: bool,
}

/// A row, as read.
type Row = (i64, String, String, String, i64, bool, Option<String>, Option<String>, bool);

fn record((id, civilization, name, foreign_template, foreign_index, structured_decisions, passport, status, deleting): Row) -> Record {
    Record { id, civilization, name, foreign_template, foreign_index: foreign_index as u64, structured_decisions, passport, status, deleting }
}

/// Why a record was not added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotAdded {
    /// Rule 2.
    Taken,
    /// The database failed.
    Failed(String),
}

/// The records, kept in memory: a test's.
#[derive(Debug, Default)]
pub struct Memory {
    last: i64,
    records: BTreeMap<i64, Record>,
}

/// Where the consulate keeps what it keeps.
#[derive(Debug)]
pub enum Store {
    /// The consulate's `instance` database.
    Postgres,
    /// Memory, for a test.
    #[cfg_attr(not(test), allow(dead_code))]
    Memory(Mutex<Memory>),
}

/// The pool, made and the table ensured on first use. A failure leaves it
/// unmade, so the next use tries again.
async fn pool() -> Result<&'static PgPool, String> {
    static POOL: OnceCell<PgPool> = OnceCell::const_new();
    POOL.get_or_try_init(|| async {
        let pool = PgPoolOptions::new().max_connections(2).connect(&civilization::client().postgres_url(Scope::Instance)).await.map_err(|error| error.to_string())?;
        sqlx::query(CREATE).execute(&pool).await.map_err(|error| error.to_string())?;
        Ok::<_, String>(pool)
    })
    .await
}

fn failed(error: sqlx::Error) -> String {
    error.to_string()
}

impl Store {
    /// A store in memory, empty.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn memory() -> Self {
        Store::Memory(Mutex::new(Memory::default()))
    }

    /// Every record, oldest first.
    pub async fn all(&self) -> Result<Vec<Record>, String> {
        match self {
            Store::Postgres => {
                let rows: Vec<Row> = sqlx::query_as("SELECT id, civilization, name, foreign_template, foreign_index, structured_decisions, passport, status, deleting FROM consulate_citizens ORDER BY id").fetch_all(pool().await?).await.map_err(failed)?;
                Ok(rows.into_iter().map(record).collect())
            }
            Store::Memory(memory) => Ok(memory.lock().await.records.values().cloned().collect()),
        }
    }

    /// The record of the id.
    pub async fn get(&self, id: i64) -> Result<Option<Record>, String> {
        match self {
            Store::Postgres => {
                let row: Option<Row> = sqlx::query_as("SELECT id, civilization, name, foreign_template, foreign_index, structured_decisions, passport, status, deleting FROM consulate_citizens WHERE id = $1").bind(id).fetch_optional(pool().await?).await.map_err(failed)?;
                Ok(row.map(record))
            }
            Store::Memory(memory) => Ok(memory.lock().await.records.get(&id).cloned()),
        }
    }

    /// Whether a record of the civilization and the name is kept.
    pub async fn named(&self, civilization: &str, name: &str) -> Result<bool, String> {
        Ok(self.all().await?.iter().any(|record| record.civilization == civilization && record.name == name))
    }

    /// A new record of a citizen; its id. Its `id`, `passport`, `status`
    /// and `deleting` are its own: those given are ignored.
    pub async fn add(&self, new: &Record) -> Result<i64, NotAdded> {
        match self {
            Store::Postgres => {
                let pool = pool().await.map_err(NotAdded::Failed)?;
                let added: Result<(i64,), sqlx::Error> = sqlx::query_as("INSERT INTO consulate_citizens (civilization, name, foreign_template, foreign_index, structured_decisions) VALUES ($1, $2, $3, $4, $5) RETURNING id")
                    .bind(&new.civilization)
                    .bind(&new.name)
                    .bind(&new.foreign_template)
                    .bind(new.foreign_index as i64)
                    .bind(new.structured_decisions)
                    .fetch_one(pool)
                    .await;
                match added {
                    Ok((id,)) => Ok(id),
                    Err(sqlx::Error::Database(error)) if error.is_unique_violation() => Err(NotAdded::Taken),
                    Err(error) => Err(NotAdded::Failed(error.to_string())),
                }
            }
            Store::Memory(memory) => {
                let mut memory = memory.lock().await;
                if memory.records.values().any(|record| record.civilization == new.civilization && record.name == new.name) {
                    return Err(NotAdded::Taken);
                }
                memory.last += 1;
                let id = memory.last;
                memory.records.insert(id, Record { id, passport: None, status: None, deleting: false, ..new.clone() });
                Ok(id)
            }
        }
    }

    /// The record's passport, set.
    pub async fn set_passport(&self, id: i64, passport: Option<&str>) -> Result<(), String> {
        match self {
            Store::Postgres => {
                sqlx::query("UPDATE consulate_citizens SET passport = $2 WHERE id = $1").bind(id).bind(passport).execute(pool().await?).await.map_err(failed)?;
            }
            Store::Memory(memory) => {
                if let Some(record) = memory.lock().await.records.get_mut(&id) {
                    record.passport = passport.map(str::to_string);
                }
            }
        }
        Ok(())
    }

    /// Why the record's last step failed, or `None` where it did not.
    pub async fn set_status(&self, id: i64, status: Option<&str>) -> Result<(), String> {
        match self {
            Store::Postgres => {
                sqlx::query("UPDATE consulate_citizens SET status = $2 WHERE id = $1").bind(id).bind(status).execute(pool().await?).await.map_err(failed)?;
            }
            Store::Memory(memory) => {
                if let Some(record) = memory.lock().await.records.get_mut(&id) {
                    record.status = status.map(str::to_string);
                }
            }
        }
        Ok(())
    }

    /// The record marked as being deleted.
    pub async fn set_deleting(&self, id: i64) -> Result<(), String> {
        match self {
            Store::Postgres => {
                sqlx::query("UPDATE consulate_citizens SET deleting = true WHERE id = $1").bind(id).execute(pool().await?).await.map_err(failed)?;
            }
            Store::Memory(memory) => {
                if let Some(record) = memory.lock().await.records.get_mut(&id) {
                    record.deleting = true;
                }
            }
        }
        Ok(())
    }

    /// The record removed.
    pub async fn remove(&self, id: i64) -> Result<(), String> {
        match self {
            Store::Postgres => {
                sqlx::query("DELETE FROM consulate_citizens WHERE id = $1").bind(id).execute(pool().await?).await.map_err(failed)?;
            }
            Store::Memory(memory) => {
                memory.lock().await.records.remove(&id);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn citizen(civilization: &str, name: &str) -> Record {
        Record { id: 0, civilization: civilization.into(), name: name.into(), foreign_template: "t".into(), foreign_index: 2, structured_decisions: true, passport: Some("ignored".into()), status: None, deleting: false }
    }

    #[tokio::test]
    async fn records_are_kept_and_let_go() {
        let store = Store::memory();
        let id = store.add(&citizen("4fT9qZ", "ann")).await.unwrap();
        assert_eq!(store.get(id).await.unwrap().unwrap().passport, None, "its passport is its own");
        assert_eq!(store.add(&citizen("4fT9qZ", "ann")).await, Err(NotAdded::Taken), "one citizen of a name on a civilization");
        assert!(store.add(&citizen("other", "ann")).await.is_ok());
        store.set_passport(id, Some("p")).await.unwrap();
        store.set_status(id, Some("failed")).await.unwrap();
        store.set_deleting(id).await.unwrap();
        let record = store.get(id).await.unwrap().unwrap();
        assert_eq!((record.passport.as_deref(), record.status.as_deref(), record.deleting), (Some("p"), Some("failed"), true));
        store.set_status(id, None).await.unwrap();
        assert_eq!(store.get(id).await.unwrap().unwrap().status, None);
        assert!(store.named("4fT9qZ", "ann").await.unwrap());
        store.remove(id).await.unwrap();
        assert_eq!(store.get(id).await.unwrap(), None);
        assert_eq!(store.all().await.unwrap().len(), 1);
    }
}
