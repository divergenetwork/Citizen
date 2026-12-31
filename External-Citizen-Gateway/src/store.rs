//! What the gateway keeps: its key, and the messages its agent was sent
//! that the outside agent has not opened.
//!
//! They are in the gateway's `instance` database, which is this
//! gateway's alone, its one agent's, and outlives the container.
//!
//! The rules:
//!
//! 1. **The key** is made the first time it is asked for, from the
//!    system's randomness, and never changes. It is kept in the clear:
//!    the gateway compares it, and gives it to a person's own account.
//! 2. **A message** is kept with an id from the database, larger than
//!    any before it, the moment it arrived, its parts summed up for a
//!    list, and its content as it came.
//! 3. **A message taken is deleted** in the same statement that reads
//!    it: once opened, it is gone.
//! 4. **The first connection** of an outside agent whose key was right
//!    is recorded once, when it happened, and never changes: after it,
//!    nobody is asked to connect one again.
//!
//! A test keeps the same in memory ([`Store::memory`]).

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use diverge_sdk::container_proxy::inside::Scope;
use rmcp::model::ContentBlock;
use serde_json::Value;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Json;
use tokio::sync::{Mutex, OnceCell};

use crate::civilization;

/// The tables, made on first use.
const CREATE: [&str; 3] = [
    "CREATE TABLE IF NOT EXISTS citizen_key (one boolean PRIMARY KEY DEFAULT true CHECK (one), key text NOT NULL)",
    "CREATE TABLE IF NOT EXISTS citizen_connected (one boolean PRIMARY KEY DEFAULT true CHECK (one), at timestamptz NOT NULL DEFAULT now())",
    "CREATE TABLE IF NOT EXISTS citizen_messages (id bigserial PRIMARY KEY, key text NOT NULL, received timestamptz NOT NULL DEFAULT now(), parts jsonb NOT NULL, content jsonb NOT NULL)",
];

/// One message, whole (rule 2).
#[derive(Debug, Clone, PartialEq)]
pub struct Stored {
    /// Its id: larger than every message's before it.
    pub id: i64,
    /// The key the civilization delivered it under.
    pub key: String,
    /// When it arrived.
    pub received: DateTime<Utc>,
    /// Its content, as it came.
    pub content: Vec<ContentBlock>,
}

/// One message, as a list shows it: its content left out.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    /// Its id.
    pub id: i64,
    /// When it arrived.
    pub received: DateTime<Utc>,
    /// Its parts, summed up.
    pub parts: Value,
}

/// The messages and the key, kept in memory: a test's.
#[derive(Debug, Default)]
pub struct Memory {
    key: Option<String>,
    connected: bool,
    last: i64,
    messages: BTreeMap<i64, (Stored, Value)>,
}

/// Where the gateway keeps what it keeps.
#[derive(Debug)]
pub enum Store {
    /// The gateway's `instance` database.
    Postgres,
    /// Memory, for a test.
    #[cfg_attr(not(test), allow(dead_code))]
    Memory(Mutex<Memory>),
}

/// A row of a message, whole.
type Row = (i64, String, DateTime<Utc>, Json<Vec<ContentBlock>>);

fn stored((id, key, received, Json(content)): Row) -> Stored {
    Stored { id, key, received, content }
}

/// The pool, made and the tables ensured on first use. A failure leaves
/// it unmade, so the next use tries again.
async fn pool() -> Result<&'static PgPool, String> {
    static POOL: OnceCell<PgPool> = OnceCell::const_new();
    POOL.get_or_try_init(|| async {
        let pool = PgPoolOptions::new().max_connections(4).connect(&civilization::client().await.postgres_url(Scope::Instance)).await.map_err(|error| error.to_string())?;
        for statement in CREATE {
            sqlx::query(statement).execute(&pool).await.map_err(|error| error.to_string())?;
        }
        Ok::<_, String>(pool)
    })
    .await
}

