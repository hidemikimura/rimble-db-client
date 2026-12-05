//! Runs database work on a tokio runtime and hands results back to the UI thread.
//!
//! Each session (a `SessionKey`) is one server connection, opened on first use and
//! reused afterwards. Work on one session runs one at a time; different sessions
//! run in parallel. Results come back as closures applied to `State` on the UI thread.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use futures_util::future::BoxFuture;
use rimble_core::db::{Canceller, DbConn, DbError, DbResult};
use rimble_core::model::ConnectionConfig;
use rimble_core::secrets;
use uuid::Uuid;

use crate::state::State;

/// A session idle for longer than this is checked with a ping before use.
const IDLE_CHECK_AFTER: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionKey {
    pub connection: Uuid,
    /// Database the session is connected to (`None` = the connection's default).
    pub database: Option<String>,
    /// A query tab that owns a dedicated session, so its SET / transactions stay private.
    pub owner: Option<u64>,
}

struct Session {
    conn: Option<DbConn>,
    last_used: Instant,
}

struct Slot {
    session: tokio::sync::Mutex<Session>,
    canceller: Mutex<Option<Canceller>>,
}

type Handler = Box<dyn FnOnce(&mut State, &Backend) + Send>;

pub type Op<T> = Box<dyn for<'a> FnOnce(&'a mut DbConn) -> BoxFuture<'a, DbResult<T>> + Send>;

/// Wraps a closure as an `Op`. Passing the closure through this bound lets the
/// compiler infer its higher-ranked lifetime.
pub fn op<T, F>(f: F) -> Op<T>
where
    F: for<'a> FnOnce(&'a mut DbConn) -> BoxFuture<'a, DbResult<T>> + Send + 'static,
{
    Box::new(f)
}

pub struct Backend {
    runtime: tokio::runtime::Runtime,
    slots: Mutex<HashMap<SessionKey, Arc<Slot>>>,
    passwords: Mutex<HashMap<Uuid, String>>,
    tx: mpsc::Sender<Handler>,
    rx: mpsc::Receiver<Handler>,
    ctx: eframe::egui::Context,
}

