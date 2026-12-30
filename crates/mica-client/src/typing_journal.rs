//! What the user typed that is not saved elsewhere yet, written down key by key.
//!
//! Everything else that saves a page waits for a pause in typing. An entry is
//! stored as it is written and removed once the edit is safe, so a crash loses
//! nothing. Desktop: a small SQLite file next to the vault. Web: IndexedDB, whose
//! commits outlive the browser process; `localStorage` reaches the disk seconds late.
//!
//! Entries belong to one run of the app. The next run takes over what a gone run
//! left. In a browser other tabs may still be running: each holds a Web Lock that
//! the browser releases the moment the tab is gone, however it went.

use uuid::Uuid;

/// `(run, sequence number)`; within a run, entries are read back in this order.
pub type EntryKey = (Uuid, u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredEntry {
  pub key: EntryKey,
  pub body: String,
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::TypingJournal;
#[cfg(target_arch = "wasm32")]
pub use web::TypingJournal;

#[cfg(not(target_arch = "wasm32"))]
mod native {
  use std::{path::Path, rc::Rc};

  use rusqlite::{Connection, params};
  use uuid::Uuid;

  use super::{EntryKey, StoredEntry};

  const FILE_NAME: &str = "typing.db";

  #[derive(Clone)]
  pub struct TypingJournal {
    run: Uuid,
    db: Rc<Connection>,
  }

  impl TypingJournal {
    /// Open the journal kept in `dir`, or one that is gone with the process.
    pub fn open(dir: Option<&Path>) -> Self {
      let db = dir
        .and_then(|dir| Self::connect(&dir.join(FILE_NAME)).ok())
        .unwrap_or_else(|| {
          let db = Connection::open_in_memory().expect("in-memory SQLite");
          Self::prepare(&db).expect("in-memory SQLite");
          db
        });
      Self {
        run: Uuid::new_v4(),
        db: Rc::new(db),
      }
    }

    fn connect(path: &Path) -> rusqlite::Result<Connection> {
      let db = Connection::open(path)?;
      Self::prepare(&db)?;
      Ok(db)
    }

    fn prepare(db: &Connection) -> rusqlite::Result<()> {
      db.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         CREATE TABLE IF NOT EXISTS entries (
           run TEXT NOT NULL, seq INTEGER NOT NULL, body TEXT NOT NULL,
           PRIMARY KEY (run, seq)
         ) WITHOUT ROWID;",
      )
    }

    pub fn run(&self) -> Uuid {
      self.run
    }

    /// Write an entry of this run, replacing the one with the same number.
    pub fn put(&self, seq: u64, body: &str) {
      let _ = self
        .db
        .prepare_cached("INSERT OR REPLACE INTO entries (run, seq, body) VALUES (?1, ?2, ?3)")
        .and_then(|mut s| s.execute(params![self.run.to_string(), seq as i64, body]));
    }

    pub fn remove(&self, keys: &[EntryKey]) {
      let Ok(tx) = self.db.unchecked_transaction() else {
        return;
      };
      for (run, seq) in keys {
        let _ = tx
          .prepare_cached("DELETE FROM entries WHERE run = ?1 AND seq = ?2")
          .and_then(|mut s| s.execute(params![run.to_string(), *seq as i64]));
      }
      let _ = tx.commit();
    }

    /// Everything earlier runs left: only one instance runs at a time.
    pub fn left_behind(&self) -> Vec<StoredEntry> {
      let read = || -> rusqlite::Result<Vec<StoredEntry>> {
        self
          .db
          .prepare("SELECT run, seq, body FROM entries WHERE run <> ?1 ORDER BY run, seq")?
          .query_map([self.run.to_string()], |row| {
            Ok(StoredEntry {
              key: (
                Uuid::parse_str(&row.get::<_, String>(0)?).unwrap_or_default(),
                row.get::<_, i64>(1)? as u64,
              ),
              body: row.get(2)?,
            })
          })?
          .collect()
      };
      read().unwrap_or_default()
    }
  }
}

#[cfg(target_arch = "wasm32")]
mod web {
  use std::{cell::RefCell, path::Path, rc::Rc};

  use uuid::Uuid;
  use wasm_bindgen::{JsCast, JsValue, closure::Closure};
  use wasm_bindgen_futures::{JsFuture, spawn_local};
  use web_sys::{BroadcastChannel, IdbDatabase, IdbTransactionMode, MessageEvent};

  use super::{EntryKey, StoredEntry};
  use crate::{
    web_idb::{await_idb_request, open_single_store},
    web_runtime::tab_id,
  };

  const DB_NAME: &str = "mica_typing_v1";
  const STORE: &str = "entries";
  const LOCK_PREFIX: &str = "mica-run:";
  /// Without Web Locks (plain HTTP) nothing says whether another tab is still
  /// open: one that wrote nothing for this long counts as gone.
  const SILENT_MS: f64 = 30_000.0;

  enum Op {
    Put(String, String),
    Remove(Vec<String>),
  }

  #[derive(Default)]
  struct State {
    db: Option<IdbDatabase>,
    /// Written before the database was open.
    waiting: Vec<Op>,
  }

  #[derive(Default)]
  struct Heard {
    runs: Vec<Uuid>,
    waiting: Option<js_sys::Function>,
  }

  #[derive(Clone)]
  pub struct TypingJournal {
    run: Uuid,
    tab: Rc<str>,
    /// Where a run says that it has started.
    starts: Option<BroadcastChannel>,
    heard: Rc<RefCell<Heard>>,
    state: Rc<RefCell<State>>,
  }

  impl TypingJournal {
    pub fn open(_dir: Option<&Path>) -> Self {
      let journal = Self {
        run: Uuid::new_v4(),
        tab: tab_id().into(),
        starts: BroadcastChannel::new("mica-runs").ok(),
        heard: Rc::default(),
        state: Rc::default(),
      };
      journal.listen();
      let opening = journal.clone();
      spawn_local(async move {
        // Held before anything is written, or another tab could take this run for gone.
        hold_lock(opening.run).await;
        if let Some(starts) = &opening.starts {
          let _ = starts.post_message(&opening.run.to_string().into());
        }
        opening.connect().await;
      });
      journal
    }

    async fn connect(&self) {
      let Ok(db) = open_single_store(DB_NAME, 1, STORE).await else {
        return;
      };
      let waiting = {
        let mut state = self.state.borrow_mut();
        state.db = Some(db);
        std::mem::take(&mut state.waiting)
      };
      self.write(waiting);
    }

    pub fn run(&self) -> Uuid {
      self.run
    }

    pub fn put(&self, seq: u64, body: &str) {
      let key = key_text(&(self.run, seq));
      let value = format!("{key}|{}|{}|{body}", js_sys::Date::now(), self.tab);
      self.write(vec![Op::Put(key, value)]);
    }

    pub fn remove(&self, keys: &[EntryKey]) {
      if !keys.is_empty() {
        self.write(vec![Op::Remove(keys.iter().map(key_text).collect())]);
      }
    }

    /// Hand `ops` to the browser before returning: it finishes them even if this
    /// page dies right after.
    fn write(&self, ops: Vec<Op>) {
      if ops.is_empty() {
        return;
      }
      let db = self.state.borrow().db.clone();
      let Some(db) = db else {
        self.state.borrow_mut().waiting.extend(ops);
        return;
      };
      let Ok(tx) = db.transaction_with_str_and_mode(STORE, IdbTransactionMode::Readwrite) else {
        // The browser closed the connection.
        {
          let mut state = self.state.borrow_mut();
          state.db = None;
          state.waiting.extend(ops);
        }
        let journal = self.clone();
        spawn_local(async move { journal.connect().await });
        return;
      };
      let Ok(store) = tx.object_store(STORE) else {
        return;
      };
      for op in ops {
        match op {
          Op::Put(key, value) => {
            let _ = store.put_with_key(&value.into(), &key.into());
          }
          Op::Remove(keys) => {
            for key in keys {
              let _ = store.delete(&key.into());
            }
          }
        }
      }
      // Otherwise the page itself would have to come back to commit.
      if let Ok(commit) = js_sys::Reflect::get(&tx, &"commit".into())
        && let Ok(commit) = commit.dyn_into::<js_sys::Function>()
      {
        let _ = commit.call0(&tx);
      }
    }

    /// `(time written, tab, entry)` of every run but this one.
    async fn others(&self) -> Vec<(f64, String, StoredEntry)> {
      // Where the browser refuses the database there is nothing to read.
      for _ in 0..100 {
        if self.state.borrow().db.is_some() {
          break;
        }
        sleep(50).await;
      }
      let Some(db) = self.state.borrow().db.clone() else {
        return Vec::new();
      };
      let request = db
        .transaction_with_str(STORE)
        .and_then(|tx| tx.object_store(STORE))
        .and_then(|store| store.get_all());
      let Ok(request) = request else {
        return Vec::new();
      };
      let Ok(values) = await_idb_request(&request).await else {
        return Vec::new();
      };
      js_sys::Array::from(&values)
        .iter()
        .filter_map(|value| {
          let value = value.as_string()?;
          let mut parts = value.splitn(4, '|');
          let (run, seq) = parts.next()?.split_once('/')?;
          let (at, tab, body) = (parts.next()?, parts.next()?, parts.next()?);
          Some((
            at.parse().ok()?,
            tab.to_owned(),
            StoredEntry {
              key: (Uuid::parse_str(run).ok()?, seq.parse().ok()?),
              body: body.to_owned(),
            },
          ))
        })
        .filter(|(_, _, entry)| entry.key.0 != self.run)
        .collect()
    }

    /// The runs that started since the last call; waits for one.
    pub async fn started_runs(&self) -> Vec<Uuid> {
      loop {
        let started = std::mem::take(&mut self.heard.borrow_mut().runs);
        if !started.is_empty() {
          return started;
        }
        let next = js_sys::Promise::new(&mut |done, _| {
          self.heard.borrow_mut().waiting = Some(done);
        });
        let _ = JsFuture::from(next).await;
      }
    }

    fn listen(&self) {
      let Some(starts) = &self.starts else { return };
      let heard = self.heard.clone();
      let on_message = Closure::<dyn Fn(MessageEvent)>::new(move |event: MessageEvent| {
        let run = event.data().as_string();
        let Some(run) = run.and_then(|s| Uuid::parse_str(&s).ok()) else {
          return;
        };
        let waiting = {
          let mut heard = heard.borrow_mut();
          heard.runs.push(run);
          heard.waiting.take()
        };
        if let Some(waiting) = waiting {
          let _ = waiting.call0(&JsValue::NULL);
        }
      });
      starts.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
      on_message.forget();
    }

    /// Entries of every other run, gone or not.
    pub async fn all_others(&self) -> Vec<StoredEntry> {
      let others = self.others().await;
      others.into_iter().map(|(_, _, entry)| entry).collect()
    }

    /// The other runs that are open or have entries.
    pub async fn other_runs(&self) -> Vec<Uuid> {
      let mut runs = open_runs().await.unwrap_or_default();
      runs.extend(self.others().await.iter().map(|e| e.2.key.0));
      runs.sort_unstable();
      runs.dedup();
      runs.retain(|run| *run != self.run);
      runs
    }

    /// Wait until the tab of `run` is gone, then take over what it left. No other
    /// tab gets the same entries while this one is open.
    pub async fn left_by(&self, run: Uuid) -> Vec<StoredEntry> {
      let locked = hold_lock(run).await;
      loop {
        let left: Vec<_> = self
          .others()
          .await
          .into_iter()
          .filter(|(_, _, entry)| entry.key.0 == run)
          .collect();
        let recent = left
          .iter()
          .any(|(at, tab, _)| tab.as_str() != &*self.tab && js_sys::Date::now() - at < SILENT_MS);
        if locked || !recent {
          return left.into_iter().map(|(_, _, entry)| entry).collect();
        }
        sleep(5_000).await;
      }
    }
  }

  fn key_text((run, seq): &EntryKey) -> String {
    format!("{run}/{seq:020}")
  }

  async fn sleep(ms: i32) {
    let _ = JsFuture::from(js_sys::Promise::new(&mut |done, _| {
      if let Some(window) = web_sys::window() {
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&done, ms);
      }
    }))
    .await;
  }

  fn web_locks() -> Option<JsValue> {
    let navigator = js_sys::Reflect::get(&js_sys::global(), &"navigator".into()).ok()?;
    js_sys::Reflect::get(&navigator, &"locks".into())
      .ok()
      .filter(JsValue::is_object)
  }

  /// The runs whose lock is held.
  async fn open_runs() -> Option<Vec<Uuid>> {
    let locks = web_locks()?;
    let query: js_sys::Function = js_sys::Reflect::get(&locks, &"query".into())
      .ok()?
      .dyn_into()
      .ok()?;
    let answer = JsFuture::from(
      query
        .call0(&locks)
        .ok()?
        .dyn_into::<js_sys::Promise>()
        .ok()?,
    );
    let held = js_sys::Reflect::get(&answer.await.ok()?, &"held".into()).ok()?;
    let held = js_sys::Array::from(&held);
    let runs = held.iter().filter_map(|lock| {
      let name = js_sys::Reflect::get(&lock, &"name".into()).ok()?;
      Uuid::parse_str(name.as_string()?.strip_prefix(LOCK_PREFIX)?).ok()
    });
    Some(runs.collect())
  }

  /// Wait for the Web Lock of `run` and keep it for as long as this page lives.
  /// `false` where the browser has no locks.
  async fn hold_lock(run: Uuid) -> bool {
    let request = || {
      let locks = web_locks()?;
      let request: js_sys::Function = js_sys::Reflect::get(&locks, &"request".into())
        .ok()?
        .dyn_into()
        .ok()?;
      Some((locks, request))
    };
    let Some((locks, request)) = request() else {
      return false;
    };
    let granted = js_sys::Promise::new(&mut |granted, failed| {
      let hold = Closure::once_into_js(move |_lock: JsValue| -> js_sys::Promise {
        let _ = granted.call0(&JsValue::NULL);
        js_sys::Promise::new(&mut |_, _| {})
      });
      match request.call2(&locks, &format!("{LOCK_PREFIX}{run}").into(), &hold) {
        Ok(held) => {
          if let Ok(held) = held.dyn_into::<js_sys::Promise>() {
            let failed = Closure::once_into_js(move |e: JsValue| {
              let _ = failed.call1(&JsValue::NULL, &e);
            });
            let _ = js_sys::Reflect::get(&held, &"catch".into())
              .ok()
              .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
              .map(|f| f.call1(&held, &failed));
          }
        }
        Err(e) => {
          let _ = failed.call1(&JsValue::NULL, &e);
        }
      }
    });
    JsFuture::from(granted).await.is_ok()
  }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
  use super::*;

  #[test]
  fn entries_outlive_the_run_that_wrote_them_until_removed() {
    let dir = std::env::temp_dir().join(format!("mica-typing-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let crashed = TypingJournal::open(Some(&dir));
    for (seq, body) in [(1, "a"), (2, "b"), (10, "c"), (2, "b2")] {
      crashed.put(seq, body);
    }
    assert!(crashed.left_behind().is_empty(), "its own");

    // Not closed: the process of a crashed run never gets to.
    let next = TypingJournal::open(Some(&dir));
    let left = next.left_behind();
    let bodies: Vec<_> = left.iter().map(|e| e.body.as_str()).collect();
    assert_eq!(bodies, ["a", "b2", "c"]);
    next.remove(&[left[0].key, left[2].key]);
    assert_eq!(next.left_behind(), left[1..2]);
    drop((crashed, next));
    let _ = std::fs::remove_dir_all(dir);
  }
}