/// A new key (rule 1): thirty-two bytes of the system's randomness, in
/// hexadecimal.
async fn made() -> Result<String, String> {
    use tokio::io::AsyncReadExt as _;
    let mut bytes = [0u8; 32];
    let mut source = tokio::fs::File::open("/dev/urandom").await.map_err(|error| format!("the system's randomness could not be opened: {error}"))?;
    source.read_exact(&mut bytes).await.map_err(|error| format!("the system's randomness could not be read: {error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

impl Store {
    /// A store in memory, empty.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn memory() -> Self {
        Store::Memory(Mutex::new(Memory::default()))
    }

    /// Rule 1: the key.
    pub async fn key(&self) -> Result<String, String> {
        match self {
            Store::Postgres => {
                static KEY: OnceCell<String> = OnceCell::const_new();
                KEY.get_or_try_init(|| async {
                    let pool = pool().await?;
                    sqlx::query("INSERT INTO citizen_key (key) VALUES ($1) ON CONFLICT DO NOTHING").bind(made().await?).execute(pool).await.map_err(|error| error.to_string())?;
                    let (key,): (String,) = sqlx::query_as("SELECT key FROM citizen_key").fetch_one(pool).await.map_err(|error| error.to_string())?;
                    Ok::<_, String>(key)
                })
                .await
                .cloned()
            }
            Store::Memory(memory) => {
                let made = made().await.unwrap_or_else(|_| "0".repeat(64));
                let mut memory = memory.lock().await;
                Ok(memory.key.get_or_insert(made).clone())
            }
        }
    }

    /// Rule 4: whether an outside agent has ever connected with the key.
    pub async fn connected(&self) -> Result<bool, String> {
        match self {
            Store::Postgres => sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM citizen_connected)").fetch_one(pool().await?).await.map_err(|error| error.to_string()),
            Store::Memory(memory) => Ok(memory.lock().await.connected),
        }
    }

    /// Rule 4: an outside agent connected with the key. Whether this is
    /// the first time.
    pub async fn connect(&self) -> Result<bool, String> {
        match self {
            Store::Postgres => {
                let made = sqlx::query("INSERT INTO citizen_connected DEFAULT VALUES ON CONFLICT DO NOTHING").execute(pool().await?).await.map_err(|error| error.to_string())?;
                Ok(made.rows_affected() == 1)
            }
            Store::Memory(memory) => Ok(!std::mem::replace(&mut memory.lock().await.connected, true)),
        }
    }

    /// Rule 2: a message kept; its id and when it arrived.
    pub async fn insert(&self, key: &str, content: &[ContentBlock], parts: &Value) -> Result<Stored, String> {
        match self {
            Store::Postgres => {
                let (id, received): (i64, DateTime<Utc>) = sqlx::query_as("INSERT INTO citizen_messages (key, parts, content) VALUES ($1, $2, $3) RETURNING id, received")
                    .bind(key)
                    .bind(Json(parts))
                    .bind(Json(content))
                    .fetch_one(pool().await?)
                    .await
                    .map_err(|error| error.to_string())?;
                Ok(Stored { id, key: key.to_string(), received, content: content.to_vec() })
            }
            Store::Memory(memory) => {
                let mut memory = memory.lock().await;
                memory.last += 1;
                let message = Stored { id: memory.last, key: key.to_string(), received: Utc::now(), content: content.to_vec() };
                memory.messages.insert(message.id, (message.clone(), parts.clone()));
                Ok(message)
            }
        }
    }

    /// Every message kept, oldest first, as a list shows them.
    pub async fn list(&self) -> Result<Vec<Listed>, String> {
        match self {
            Store::Postgres => {
                let rows: Vec<(i64, DateTime<Utc>, Json<Value>)> = sqlx::query_as("SELECT id, received, parts FROM citizen_messages ORDER BY id").fetch_all(pool().await?).await.map_err(|error| error.to_string())?;
                Ok(rows.into_iter().map(|(id, received, Json(parts))| Listed { id, received, parts }).collect())
            }
            Store::Memory(memory) => {
                let memory = memory.lock().await;
                Ok(memory.messages.values().map(|(message, parts)| Listed { id: message.id, received: message.received, parts: parts.clone() }).collect())
            }
        }
    }

    /// Rule 3: the message of the id, taken; none where it has no
    /// message.
    pub async fn take(&self, id: i64) -> Result<Option<Stored>, String> {
        match self {
            Store::Postgres => {
                let row: Option<Row> = sqlx::query_as("DELETE FROM citizen_messages WHERE id = $1 RETURNING id, key, received, content").bind(id).fetch_optional(pool().await?).await.map_err(|error| error.to_string())?;
                Ok(row.map(stored))
            }
            Store::Memory(memory) => Ok(memory.lock().await.messages.remove(&id).map(|(message, _)| message)),
        }
    }

    /// Rule 3: the oldest message, taken; none where there is none.
    pub async fn take_oldest(&self) -> Result<Option<Stored>, String> {
        match self {
            Store::Postgres => {
                let row: Option<Row> = sqlx::query_as("DELETE FROM citizen_messages WHERE id = (SELECT min(id) FROM citizen_messages) RETURNING id, key, received, content")
                    .fetch_optional(pool().await?)
                    .await
                    .map_err(|error| error.to_string())?;
                Ok(row.map(stored))
            }
            Store::Memory(memory) => Ok(memory.lock().await.messages.pop_first().map(|(_, (message, _))| message)),
        }
    }
}