impl Backend {
    pub fn new(ctx: eframe::egui::Context) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("rimble-db")
            .enable_all()
            .build()?;
        let (tx, rx) = mpsc::channel();
        Ok(Self { runtime, slots: Mutex::default(), passwords: Mutex::default(), tx, rx, ctx })
    }

    /// Lets background work ask for a redraw (e.g. to show progress).
    pub fn repaint_handle(&self) -> eframe::egui::Context {
        self.ctx.clone()
    }

    /// Applies finished work to the state. Call once per frame.
    pub fn drain(&self, state: &mut State) {
        while let Ok(handler) = self.rx.try_recv() {
            handler(state, self);
        }
    }

    /// Password from the in-memory cache, else the Keychain.
    pub fn password(&self, id: Uuid) -> Result<String, String> {
        if let Some(p) = lock(&self.passwords).get(&id) {
            return Ok(p.clone());
        }
        let password = secrets::load_password(id)?;
        lock(&self.passwords).insert(id, password.clone());
        Ok(password)
    }

    pub fn set_password(&self, id: Uuid, password: &str) -> Result<(), String> {
        secrets::save_password(id, password)?;
        lock(&self.passwords).insert(id, password.to_owned());
        Ok(())
    }

    /// Fills the password cache without touching the Keychain.
    #[cfg(feature = "dev-tools")]
    pub fn preset_password(&self, id: Uuid, password: &str) {
        lock(&self.passwords).insert(id, password.to_owned());
    }

    pub fn forget_password(&self, id: Uuid) -> Result<(), String> {
        lock(&self.passwords).remove(&id);
        secrets::delete_password(id)
    }

    /// Runs blocking work (no database session) off the UI thread, e.g. downloads.
    pub fn run_blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&mut State, &Backend, T) + Send + 'static,
    ) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        self.runtime.spawn_blocking(move || {
            let result = work();
            let _ = tx.send(Box::new(move |s, b| done(s, b, result)));
            ctx.request_repaint();
        });
    }

    /// Runs `op` on the session `key` and passes the result to `done` on the UI thread.
    pub fn run<T: Send + 'static>(
        &self,
        config: &ConnectionConfig,
        key: SessionKey,
        op: Op<T>,
        done: impl FnOnce(&mut State, &Backend, Result<T, String>) + Send + 'static,
    ) {
        let password = match self.password(config.id) {
            Ok(p) => p,
            Err(e) => return self.send(Box::new(move |s, b| done(s, b, Err(e)))),
        };
        let slot = self.slot(&key);
        let config = config.clone();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        self.runtime.spawn(async move {
            let result = run_on_slot(&slot, &config, &password, key.database.as_deref(), op).await;
            let result = result.map_err(|e| e.message);
            let _ = tx.send(Box::new(move |s, b| done(s, b, result)));
            ctx.request_repaint();
        });
    }

    /// Opens a throwaway connection to check settings, then closes it.
    pub fn test_connection(
        &self,
        config: ConnectionConfig,
        password: String,
        done: impl FnOnce(&mut State, Result<String, String>) + Send + 'static,
    ) {
        let version = op(|conn| {
            Box::pin(async move {
                let version = match conn.query("SELECT version()", 1).await?.outcome {
                    rimble_core::result::QueryOutcome::Rows(rs) => {
                        rs.rows.into_iter().next().and_then(|r| r.into_iter().next().flatten()).unwrap_or_default()
                    }
                    rimble_core::result::QueryOutcome::Affected(_) => String::new(),
                };
                Ok::<_, DbError>(version)
            })
        });
        self.run_unsaved(config, password, version, done);
    }

    /// Lists the databases of a connection being edited (not saved yet).
    pub fn fetch_databases(
        &self,
        config: ConnectionConfig,
        password: String,
        done: impl FnOnce(&mut State, Result<Vec<String>, String>) + Send + 'static,
    ) {
        self.run_unsaved(config, password, op(|conn| Box::pin(conn.list_databases())), done);
    }

    /// Runs `work` on a one-off connection opened from form values, then closes it.
    fn run_unsaved<T: Send + 'static>(
        &self,
        config: ConnectionConfig,
        password: String,
        work: Op<T>,
        done: impl FnOnce(&mut State, Result<T, String>) + Send + 'static,
    ) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        self.runtime.spawn(async move {
            let result = async {
                let mut conn = DbConn::open(&config, &password, None).await?;
                let result = work(&mut conn).await;
                conn.close().await;
                result
            }
            .await
            .map_err(|e| e.message);
            let _ = tx.send(Box::new(move |s, _| done(s, result)));
            ctx.request_repaint();
        });
    }

    /// Asks the server to stop whatever is running on `key`.
    pub fn cancel(&self, key: &SessionKey) {
        let canceller = lock(&self.slots).get(key).and_then(|slot| lock(&slot.canceller).clone());
        if let Some(c) = canceller {
            self.runtime.spawn(async move {
                // If cancelling fails the query simply runs to completion.
                let _ = c.cancel().await;
            });
        }
    }

    /// Closes every session of a connection (after editing or deleting it).
    pub fn close_connection(&self, connection: Uuid) {
        self.close_where(|k| k.connection == connection);
    }

    /// Closes the tree/table sessions but keeps query tabs' own sessions (and their transactions).
    pub fn close_shared_sessions(&self, connection: Uuid) {
        self.close_where(|k| k.connection == connection && k.owner.is_none());
    }

    pub fn close_session(&self, key: &SessionKey) {
        self.close_where(|k| k == key);
    }

    fn close_where(&self, matches: impl Fn(&SessionKey) -> bool) {
        let removed: Vec<Arc<Slot>> = {
            let mut slots = lock(&self.slots);
            let keys: Vec<SessionKey> = slots.keys().filter(|k| matches(k)).cloned().collect();
            keys.iter().filter_map(|k| slots.remove(k)).collect()
        };
        for slot in removed {
            self.runtime.spawn(async move {
                if let Some(conn) = slot.session.lock().await.conn.take() {
                    conn.close().await;
                }
            });
        }
    }

    fn slot(&self, key: &SessionKey) -> Arc<Slot> {
        lock(&self.slots)
            .entry(key.clone())
            .or_insert_with(|| {
                Arc::new(Slot {
                    session: tokio::sync::Mutex::new(Session { conn: None, last_used: Instant::now() }),
                    canceller: Mutex::new(None),
                })
            })
            .clone()
    }

    fn send(&self, handler: Handler) {
        let _ = self.tx.send(handler);
        self.ctx.request_repaint();
    }
}

async fn run_on_slot<T>(
    slot: &Slot,
    config: &ConnectionConfig,
    password: &str,
    database: Option<&str>,
    op: Op<T>,
) -> DbResult<T> {
    let mut session = slot.session.lock().await;
    let idle = session.last_used.elapsed() > IDLE_CHECK_AFTER;
    if idle && let Some(conn) = session.conn.as_mut()
        && let Err(e) = conn.query("SELECT 1", 1).await
            && e.connection_lost {
                session.conn = None;
            }
    if session.conn.is_none() {
        let conn = DbConn::open(config, password, database).await?;
        *lock(&slot.canceller) = Some(conn.canceller(config, password));
        session.conn = Some(conn);
    }
    let conn = session.conn.as_mut().ok_or_else(|| DbError::lost("接続がありません"))?;
    let result = op(conn).await;
    session.last_used = Instant::now();
    if let Err(e) = &result
        && e.connection_lost {
            session.conn = None;
        }
    result
}

/// Locks a std mutex, recovering the data if a panicking thread poisoned it.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
