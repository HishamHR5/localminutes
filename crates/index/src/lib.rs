//! SQLite index (section 11). Everything in it comes from the vault and the
//! voiceprint file, so `reindex --full` can rebuild it at any time.

pub mod parse;
pub mod sync;
pub mod voiceprints;

use std::path::{Path, PathBuf};
use std::sync::Once;

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

pub use parse::{ParsedMeeting, ParsedTurn};
pub use voiceprints::VoiceprintStore;

/// Text embeddings for semantic search (the summary engine in the app).
pub trait Embedder {
    fn model(&self) -> &str;
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>>;
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS meetings (
  lm_id TEXT PRIMARY KEY,
  note_path TEXT NOT NULL,
  transcript_path TEXT,
  title TEXT NOT NULL,
  date TEXT NOT NULL, start TEXT, end TEXT,
  duration_min INTEGER,
  status TEXT NOT NULL,
  audio_dir TEXT,
  content_hash TEXT,
  speakers TEXT NOT NULL DEFAULT '[]',
  summary TEXT
);
CREATE TABLE IF NOT EXISTS people (
  lm_person_id TEXT PRIMARY KEY,
  note_path TEXT NOT NULL,
  name TEXT NOT NULL,
  is_me INTEGER NOT NULL DEFAULT 0,
  voiceprint BLOB,
  samples INTEGER NOT NULL DEFAULT 0,
  aliases TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE IF NOT EXISTS segments (
  id INTEGER PRIMARY KEY,
  lm_id TEXT REFERENCES meetings(lm_id) ON DELETE CASCADE,
  block_id TEXT NOT NULL,
  lm_person_id TEXT,
  speaker TEXT NOT NULL DEFAULT '',
  start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL,
  text TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS segments_lm ON segments(lm_id, start_ms);
CREATE TABLE IF NOT EXISTS action_items (
  ai_id TEXT NOT NULL,
  lm_id TEXT REFERENCES meetings(lm_id) ON DELETE CASCADE,
  task TEXT NOT NULL, owner TEXT, due TEXT,
  block_id TEXT, done INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (lm_id, ai_id)
);
CREATE VIRTUAL TABLE IF NOT EXISTS segments_fts USING fts5(text, content='segments', content_rowid='id');
CREATE TRIGGER IF NOT EXISTS segments_ai AFTER INSERT ON segments BEGIN
  INSERT INTO segments_fts(rowid, text) VALUES (new.id, new.text);
END;
CREATE TRIGGER IF NOT EXISTS segments_ad AFTER DELETE ON segments BEGIN
  INSERT INTO segments_fts(segments_fts, rowid, text) VALUES ('delete', old.id, old.text);
END;
CREATE TRIGGER IF NOT EXISTS segments_au AFTER UPDATE ON segments BEGIN
  INSERT INTO segments_fts(segments_fts, rowid, text) VALUES ('delete', old.id, old.text);
  INSERT INTO segments_fts(rowid, text) VALUES (new.id, new.text);
END;
CREATE TABLE IF NOT EXISTS chunks (
  id INTEGER PRIMARY KEY,
  lm_id TEXT REFERENCES meetings(lm_id) ON DELETE CASCADE,
  kind TEXT NOT NULL,
  block_id TEXT,
  start_ms INTEGER, end_ms INTEGER,
  text TEXT NOT NULL,
  hash TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS chunks_lm ON chunks(lm_id);
CREATE TABLE IF NOT EXISTS embed_cache (
  hash TEXT NOT NULL, model TEXT NOT NULL, vec BLOB NOT NULL,
  PRIMARY KEY (hash, model)
);
"#;

/// Words per transcript chunk and overlap (section 8 step 10).
const CHUNK_WORDS: usize = 300;
const CHUNK_OVERLAP: usize = 50;

fn register_sqlite_vec() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: `sqlite3_vec_init` is the extension entry point that SQLite
        // expects; the sqlite-vec crate documents this registration.
        unsafe {
            rusqlite::ffi::sqlite3_auto_extension(Some(std::mem::transmute::<
                *const (),
                unsafe extern "C" fn(
                    *mut rusqlite::ffi::sqlite3,
                    *mut *mut std::os::raw::c_char,
                    *const rusqlite::ffi::sqlite3_api_routines,
                ) -> std::os::raw::c_int,
            >(sqlite_vec::sqlite3_vec_init as *const ())));
        }
    });
}

pub fn f32_blob(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub fn blob_f32(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect()
}

fn text_hash(model: &str, text: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(model.as_bytes());
    h.update([0]);
    h.update(text.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn name_of(path: &str) -> String {
    Path::new(path).file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PersonRow {
    pub lm_person_id: String,
    pub note_path: String,
    pub name: String,
    pub is_me: bool,
    pub aliases: Vec<String>,
    pub samples: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MeetingRow {
    pub lm_id: String,
    pub note_path: String,
    pub note_name: String,
    pub transcript_path: Option<String>,
    pub transcript_name: Option<String>,
    pub title: String,
    pub date: String,
    pub start: Option<String>,
    pub end: Option<String>,
    pub duration_min: Option<i64>,
    pub status: String,
    pub audio_dir: Option<String>,
    pub speakers: Vec<String>,
    pub summary: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hit {
    pub lm_id: String,
    pub title: String,
    pub date: String,
    pub meeting_note: String,
    pub transcript_note: Option<String>,
    pub block_id: Option<String>,
    pub start_ms: Option<i64>,
    pub speaker: Option<String>,
    pub text: String,
    /// Higher is better.
    pub score: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ActionRow {
    pub lm_id: String,
    pub ai_id: String,
    pub task: String,
    pub owner: Option<String>,
    pub due: Option<String>,
    pub block_id: Option<String>,
    /// Start of the transcript line `block_id`.
    pub start_ms: Option<i64>,
    pub done: bool,
    pub meeting_note: String,
    pub transcript_note: Option<String>,
    pub date: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VoiceSampleRow {
    pub lm_person_id: String,
    pub lm_id: String,
    pub title: String,
    pub date: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SegmentRow {
    pub block_id: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub speaker: String,
    pub text: String,
}

#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub struct TextFilter<'a> {
    pub date_from: Option<&'a str>,
    pub date_to: Option<&'a str>,
    pub person: Option<&'a str>,
}

pub struct Index {
    pub conn: Connection,
    pub path: PathBuf,
}

impl Index {
    pub fn open(path: &Path) -> Result<Self> {
        register_sqlite_vec();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path).with_context(|| format!("cannot open {}", path.display()))?;
        Self::init(conn, path.to_path_buf())
    }

    pub fn open_in_memory() -> Result<Self> {
        register_sqlite_vec();
        Self::init(Connection::open_in_memory()?, PathBuf::from(":memory:"))
    }

    fn init(conn: Connection, path: PathBuf) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;")?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn, path })
    }

    fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    /// Removes all derived data (keeps the embedding cache).
    pub fn clear(&mut self) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute_batch(
            "DELETE FROM action_items; DELETE FROM segments; DELETE FROM chunks; DELETE FROM meetings; DELETE FROM people;",
        )?;
        let has_vec: bool =
            tx.query_row("SELECT count(*) FROM sqlite_master WHERE name = 'vec_chunks'", [], |r| r.get::<_, i64>(0))? > 0;
        if has_vec {
            tx.execute("DELETE FROM vec_chunks", [])?;
        }
        tx.commit()?;
        Ok(())
    }

    // ------------------------------------------------------------ people

    pub fn upsert_person(&self, p: &PersonRow) -> Result<()> {
        self.conn.execute(
            "INSERT INTO people(lm_person_id, note_path, name, is_me, aliases) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(lm_person_id) DO UPDATE SET note_path = excluded.note_path, name = excluded.name,
               is_me = excluded.is_me, aliases = excluded.aliases",
            params![p.lm_person_id, p.note_path, p.name, p.is_me, serde_json::to_string(&p.aliases)?],
        )?;
        Ok(())
    }

    pub fn remove_person(&self, id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM people WHERE lm_person_id = ?1", [id])?;
        Ok(())
    }

    pub fn set_voiceprint(&self, id: &str, embedding: &[f32], samples: u32) -> Result<()> {
        self.conn.execute(
            "UPDATE people SET voiceprint = ?2, samples = ?3 WHERE lm_person_id = ?1",
            params![id, f32_blob(embedding), samples],
        )?;
        Ok(())
    }

    /// Copies all voiceprints of the store into the people rows.
    pub fn sync_voiceprints(&self, store: &VoiceprintStore) -> Result<()> {
        self.conn.execute("UPDATE people SET voiceprint = NULL, samples = 0", [])?;
        for (id, vp) in &store.people {
            self.set_voiceprint(id, &vp.embedding, vp.samples)?;
        }
        Ok(())
    }

    pub fn people(&self) -> Result<Vec<PersonRow>> {
        let mut st =
            self.conn.prepare("SELECT lm_person_id, note_path, name, is_me, aliases, samples FROM people ORDER BY name")?;
        let rows = st.query_map([], |r| {
            let aliases: String = r.get(4)?;
            Ok(PersonRow {
                lm_person_id: r.get(0)?,
                note_path: r.get(1)?,
                name: r.get(2)?,
                is_me: r.get(3)?,
                aliases: serde_json::from_str(&aliases).unwrap_or_default(),
                samples: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The person for a name or alias (case-insensitive).
    pub fn person_by_name(&self, name: &str) -> Result<Option<PersonRow>> {
        let n = name.trim().to_lowercase();
        Ok(self.people()?.into_iter().find(|p| p.name.to_lowercase() == n || p.aliases.iter().any(|a| a.to_lowercase() == n)))
    }

    // ------------------------------------------------------------ meetings

    /// Indexes one meeting from its notes. Replaces the old rows.
    pub fn index_meeting(
        &mut self,
        m: &ParsedMeeting,
        note_path: &Path,
        transcript_path: Option<&Path>,
        turns: &[ParsedTurn],
        embedder: Option<&dyn Embedder>,
    ) -> Result<()> {
        let people = self.people()?;
        let person_of = |name: &str| {
            let n = name.to_lowercase();
            people
                .iter()
                .find(|p| p.name.to_lowercase() == n || p.aliases.iter().any(|a| a.to_lowercase() == n))
                .map(|p| p.lm_person_id.clone())
        };
        let hash = {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            use std::hash::{Hash, Hasher};
            format!("{m:?}{turns:?}").hash(&mut h);
            format!("{:016x}", h.finish())
        };
        let chunks = make_chunks(m, turns);
        let tx = self.conn.transaction()?;
        delete_meeting_rows(&tx, &m.lm_id)?;
        tx.execute(
            "INSERT INTO meetings(lm_id, note_path, transcript_path, title, date, start, end, duration_min, status, audio_dir, content_hash, speakers, summary)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                m.lm_id,
                note_path.to_string_lossy(),
                transcript_path.map(|p| p.to_string_lossy().into_owned()),
                m.title,
                m.date,
                m.start,
                m.end,
                m.duration_min,
                m.status,
                m.audio_dir,
                hash,
                serde_json::to_string(&m.speakers)?,
                m.summary,
            ],
        )?;
        for t in turns {
            tx.execute(
                "INSERT INTO segments(lm_id, block_id, lm_person_id, speaker, start_ms, end_ms, text) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![m.lm_id, t.block_id, person_of(&t.speaker), t.speaker, t.start_ms as i64, t.end_ms as i64, t.text],
            )?;
        }
        for a in &m.actions {
            tx.execute(
                "INSERT OR REPLACE INTO action_items(ai_id, lm_id, task, owner, due, block_id, done) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![a.ai_id, m.lm_id, a.task, a.owner, a.due, a.block_id, a.done],
            )?;
        }
        for c in &chunks {
            tx.execute(
                "INSERT INTO chunks(lm_id, kind, block_id, start_ms, end_ms, text, hash) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![m.lm_id, c.kind, c.block_id, c.start_ms.map(|v| v as i64), c.end_ms.map(|v| v as i64), c.text, ""],
            )?;
        }
        tx.commit()?;
        if let Some(e) = embedder
            && let Err(err) = self.embed_meeting(&m.lm_id, e)
        {
            tracing::warn!(lm_id = %m.lm_id, error = %err, "no text embeddings; semantic search skips this meeting");
        }
        Ok(())
    }

    fn ensure_vec_table(&self, model: &str, dim: usize) -> Result<()> {
        let want = format!("cosine:{model}:{dim}");
        if self.meta("vec_model")?.as_deref() == Some(want.as_str()) {
            return Ok(());
        }
        self.conn.execute_batch(&format!(
            "DROP TABLE IF EXISTS vec_chunks; CREATE VIRTUAL TABLE vec_chunks USING vec0(embedding float[{dim}] distance_metric=cosine);"
        ))?;
        self.set_meta("vec_model", &want)?;
        Ok(())
    }

    /// Computes (or takes from the cache) the embeddings of one meeting's chunks.
    pub fn embed_meeting(&mut self, lm_id: &str, embedder: &dyn Embedder) -> Result<()> {
        let model = embedder.model().to_string();
        let rows: Vec<(i64, String)> = {
            let mut st = self.conn.prepare("SELECT id, text FROM chunks WHERE lm_id = ?1 ORDER BY id")?;
            st.query_map([lm_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
        };
        let mut vecs: Vec<Option<Vec<f32>>> = Vec::with_capacity(rows.len());
        let mut missing = Vec::new();
        for (i, (_, text)) in rows.iter().enumerate() {
            let h = text_hash(&model, text);
            let cached: Option<Vec<u8>> = self
                .conn
                .query_row("SELECT vec FROM embed_cache WHERE hash = ?1 AND model = ?2", params![h, model], |r| r.get(0))
                .optional()?;
            vecs.push(cached.map(|b| blob_f32(&b)));
            if vecs[i].is_none() {
                missing.push(i);
            }
        }
        for batch in missing.chunks(32) {
            let texts: Vec<String> = batch.iter().map(|&i| rows[i].1.clone()).collect();
            let out = embedder.embed(&texts)?;
            for (&i, v) in batch.iter().zip(out) {
                self.conn.execute(
                    "INSERT OR REPLACE INTO embed_cache(hash, model, vec) VALUES (?1, ?2, ?3)",
                    params![text_hash(&model, &rows[i].1), model, f32_blob(&v)],
                )?;
                vecs[i] = Some(v);
            }
        }
        let Some(dim) = vecs.iter().flatten().map(Vec::len).next() else { return Ok(()) };
        self.ensure_vec_table(&model, dim)?;
        let tx = self.conn.transaction()?;
        for ((id, text), v) in rows.iter().zip(vecs) {
            let v = v.unwrap_or_default();
            if v.len() != dim {
                continue;
            }
            tx.execute("DELETE FROM vec_chunks WHERE rowid = ?1", [id])?;
            tx.execute("INSERT INTO vec_chunks(rowid, embedding) VALUES (?1, ?2)", params![id, f32_blob(&v)])?;
            tx.execute("UPDATE chunks SET hash = ?2 WHERE id = ?1", params![id, text_hash(&model, text)])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remove_meeting(&mut self, lm_id: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        delete_meeting_rows(&tx, lm_id)?;
        tx.commit()?;
        Ok(())
    }

    pub fn meetings(&self) -> Result<Vec<MeetingRow>> {
        self.meetings_where("1 = 1", [])
    }

    pub fn meeting(&self, lm_id: &str) -> Result<Option<MeetingRow>> {
        Ok(self.meetings_where("lm_id = ?1", [lm_id])?.into_iter().next())
    }

    pub fn meeting_by_path(&self, path: &Path) -> Result<Option<MeetingRow>> {
        let p = path.to_string_lossy().into_owned();
        Ok(self.meetings_where("note_path = ?1 OR transcript_path = ?1", [p])?.into_iter().next())
    }

    fn meetings_where<P: rusqlite::Params>(&self, cond: &str, p: P) -> Result<Vec<MeetingRow>> {
        let sql = format!(
            "SELECT lm_id, note_path, transcript_path, title, date, start, end, duration_min, status, audio_dir, speakers, summary
             FROM meetings WHERE {cond} ORDER BY date DESC, start DESC"
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(p, |r| {
            let note_path: String = r.get(1)?;
            let transcript_path: Option<String> = r.get(2)?;
            let speakers: String = r.get(10)?;
            Ok(MeetingRow {
                lm_id: r.get(0)?,
                note_name: name_of(&note_path),
                note_path,
                transcript_name: transcript_path.as_deref().map(name_of),
                transcript_path,
                title: r.get(3)?,
                date: r.get(4)?,
                start: r.get(5)?,
                end: r.get(6)?,
                duration_min: r.get(7)?,
                status: r.get(8)?,
                audio_dir: r.get(9)?,
                speakers: serde_json::from_str(&speakers).unwrap_or_default(),
                summary: r.get(11)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn person_by_path(&self, path: &Path) -> Result<Option<PersonRow>> {
        let p = path.to_string_lossy();
        Ok(self.people()?.into_iter().find(|r| r.note_path == p))
    }

    // ------------------------------------------------------------ queries

    /// Keyword search (FTS5, bm25 rank).
    pub fn search_text(&self, query: &str, filter: TextFilter, limit: usize) -> Result<Vec<Hit>> {
        let q = fts_query(query);
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let person = match filter.person {
            Some(p) => Some(self.person_by_name(p)?.map(|r| r.lm_person_id).unwrap_or_else(|| format!("name:{p}"))),
            None => None,
        };
        let mut st = self.conn.prepare(
            "SELECT m.lm_id, m.title, m.date, m.note_path, m.transcript_path, s.block_id, s.start_ms, s.speaker, s.text, bm25(segments_fts)
             FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid JOIN meetings m ON m.lm_id = s.lm_id
             WHERE segments_fts MATCH ?1
               AND (?2 IS NULL OR m.date >= ?2) AND (?3 IS NULL OR m.date <= ?3)
               AND (?4 IS NULL OR s.lm_person_id = ?4 OR lower(s.speaker) = lower(substr(?4, 6)))
             ORDER BY bm25(segments_fts) LIMIT ?5",
        )?;
        let rows = st.query_map(params![q, filter.date_from, filter.date_to, person, limit as i64], |r| {
            let note: String = r.get(3)?;
            let tr: Option<String> = r.get(4)?;
            let rank: f64 = r.get(9)?;
            Ok(Hit {
                lm_id: r.get(0)?,
                title: r.get(1)?,
                date: r.get(2)?,
                meeting_note: name_of(&note),
                transcript_note: tr.as_deref().map(name_of),
                block_id: r.get(5)?,
                start_ms: r.get(6)?,
                speaker: r.get(7)?,
                text: r.get(8)?,
                score: -rank,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Nearest chunks to a query embedding (sqlite-vec).
    pub fn search_vector(&self, embedding: &[f32], k: usize) -> Result<Vec<Hit>> {
        let Some(model) = self.meta("vec_model")? else { return Ok(Vec::new()) };
        if !model.ends_with(&format!(":{}", embedding.len())) {
            return Ok(Vec::new());
        }
        let mut st = self.conn.prepare(
            "SELECT m.lm_id, m.title, m.date, m.note_path, m.transcript_path, c.block_id, c.start_ms, c.kind, c.text, v.distance
             FROM (SELECT rowid, distance FROM vec_chunks WHERE embedding MATCH ?1 AND k = ?2) v
             JOIN chunks c ON c.id = v.rowid JOIN meetings m ON m.lm_id = c.lm_id
             ORDER BY v.distance",
        )?;
        let rows = st.query_map(params![f32_blob(embedding), k as i64], |r| {
            let note: String = r.get(3)?;
            let tr: Option<String> = r.get(4)?;
            let kind: String = r.get(7)?;
            let d: f64 = r.get(9)?;
            Ok(Hit {
                lm_id: r.get(0)?,
                title: r.get(1)?,
                date: r.get(2)?,
                meeting_note: name_of(&note),
                transcript_note: tr.as_deref().map(name_of),
                block_id: r.get(5)?,
                start_ms: r.get(6)?,
                speaker: (kind == "summary").then(|| "summary".to_string()),
                text: r.get(8)?,
                // Cosine distance: 1 - distance is the cosine similarity.
                score: 1.0 - d,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn transcript_range(&self, lm_id: &str, start_ms: i64, end_ms: i64) -> Result<Vec<SegmentRow>> {
        let mut st = self.conn.prepare(
            "SELECT block_id, start_ms, end_ms, speaker, text FROM segments
             WHERE lm_id = ?1 AND end_ms >= ?2 AND start_ms <= ?3 ORDER BY start_ms",
        )?;
        let rows = st.query_map(params![lm_id, start_ms, end_ms], |r| {
            Ok(SegmentRow { block_id: r.get(0)?, start_ms: r.get(1)?, end_ms: r.get(2)?, speaker: r.get(3)?, text: r.get(4)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// For each person and meeting, the longest transcript line: the best
    /// sample of the voice. Newest meetings first.
    pub fn voice_samples(&self) -> Result<Vec<VoiceSampleRow>> {
        let mut st = self.conn.prepare(
            "SELECT s.lm_person_id, s.lm_id, m.title, m.date, s.start_ms, s.end_ms, s.text FROM (
                 SELECT *, row_number() OVER (PARTITION BY lm_person_id, lm_id ORDER BY length(text) DESC, start_ms) AS n
                 FROM segments WHERE lm_person_id IS NOT NULL
             ) s JOIN meetings m ON m.lm_id = s.lm_id
             WHERE s.n = 1 ORDER BY m.date DESC, m.start DESC, s.lm_id",
        )?;
        let rows = st.query_map([], |r| {
            Ok(VoiceSampleRow {
                lm_person_id: r.get(0)?,
                lm_id: r.get(1)?,
                title: r.get(2)?,
                date: r.get(3)?,
                start_ms: r.get(4)?,
                end_ms: r.get(5)?,
                text: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn action_items(&self, owner: Option<&str>, done: Option<bool>) -> Result<Vec<ActionRow>> {
        let mut st = self.conn.prepare(
            "SELECT a.lm_id, a.ai_id, a.task, a.owner, a.due, a.block_id, a.done, m.note_path, m.transcript_path, m.date,
                    (SELECT s.start_ms FROM segments s WHERE s.lm_id = a.lm_id AND s.block_id = a.block_id LIMIT 1)
             FROM action_items a JOIN meetings m ON m.lm_id = a.lm_id
             WHERE (?1 IS NULL OR lower(a.owner) = lower(?1)) AND (?2 IS NULL OR a.done = ?2)
             ORDER BY m.date DESC, a.ai_id",
        )?;
        let rows = st.query_map(params![owner, done], |r| {
            let note: String = r.get(7)?;
            let tr: Option<String> = r.get(8)?;
            Ok(ActionRow {
                lm_id: r.get(0)?,
                ai_id: r.get(1)?,
                task: r.get(2)?,
                owner: r.get(3)?,
                due: r.get(4)?,
                block_id: r.get(5)?,
                done: r.get(6)?,
                meeting_note: name_of(&note),
                transcript_note: tr.as_deref().map(name_of),
                date: r.get(9)?,
                start_ms: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A stable dump of the index content (no row IDs), to compare two indexes.
    pub fn snapshot(&self) -> Result<String> {
        let mut out = String::new();
        for (sql, cols) in [
            (
                "SELECT lm_id, note_path, transcript_path, title, date, start, end, duration_min, status, audio_dir, speakers, summary FROM meetings ORDER BY lm_id",
                12,
            ),
            (
                "SELECT lm_person_id, note_path, name, is_me, hex(voiceprint), samples, aliases FROM people ORDER BY lm_person_id",
                7,
            ),
            (
                "SELECT lm_id, block_id, lm_person_id, speaker, start_ms, end_ms, text FROM segments ORDER BY lm_id, start_ms, block_id",
                7,
            ),
            ("SELECT lm_id, ai_id, task, owner, due, block_id, done FROM action_items ORDER BY lm_id, ai_id", 7),
            ("SELECT lm_id, kind, block_id, start_ms, end_ms, text FROM chunks ORDER BY lm_id, kind, start_ms, text", 6),
        ] {
            let mut st = self.conn.prepare(sql)?;
            let mut rows = st.query([])?;
            while let Some(r) = rows.next()? {
                let vals: Vec<String> = (0..cols)
                    .map(|i| match r.get_ref(i) {
                        Ok(rusqlite::types::ValueRef::Text(t)) => String::from_utf8_lossy(t).into_owned(),
                        Ok(rusqlite::types::ValueRef::Blob(b)) => format!("{b:02x?}"),
                        Ok(v) => format!("{v:?}"),
                        Err(_) => String::new(),
                    })
                    .collect();
                out.push_str(&vals.join("|"));
                out.push('\n');
            }
            out.push_str("--\n");
        }
        Ok(out)
    }
}

fn delete_meeting_rows(tx: &rusqlite::Transaction, lm_id: &str) -> Result<()> {
    let has_vec: bool =
        tx.query_row("SELECT count(*) FROM sqlite_master WHERE name = 'vec_chunks'", [], |r| r.get::<_, i64>(0))? > 0;
    if has_vec {
        tx.execute("DELETE FROM vec_chunks WHERE rowid IN (SELECT id FROM chunks WHERE lm_id = ?1)", [lm_id])?;
    }
    tx.execute("DELETE FROM chunks WHERE lm_id = ?1", [lm_id])?;
    tx.execute("DELETE FROM segments WHERE lm_id = ?1", [lm_id])?;
    tx.execute("DELETE FROM action_items WHERE lm_id = ?1", [lm_id])?;
    tx.execute("DELETE FROM meetings WHERE lm_id = ?1", [lm_id])?;
    Ok(())
}

/// Makes an FTS5 query from free text: each word is a quoted term (no syntax errors).
pub fn fts_query(text: &str) -> String {
    text.split_whitespace()
        .map(|w| w.chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == '\'').collect::<String>())
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{}\"", w.replace('"', "")))
        .collect::<Vec<_>>()
        .join(" ")
}

struct Chunk {
    kind: &'static str,
    block_id: Option<String>,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
    text: String,
}

/// Transcript chunks of about 300 words with 50 words overlap, plus one chunk
/// per summary item.
fn make_chunks(m: &ParsedMeeting, turns: &[ParsedTurn]) -> Vec<Chunk> {
    let mut words: Vec<(usize, String)> = Vec::new();
    for (i, t) in turns.iter().enumerate() {
        words.push((i, format!("{}:", t.speaker)));
        for w in t.text.split_whitespace() {
            words.push((i, w.to_string()));
        }
    }
    let mut out = Vec::new();
    let mut start = 0;
    while start < words.len() {
        let end = (start + CHUNK_WORDS).min(words.len());
        let slice = &words[start..end];
        let (first, last) = (&turns[slice[0].0], &turns[slice[slice.len() - 1].0]);
        out.push(Chunk {
            kind: "transcript",
            block_id: Some(first.block_id.clone()),
            start_ms: Some(first.start_ms),
            end_ms: Some(last.end_ms),
            text: format!("{} ({}): {}", m.title, m.date, slice.iter().map(|(_, w)| w.as_str()).collect::<Vec<_>>().join(" ")),
        });
        if end == words.len() {
            break;
        }
        start = end - CHUNK_OVERLAP;
    }
    if let Some(s) = &m.summary {
        for (text, block_id) in parse::summary_items(s) {
            let start_ms = block_id.as_ref().and_then(|b| turns.iter().find(|t| &t.block_id == b)).map(|t| t.start_ms);
            out.push(Chunk {
                kind: "summary",
                block_id,
                start_ms,
                end_ms: start_ms,
                text: format!("{} ({}): {text}", m.title, m.date),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests;
