//! On-device SQLite persistence. No network, no migrations server, no ORM.
//! A company can copy `notevoice.db` and the `audio/` folder and own the
//! complete data set.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::models::*;

#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
}

/// Version stamped into `PRAGMA user_version`. Bump it whenever the schema
/// changes and add the corresponding upgrade step to `migrate`.
pub const SCHEMA_VERSION: i64 = 3;

/// The 54 preset voices shipped with Kokoro-82M v1.0. The name is the real
/// Kokoro voice id (the engine resolves it directly): the first letter is
/// the language family (a/b = English, e = Spanish, f = French, h = Hindi,
/// i = Italian, j = Japanese, p = Portuguese, z = Mandarin) and the second
/// is f/m. Seeding is additive by name (see `seed_presets`), so rows seeded
/// by an older build keep their existing database ids.
pub const PRESET_VOICES: &[(&str, &str, &str)] = &[
    // American English (a*)
    ("af_heart", "en", "Kokoro American English female voice"),
    ("af_alloy", "en", "Kokoro American English female voice"),
    ("af_aoede", "en", "Kokoro American English female voice"),
    ("af_bella", "en", "Kokoro American English female voice"),
    ("af_jessica", "en", "Kokoro American English female voice"),
    ("af_kore", "en", "Kokoro American English female voice"),
    ("af_nicole", "en", "Kokoro American English female voice"),
    ("af_nova", "en", "Kokoro American English female voice"),
    ("af_river", "en", "Kokoro American English female voice"),
    ("af_sarah", "en", "Kokoro American English female voice"),
    ("af_sky", "en", "Kokoro American English female voice"),
    ("am_adam", "en", "Kokoro American English male voice"),
    ("am_echo", "en", "Kokoro American English male voice"),
    ("am_eric", "en", "Kokoro American English male voice"),
    ("am_fenrir", "en", "Kokoro American English male voice"),
    ("am_liam", "en", "Kokoro American English male voice"),
    ("am_michael", "en", "Kokoro American English male voice"),
    ("am_onyx", "en", "Kokoro American English male voice"),
    ("am_puck", "en", "Kokoro American English male voice"),
    ("am_santa", "en", "Kokoro American English male voice"),
    // British English (b*)
    ("bf_alice", "en", "Kokoro British English female voice"),
    ("bf_emma", "en", "Kokoro British English female voice"),
    ("bf_isabella", "en", "Kokoro British English female voice"),
    ("bf_lily", "en", "Kokoro British English female voice"),
    ("bm_daniel", "en", "Kokoro British English male voice"),
    ("bm_fable", "en", "Kokoro British English male voice"),
    ("bm_george", "en", "Kokoro British English male voice"),
    ("bm_lewis", "en", "Kokoro British English male voice"),
    // Spanish (e*)
    ("ef_dora", "es", "Kokoro Spanish female voice"),
    ("em_alex", "es", "Kokoro Spanish male voice"),
    ("em_santa", "es", "Kokoro Spanish male voice"),
    // French (f*)
    ("ff_siwis", "fr", "Kokoro French female voice"),
    // Hindi (h*)
    ("hf_alpha", "hi", "Kokoro Hindi female voice"),
    ("hf_beta", "hi", "Kokoro Hindi female voice"),
    ("hm_omega", "hi", "Kokoro Hindi male voice"),
    ("hm_psi", "hi", "Kokoro Hindi male voice"),
    // Italian (i*)
    ("if_sara", "it", "Kokoro Italian female voice"),
    ("im_nicola", "it", "Kokoro Italian male voice"),
    // Japanese (j*)
    ("jf_alpha", "ja", "Kokoro Japanese female voice"),
    ("jf_gongitsune", "ja", "Kokoro Japanese female voice"),
    ("jf_nezumi", "ja", "Kokoro Japanese female voice"),
    ("jf_tebukuro", "ja", "Kokoro Japanese female voice"),
    ("jm_kumo", "ja", "Kokoro Japanese male voice"),
    // Portuguese (p*)
    ("pf_dora", "pt", "Kokoro Portuguese female voice"),
    ("pm_alex", "pt", "Kokoro Portuguese male voice"),
    ("pm_santa", "pt", "Kokoro Portuguese male voice"),
    // Mandarin Chinese (z*)
    ("zf_xiaobei", "zh", "Kokoro Mandarin Chinese female voice"),
    ("zf_xiaoni", "zh", "Kokoro Mandarin Chinese female voice"),
    ("zf_xiaoxiao", "zh", "Kokoro Mandarin Chinese female voice"),
    ("zf_xiaoyi", "zh", "Kokoro Mandarin Chinese female voice"),
    ("zm_yunjian", "zh", "Kokoro Mandarin Chinese male voice"),
    ("zm_yunxi", "zh", "Kokoro Mandarin Chinese male voice"),
    ("zm_yunxia", "zh", "Kokoro Mandarin Chinese male voice"),
    ("zm_yunyang", "zh", "Kokoro Mandarin Chinese male voice"),
];

const MEETING_COLS: &str = "id, title, platform, status, language, started_at, ended_at, participants, notes, duration_ms, created_at, updated_at";
const SEGMENT_COLS: &str =
    "id, meeting_id, start_ms, end_ms, speaker, text, confidence, source, created_at";
const VOICE_COLS: &str = "id, name, description, language, engine, sample_path, sample_seconds, persona, default_effects, is_preset, created_at";
const GEN_COLS: &str = "id, voice_id, text, engine, status, error, audio_path, duration_ms, sample_rate, effects, version_of, take, seed, favorite, created_at, updated_at";

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let conn = Connection::open(path)
            .with_context(|| format!("opening database {}", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        // Wait for a competing writer instead of failing the request with
        // "database is locked" when two handlers touch the file at once.
        conn.pragma_update(None, "busy_timeout", 5000)?;
        // Refuse to serve a damaged file: a corrupt page discovered at boot is
        // an incident, not a mystery 500 an hour later.
        let integrity: String = conn.pragma_query_value(None, "quick_check", |row| row.get(0))?;
        if integrity != "ok" {
            bail!(
                "database {} failed its integrity check: {integrity}",
                path.display()
            );
        }
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.migrate()?;
        Ok(db)
    }

    /// Schema version currently stored in the file.
    pub fn schema_version(&self) -> Result<i64> {
        let conn = self.lock();
        Ok(conn.pragma_query_value(None, "user_version", |row| row.get(0))?)
    }

    pub fn in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.migrate()?;
        Ok(db)
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn migrate(&self) -> Result<()> {
        let conn = self.lock();
        // A file written by a newer build may contain columns this one does
        // not know about. Refuse loudly instead of corrupting it by writing.
        let stored: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if stored > SCHEMA_VERSION {
            bail!(
                "database schema v{stored} is newer than this build supports (v{SCHEMA_VERSION}); \
                 upgrade NoteVoice instead of downgrading"
            );
        }
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS meetings (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                platform TEXT NOT NULL DEFAULT 'notevoice',
                status TEXT NOT NULL DEFAULT 'scheduled',
                language TEXT NOT NULL DEFAULT 'en',
                started_at TEXT NOT NULL,
                ended_at TEXT,
                participants TEXT NOT NULL DEFAULT '[]',
                notes TEXT NOT NULL DEFAULT '',
                duration_ms INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS segments (
                id TEXT PRIMARY KEY,
                meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
                start_ms INTEGER NOT NULL,
                end_ms INTEGER NOT NULL,
                speaker TEXT NOT NULL DEFAULT 'Speaker 1',
                text TEXT NOT NULL,
                confidence REAL NOT NULL DEFAULT 1.0,
                source TEXT NOT NULL DEFAULT 'live',
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_segments_meeting ON segments(meeting_id, start_ms);
            CREATE TABLE IF NOT EXISTS summaries (
                id TEXT PRIMARY KEY,
                meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
                template TEXT NOT NULL,
                provider TEXT NOT NULL,
                model TEXT NOT NULL,
                content_md TEXT NOT NULL,
                actions TEXT NOT NULL DEFAULT '[]',
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_summaries_meeting ON summaries(meeting_id, created_at);
            CREATE TABLE IF NOT EXISTS voices (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                language TEXT NOT NULL DEFAULT 'en',
                engine TEXT NOT NULL DEFAULT 'kokoro',
                sample_path TEXT,
                sample_seconds REAL NOT NULL DEFAULT 0,
                persona TEXT NOT NULL DEFAULT '',
                default_effects TEXT NOT NULL DEFAULT '[]',
                is_preset INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS generations (
                id TEXT PRIMARY KEY,
                voice_id TEXT REFERENCES voices(id) ON DELETE SET NULL,
                text TEXT NOT NULL,
                engine TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'queued',
                error TEXT,
                audio_path TEXT,
                duration_ms INTEGER NOT NULL DEFAULT 0,
                sample_rate INTEGER NOT NULL DEFAULT 24000,
                effects TEXT NOT NULL DEFAULT '[]',
                version_of TEXT,
                take INTEGER NOT NULL DEFAULT 1,
                seed INTEGER NOT NULL DEFAULT 0,
                favorite INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_generations_created ON generations(created_at DESC);
            CREATE TABLE IF NOT EXISTS captures (
                id TEXT PRIMARY KEY,
                transcript TEXT NOT NULL,
                refined TEXT NOT NULL DEFAULT '',
                audio_path TEXT,
                duration_ms INTEGER NOT NULL DEFAULT 0,
                stt_model TEXT NOT NULL DEFAULT '',
                language TEXT NOT NULL DEFAULT 'en',
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS speakers (
                id TEXT PRIMARY KEY,
                meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
                label TEXT NOT NULL,
                display_name TEXT NOT NULL,
                color TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS api_keys (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                key_hash TEXT NOT NULL UNIQUE,
                scopes TEXT NOT NULL DEFAULT '[]',
                created_at TEXT NOT NULL,
                last_used_at TEXT
            );
            CREATE TABLE IF NOT EXISTS audit (
                id TEXT PRIMARY KEY,
                at TEXT NOT NULL,
                actor TEXT NOT NULL,
                action TEXT NOT NULL,
                target TEXT NOT NULL,
                detail TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS voice_samples (
                id TEXT PRIMARY KEY,
                voice_id TEXT NOT NULL REFERENCES voices(id) ON DELETE CASCADE,
                path TEXT NOT NULL,
                seconds REAL NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_voice_samples_voice ON voice_samples(voice_id);
            CREATE TABLE IF NOT EXISTS stories (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                language TEXT NOT NULL DEFAULT 'en',
                status TEXT NOT NULL DEFAULT 'draft',
                audio_path TEXT,
                duration_ms INTEGER NOT NULL DEFAULT 0,
                error TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS story_clips (
                id TEXT PRIMARY KEY,
                story_id TEXT NOT NULL REFERENCES stories(id) ON DELETE CASCADE,
                track INTEGER NOT NULL DEFAULT 0,
                position_ms INTEGER NOT NULL DEFAULT 0,
                text TEXT NOT NULL,
                voice_id TEXT,
                engine TEXT,
                effects TEXT NOT NULL DEFAULT '[]',
                audio_path TEXT,
                duration_ms INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_story_clips_story ON story_clips(story_id, position_ms);
            CREATE TABLE IF NOT EXISTS calendar_events (
                id TEXT PRIMARY KEY,
                uid TEXT NOT NULL,
                title TEXT NOT NULL,
                starts_at TEXT NOT NULL,
                ends_at TEXT NOT NULL,
                location TEXT NOT NULL DEFAULT '',
                url TEXT NOT NULL DEFAULT '',
                organizer TEXT NOT NULL DEFAULT '',
                attendees TEXT NOT NULL DEFAULT '[]',
                description TEXT NOT NULL DEFAULT '',
                source TEXT NOT NULL DEFAULT '',
                meeting_id TEXT REFERENCES meetings(id) ON DELETE SET NULL,
                created_at TEXT NOT NULL,
                UNIQUE(uid, starts_at)
            );
            CREATE INDEX IF NOT EXISTS idx_calendar_starts ON calendar_events(starts_at);
            CREATE TABLE IF NOT EXISTS action_status (
                summary_id TEXT NOT NULL REFERENCES summaries(id) ON DELETE CASCADE,
                idx INTEGER NOT NULL,
                status TEXT NOT NULL DEFAULT 'open',
                updated_at TEXT NOT NULL,
                PRIMARY KEY (summary_id, idx)
            );
            "#,
        )?;
        // v2: timed capture segments (subtitle export).
        add_column_if_missing(&conn, "captures", "segments", "TEXT NOT NULL DEFAULT '[]'")?;
        // v3: per-user ownership for organisation servers. Rows written before
        // v3 (or by keyless local use) have owner '' and are visible to admins.
        for table in ["meetings", "voices", "generations", "captures", "stories"] {
            add_column_if_missing(&conn, table, "owner", "TEXT NOT NULL DEFAULT ''")?;
            conn.execute_batch(&format!(
                "CREATE INDEX IF NOT EXISTS idx_{table}_owner ON {table}(owner)"
            ))?;
        }
        migrate_calendar_owner(&conn)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS dub_owners (
                project_id TEXT PRIMARY KEY,
                owner TEXT NOT NULL,
                created_at TEXT NOT NULL
            );",
        )?;
        // Every object above is idempotent, so the version only records which
        // feature set the file has been upgraded to.
        if stored < SCHEMA_VERSION {
            conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        Ok(())
    }

    // --------------------------------------------------------------- ownership
    /// Who owns `id`: `Ok(None)` when the row does not exist. Pre-v3 rows and
    /// keyless local rows report `Some("")`.
    pub fn owner_of(&self, kind: Owned, id: &str) -> Result<Option<String>> {
        let conn = self.lock();
        let sql = match kind {
            Owned::Summary => "SELECT m.owner FROM summaries s JOIN meetings m ON m.id = s.meeting_id WHERE s.id = ?1".to_string(),
            Owned::DubProject => "SELECT owner FROM dub_owners WHERE project_id = ?1".to_string(),
            other => format!("SELECT owner FROM {} WHERE id = ?1", other.table()),
        };
        Ok(conn
            .query_row(&sql, params![id], |row| row.get(0))
            .optional()?)
    }

    /// Whether a voice is a built-in preset (visible to everyone).
    pub fn voice_is_preset(&self, id: &str) -> Result<bool> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                "SELECT is_preset FROM voices WHERE id = ?1",
                params![id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0)
            == 1)
    }

    /// Stamps the owner of a freshly created row.
    pub fn set_owner(&self, kind: Owned, id: &str, owner: &str) -> Result<()> {
        let conn = self.lock();
        match kind {
            Owned::Summary => bail!("summaries are owned through their meeting"),
            Owned::DubProject => {
                conn.execute(
                    "INSERT INTO dub_owners (project_id, owner, created_at) VALUES (?1, ?2, ?3) \
                     ON CONFLICT(project_id) DO UPDATE SET owner = excluded.owner",
                    params![id, owner, now()],
                )?;
            }
            other => {
                conn.execute(
                    &format!("UPDATE {} SET owner = ?2 WHERE id = ?1", other.table()),
                    params![id, owner],
                )?;
            }
        }
        Ok(())
    }

    /// Dub projects the caller owns (`None` = every recorded project).
    pub fn dub_projects_of(&self, owner: Option<&str>) -> Result<Vec<String>> {
        let conn = self.lock();
        let mut stmt =
            conn.prepare("SELECT project_id FROM dub_owners WHERE (?1 IS NULL OR owner = ?1)")?;
        let rows = stmt.query_map(params![owner], |row| row.get::<_, String>(0))?;
        Ok(rows.filter_map(|row| row.ok()).collect())
    }

    /// Dub projects one owner may see.
    pub fn dub_projects_for(&self, owner: &str) -> Result<Vec<String>> {
        self.dub_projects_of(Some(owner))
    }

    pub fn forget_dub_project(&self, id: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute("DELETE FROM dub_owners WHERE project_id = ?1", params![id])?;
        Ok(())
    }

    // ---------------------------------------------------------------- calendar
    /// Inserts or refreshes events (keyed by owner + UID + start). Returns how many were stored.
    pub fn upsert_calendar_events(
        &self,
        events: &[crate::calendar::CalendarEvent],
        source: &str,
        owner: &str,
    ) -> Result<usize> {
        let conn = self.lock();
        let mut stored = 0;
        for event in events {
            stored += conn.execute(
                "INSERT INTO calendar_events (id,uid,title,starts_at,ends_at,location,url,organizer,attendees,description,source,created_at,owner) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13) \
                 ON CONFLICT(owner, uid, starts_at) DO UPDATE SET title=excluded.title, ends_at=excluded.ends_at, \
                 location=excluded.location, url=excluded.url, organizer=excluded.organizer, \
                 attendees=excluded.attendees, description=excluded.description, source=excluded.source",
                params![
                    new_id(),
                    event.uid,
                    event.title,
                    event.starts_at.to_rfc3339(),
                    event.ends_at.to_rfc3339(),
                    event.location,
                    event.url,
                    event.organizer,
                    serde_json::to_string(&event.attendees)?,
                    event.description,
                    source,
                    now(),
                    owner
                ],
            )?;
        }
        Ok(stored)
    }

    pub fn calendar_between(
        &self,
        from: &str,
        to: &str,
        limit: i64,
        owner: Option<&str>,
    ) -> Result<Vec<serde_json::Value>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id,uid,title,starts_at,ends_at,location,url,organizer,attendees,description,source,meeting_id \
             FROM calendar_events WHERE ends_at >= ?1 AND starts_at <= ?2 AND (?4 IS NULL OR owner = ?4) \
             ORDER BY starts_at LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![from, to, limit.clamp(1, 500), owner], |row| {
            let attendees: String = row.get(8)?;
            Ok(serde_json::json!({
                "id": row.get::<_, String>(0)?,
                "uid": row.get::<_, String>(1)?,
                "title": row.get::<_, String>(2)?,
                "starts_at": row.get::<_, String>(3)?,
                "ends_at": row.get::<_, String>(4)?,
                "location": row.get::<_, String>(5)?,
                "url": row.get::<_, String>(6)?,
                "organizer": row.get::<_, String>(7)?,
                "attendees": serde_json::from_str::<serde_json::Value>(&attendees).unwrap_or_default(),
                "description": row.get::<_, String>(9)?,
                "source": row.get::<_, String>(10)?,
                "meeting_id": row.get::<_, Option<String>>(11)?,
            }))
        })?;
        Ok(rows.filter_map(|row| row.ok()).collect())
    }

    pub fn get_calendar_event(&self, id: &str) -> Result<Option<serde_json::Value>> {
        let starts: Option<String> = {
            let conn = self.lock();
            conn.query_row(
                "SELECT starts_at FROM calendar_events WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()?
        };
        let Some(starts) = starts else {
            return Ok(None);
        };
        let around = self.calendar_between(&starts, &starts, 500, None)?;
        Ok(around.into_iter().find(|event| event["id"] == id))
    }

    pub fn link_calendar_event(&self, id: &str, meeting_id: &str) -> Result<bool> {
        let conn = self.lock();
        Ok(conn.execute(
            "UPDATE calendar_events SET meeting_id=?2 WHERE id=?1",
            params![id, meeting_id],
        )? > 0)
    }

    /// Deletes imported events (`None` = everyone's).
    pub fn clear_calendar(&self, owner: Option<&str>) -> Result<usize> {
        let conn = self.lock();
        Ok(conn.execute(
            "DELETE FROM calendar_events WHERE (?1 IS NULL OR owner = ?1)",
            params![owner],
        )?)
    }

    // ------------------------------------------------------------ action items
    /// Action items from the newest summary of every meeting, with their status.
    pub fn list_actions(
        &self,
        status: Option<&str>,
        limit: i64,
        owner: Option<&str>,
    ) -> Result<Vec<serde_json::Value>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT s.id, s.meeting_id, m.title, s.actions, s.created_at FROM summaries s \
             JOIN meetings m ON m.id = s.meeting_id \
             WHERE s.created_at = (SELECT MAX(created_at) FROM summaries WHERE meeting_id = s.meeting_id) \
             AND (?2 IS NULL OR m.owner = ?2) \
             ORDER BY s.created_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit.clamp(1, 1000), owner], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        let mut status_stmt = conn.prepare(
            "SELECT status, updated_at FROM action_status WHERE summary_id=?1 AND idx=?2",
        )?;
        for row in rows {
            let (summary_id, meeting_id, title, actions, created_at) = row?;
            let items: Vec<ActionItem> = serde_json::from_str(&actions).unwrap_or_default();
            for (index, item) in items.into_iter().enumerate() {
                let (current, updated): (String, Option<String>) = status_stmt
                    .query_row(params![summary_id, index as i64], |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })
                    .unwrap_or_else(|_| ("open".to_string(), None));
                if status.map(|wanted| wanted != current).unwrap_or(false) {
                    continue;
                }
                out.push(serde_json::json!({
                    "summary_id": summary_id,
                    "index": index,
                    "meeting_id": meeting_id,
                    "meeting_title": title,
                    "owner": item.owner,
                    "task": item.task,
                    "due": item.due,
                    "status": current,
                    "updated_at": updated,
                    "created_at": created_at,
                }));
            }
        }
        Ok(out)
    }

    pub fn set_action_status(&self, summary_id: &str, index: i64, status: &str) -> Result<bool> {
        let conn = self.lock();
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM summaries WHERE id=?1 AND json_array_length(actions) > ?2",
            params![summary_id, index],
            |row| row.get(0),
        )?;
        if exists == 0 {
            return Ok(false);
        }
        conn.execute(
            "INSERT INTO action_status (summary_id, idx, status, updated_at) VALUES (?1,?2,?3,?4) \
             ON CONFLICT(summary_id, idx) DO UPDATE SET status=excluded.status, updated_at=excluded.updated_at",
            params![summary_id, index, status, now()],
        )?;
        Ok(true)
    }

    // ---------------------------------------------------------------- meetings
    pub fn create_meeting(&self, new: &NewMeeting) -> Result<Meeting> {
        let ts = now();
        let meeting = Meeting {
            id: new_id(),
            title: if new.title.trim().is_empty() {
                "Untitled meeting".into()
            } else {
                new.title.trim().to_string()
            },
            platform: new.platform.clone().unwrap_or_else(|| "notevoice".into()),
            status: "recording".into(),
            language: new.language.clone().unwrap_or_else(|| "en".into()),
            started_at: new.started_at.clone().unwrap_or_else(|| ts.clone()),
            ended_at: None,
            participants: new.participants.clone(),
            notes: new.notes.clone().unwrap_or_default(),
            duration_ms: 0,
            created_at: ts.clone(),
            updated_at: ts,
        };
        let conn = self.lock();
        conn.execute(
            "INSERT INTO meetings (id,title,platform,status,language,started_at,ended_at,participants,notes,duration_ms,created_at,updated_at) \
             VALUES (?1,?2,?3,?4,?5,?6,NULL,?7,?8,0,?9,?10)",
            params![
                meeting.id,
                meeting.title,
                meeting.platform,
                meeting.status,
                meeting.language,
                meeting.started_at,
                serde_json::to_string(&meeting.participants)?,
                meeting.notes,
                meeting.created_at,
                meeting.updated_at
            ],
        )?;
        Ok(meeting)
    }

    pub fn list_meetings(
        &self,
        query: Option<&str>,
        limit: i64,
        owner: Option<&str>,
    ) -> Result<Vec<Meeting>> {
        let conn = self.lock();
        let limit = limit.clamp(1, 500);
        let map = |row: &Row<'_>| row_to_meeting(row);
        let mut out = Vec::new();
        match query.map(str::trim).filter(|q| !q.is_empty()) {
            Some(q) => {
                let like = format!("%{q}%");
                let sql = format!(
                    "SELECT {MEETING_COLS} FROM meetings WHERE (title LIKE ?1 OR notes LIKE ?1) \
                     AND (?3 IS NULL OR owner = ?3) ORDER BY started_at DESC LIMIT ?2"
                );
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(params![like, limit, owner], map)?;
                for row in rows {
                    out.push(row?);
                }
            }
            None => {
                let sql = format!(
                    "SELECT {MEETING_COLS} FROM meetings WHERE (?2 IS NULL OR owner = ?2) \
                     ORDER BY started_at DESC LIMIT ?1"
                );
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(params![limit, owner], map)?;
                for row in rows {
                    out.push(row?);
                }
            }
        }
        Ok(out)
    }

    pub fn get_meeting(&self, id: &str) -> Result<Option<Meeting>> {
        let conn = self.lock();
        let sql = format!("SELECT {MEETING_COLS} FROM meetings WHERE id = ?1");
        let mut stmt = conn.prepare(&sql)?;
        Ok(stmt.query_row(params![id], row_to_meeting).optional()?)
    }

    pub fn update_meeting(&self, id: &str, patch: &MeetingUpdate) -> Result<Option<Meeting>> {
        let Some(mut meeting) = self.get_meeting(id)? else {
            return Ok(None);
        };
        if let Some(v) = &patch.title {
            meeting.title = v.clone();
        }
        if let Some(v) = &patch.notes {
            meeting.notes = v.clone();
        }
        if let Some(v) = &patch.language {
            meeting.language = v.clone();
        }
        if let Some(v) = &patch.status {
            meeting.status = v.clone();
        }
        if let Some(v) = &patch.participants {
            meeting.participants = v.clone();
        }
        if let Some(v) = &patch.ended_at {
            meeting.ended_at = Some(v.clone());
            meeting.status = "completed".into();
        }
        if meeting.status == "completed" && meeting.ended_at.is_some() {
            meeting.duration_ms =
                compute_duration(&meeting.started_at, meeting.ended_at.as_deref());
        }
        meeting.updated_at = now();
        let conn = self.lock();
        conn.execute(
            "UPDATE meetings SET title=?2, platform=?3, status=?4, language=?5, started_at=?6, ended_at=?7, \
             participants=?8, notes=?9, duration_ms=?10, updated_at=?11 WHERE id=?1",
            params![
                id,
                meeting.title,
                meeting.platform,
                meeting.status,
                meeting.language,
                meeting.started_at,
                meeting.ended_at,
                serde_json::to_string(&meeting.participants)?,
                meeting.notes,
                meeting.duration_ms,
                meeting.updated_at
            ],
        )?;
        Ok(Some(meeting))
    }

    pub fn delete_meeting(&self, id: &str) -> Result<bool> {
        let conn = self.lock();
        let n = conn.execute("DELETE FROM meetings WHERE id = ?1", params![id])?;
        Ok(n > 0)
    }

    // ---------------------------------------------------------------- segments
    pub fn add_segment(&self, meeting_id: &str, new: &NewSegment) -> Result<Segment> {
        let segment = Segment {
            id: new_id(),
            meeting_id: meeting_id.to_string(),
            start_ms: new.start_ms.max(0),
            end_ms: new.end_ms.max(new.start_ms),
            speaker: new.speaker.clone().unwrap_or_else(|| "Speaker 1".into()),
            text: new.text.trim().to_string(),
            confidence: new.confidence,
            source: new.source.clone().unwrap_or_else(|| "live".into()),
            created_at: now(),
        };
        let conn = self.lock();
        conn.execute(
            "INSERT INTO segments (id,meeting_id,start_ms,end_ms,speaker,text,confidence,source,created_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                segment.id,
                segment.meeting_id,
                segment.start_ms,
                segment.end_ms,
                segment.speaker,
                segment.text,
                segment.confidence,
                segment.source,
                segment.created_at
            ],
        )?;
        conn.execute(
            "UPDATE meetings SET duration_ms = MAX(duration_ms, ?2), updated_at = ?3 WHERE id = ?1",
            params![meeting_id, segment.end_ms, now()],
        )?;
        Ok(segment)
    }

    pub fn list_segments(&self, meeting_id: &str) -> Result<Vec<Segment>> {
        let conn = self.lock();
        let sql = format!(
            "SELECT {SEGMENT_COLS} FROM segments WHERE meeting_id = ?1 ORDER BY start_ms ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![meeting_id], |row| {
            Ok(Segment {
                id: row.get(0)?,
                meeting_id: row.get(1)?,
                start_ms: row.get(2)?,
                end_ms: row.get(3)?,
                speaker: row.get(4)?,
                text: row.get(5)?,
                confidence: row.get(6)?,
                source: row.get(7)?,
                created_at: row.get(8)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Rewrites a summary's Markdown and action items (used by in-place redaction).
    pub fn update_summary_content(
        &self,
        id: &str,
        content_md: &str,
        actions: &[ActionItem],
    ) -> Result<bool> {
        let conn = self.lock();
        Ok(conn.execute(
            "UPDATE summaries SET content_md=?2, actions=?3 WHERE id=?1",
            params![id, content_md, serde_json::to_string(actions)?],
        )? > 0)
    }

    pub fn update_segment(
        &self,
        id: &str,
        text: Option<&str>,
        speaker: Option<&str>,
    ) -> Result<bool> {
        let conn = self.lock();
        let n = conn.execute(
            "UPDATE segments SET text = COALESCE(?2, text), speaker = COALESCE(?3, speaker) WHERE id = ?1",
            params![id, text, speaker],
        )?;
        Ok(n > 0)
    }

    pub fn delete_segment(&self, id: &str) -> Result<bool> {
        let conn = self.lock();
        Ok(conn.execute("DELETE FROM segments WHERE id = ?1", params![id])? > 0)
    }

    // --------------------------------------------------------------- summaries
    pub fn add_summary(
        &self,
        meeting_id: &str,
        template: &str,
        provider: &str,
        model: &str,
        content_md: &str,
        actions: &[ActionItem],
    ) -> Result<Summary> {
        let summary = Summary {
            id: new_id(),
            meeting_id: meeting_id.to_string(),
            template: template.to_string(),
            provider: provider.to_string(),
            model: model.to_string(),
            content_md: content_md.to_string(),
            actions: actions.to_vec(),
            created_at: now(),
        };
        let conn = self.lock();
        conn.execute(
            "INSERT INTO summaries (id,meeting_id,template,provider,model,content_md,actions,created_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                summary.id,
                summary.meeting_id,
                summary.template,
                summary.provider,
                summary.model,
                summary.content_md,
                serde_json::to_string(&summary.actions)?,
                summary.created_at
            ],
        )?;
        Ok(summary)
    }

    pub fn list_summaries(&self, meeting_id: &str) -> Result<Vec<Summary>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id,meeting_id,template,provider,model,content_md,actions,created_at \
             FROM summaries WHERE meeting_id = ?1 ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map(params![meeting_id], |row| {
            let actions: String = row.get(6)?;
            Ok(Summary {
                id: row.get(0)?,
                meeting_id: row.get(1)?,
                template: row.get(2)?,
                provider: row.get(3)?,
                model: row.get(4)?,
                content_md: row.get(5)?,
                actions: serde_json::from_str(&actions).unwrap_or_default(),
                created_at: row.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    // ------------------------------------------------------------------ voices
    pub fn create_voice(&self, new: &NewVoice, sample_path: Option<String>) -> Result<Voice> {
        let voice = Voice {
            id: new_id(),
            name: if new.name.trim().is_empty() {
                "Unnamed voice".into()
            } else {
                new.name.trim().to_string()
            },
            description: new.description.clone(),
            language: new.language.clone(),
            engine: new.engine.clone(),
            sample_path,
            sample_seconds: new.sample_seconds,
            persona: new.persona.clone(),
            default_effects: new.default_effects.clone(),
            is_preset: false,
            created_at: now(),
        };
        let conn = self.lock();
        conn.execute(
            "INSERT INTO voices (id,name,description,language,engine,sample_path,sample_seconds,persona,default_effects,is_preset,created_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,0,?10)",
            params![
                voice.id,
                voice.name,
                voice.description,
                voice.language,
                voice.engine,
                voice.sample_path,
                voice.sample_seconds,
                voice.persona,
                serde_json::to_string(&voice.default_effects)?,
                voice.created_at
            ],
        )?;
        Ok(voice)
    }

    /// Presets plus the caller's own voices (`None` = every voice).
    pub fn list_voices(&self, owner: Option<&str>) -> Result<Vec<Voice>> {
        let conn = self.lock();
        let sql = format!(
            "SELECT {VOICE_COLS} FROM voices WHERE (?1 IS NULL OR is_preset = 1 OR owner = ?1) \
             ORDER BY is_preset DESC, name ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![owner], row_to_voice)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_voice(&self, id: &str) -> Result<Option<Voice>> {
        let conn = self.lock();
        let sql = format!("SELECT {VOICE_COLS} FROM voices WHERE id = ?1");
        let mut stmt = conn.prepare(&sql)?;
        Ok(stmt.query_row(params![id], row_to_voice).optional()?)
    }

    pub fn update_voice(
        &self,
        id: &str,
        name: Option<&str>,
        description: Option<&str>,
        persona: Option<&str>,
        language: Option<&str>,
        effects: Option<&[Effect]>,
    ) -> Result<Option<Voice>> {
        let Some(voice) = self.get_voice(id)? else {
            return Ok(None);
        };
        let effects_json = match effects {
            Some(list) => serde_json::to_string(list)?,
            None => serde_json::to_string(&voice.default_effects)?,
        };
        {
            let conn = self.lock();
            conn.execute(
                "UPDATE voices SET name=COALESCE(?2,name), description=COALESCE(?3,description), \
                 persona=COALESCE(?4,persona), language=COALESCE(?5,language), default_effects=?6 WHERE id=?1",
                params![id, name, description, persona, language, effects_json],
            )?;
        } // release the lock before re-reading
        self.get_voice(id)
    }

    pub fn delete_voice(&self, id: &str) -> Result<bool> {
        let conn = self.lock();
        Ok(conn.execute(
            "DELETE FROM voices WHERE id = ?1 AND is_preset = 0",
            params![id],
        )? > 0)
    }

    /// Seeds preset voices additively, by name: presets already present
    /// (including rows seeded by an older build, under their existing ids)
    /// are left untouched, and only missing ones are inserted. Returns how
    /// many were inserted, so a second call on a complete set returns 0.
    pub fn seed_presets(&self) -> Result<usize> {
        let conn = self.lock();
        let ts = now();
        let mut count = 0usize;
        for (name, lang, desc) in PRESET_VOICES {
            let present: i64 = conn.query_row(
                "SELECT COUNT(*) FROM voices WHERE is_preset = 1 AND name = ?1",
                params![name],
                |r| r.get(0),
            )?;
            if present > 0 {
                continue;
            }
            conn.execute(
                "INSERT INTO voices (id,name,description,language,engine,sample_path,sample_seconds,persona,default_effects,is_preset,created_at) \
                 VALUES (?1,?2,?3,?4,'kokoro',NULL,0,'','[]',1,?5)",
                params![new_id(), name, desc, lang, ts],
            )?;
            count += 1;
        }
        Ok(count)
    }

    /// The shared, read-only preset row for an engine's built-in voice
    /// (e.g. Piper's `en_US-lessac-medium`), created on first use so the
    /// OpenAI-compatible API can name any installed voice.
    pub fn ensure_engine_voice(&self, name: &str, engine: &str) -> Result<Voice> {
        let existing = {
            let conn = self.lock();
            let sql = format!(
                "SELECT {VOICE_COLS} FROM voices WHERE is_preset = 1 AND name = ?1 AND engine = ?2 LIMIT 1"
            );
            conn.query_row(&sql, params![name, engine], row_to_voice)
                .optional()?
        };
        if let Some(voice) = existing {
            return Ok(voice);
        }
        // Piper ids start with a locale (en_US-…, hi_IN-…); Kokoro's with a
        // language letter. Unknown shapes default to English.
        let language = name
            .split(['_', '-'])
            .next()
            .filter(|part| part.len() == 2 && part.chars().all(|c| c.is_ascii_lowercase()))
            .unwrap_or("en")
            .to_string();
        let id = new_id();
        {
            let conn = self.lock();
            conn.execute(
                "INSERT INTO voices (id,name,description,language,engine,sample_path,sample_seconds,persona,default_effects,is_preset,created_at) \
                 VALUES (?1,?2,?3,?4,?5,NULL,0,'','[]',1,?6)",
                params![id, name, format!("{engine} built-in voice"), language, engine, now()],
            )?;
        }
        Ok(self.get_voice(&id)?.expect("just inserted"))
    }

    // ------------------------------------------------------------- generations
    pub fn create_generation(&self, new: &NewGeneration, engine: &str) -> Result<Generation> {
        let ts = now();
        let generation = Generation {
            id: new_id(),
            voice_id: new.voice_id.clone(),
            text: new.text.clone(),
            engine: new.engine.clone().unwrap_or_else(|| engine.to_string()),
            status: "queued".into(),
            error: None,
            audio_path: None,
            duration_ms: 0,
            sample_rate: 24000,
            effects: new.effects.clone(),
            version_of: new.version_of.clone(),
            take: new.take.unwrap_or(1),
            seed: new
                .seed
                .unwrap_or_else(|| chrono::Utc::now().timestamp_millis().rem_euclid(1_000_000)),
            favorite: false,
            created_at: ts.clone(),
            updated_at: ts,
        };
        let conn = self.lock();
        conn.execute(
            "INSERT INTO generations (id,voice_id,text,engine,status,error,audio_path,duration_ms,sample_rate,effects,version_of,take,seed,favorite,created_at,updated_at) \
             VALUES (?1,?2,?3,?4,?5,NULL,NULL,0,?6,?7,?8,?9,?10,0,?11,?12)",
            params![
                generation.id,
                generation.voice_id,
                generation.text,
                generation.engine,
                generation.status,
                generation.sample_rate,
                serde_json::to_string(&generation.effects)?,
                generation.version_of,
                generation.take,
                generation.seed,
                generation.created_at,
                generation.updated_at
            ],
        )?;
        Ok(generation)
    }

    pub fn get_generation(&self, id: &str) -> Result<Option<Generation>> {
        let conn = self.lock();
        let sql = format!("SELECT {GEN_COLS} FROM generations WHERE id = ?1");
        let mut stmt = conn.prepare(&sql)?;
        Ok(stmt.query_row(params![id], row_to_generation).optional()?)
    }

    pub fn list_generations(
        &self,
        limit: i64,
        favorites_only: bool,
        owner: Option<&str>,
    ) -> Result<Vec<Generation>> {
        let conn = self.lock();
        let limit = limit.clamp(1, 500);
        let sql = format!(
            "SELECT {GEN_COLS} FROM generations WHERE (?2 IS NULL OR owner = ?2) {} \
             ORDER BY created_at DESC LIMIT ?1",
            if favorites_only {
                "AND favorite = 1"
            } else {
                ""
            }
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![limit, owner], row_to_generation)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn set_generation_status(
        &self,
        id: &str,
        status: &str,
        error: Option<&str>,
        audio_path: Option<&str>,
        duration_ms: i64,
        sample_rate: i32,
    ) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE generations SET status=?2, error=?3, audio_path=COALESCE(?4, audio_path), \
             duration_ms=?5, sample_rate=?6, updated_at=?7 WHERE id=?1",
            params![
                id,
                status,
                error,
                audio_path,
                duration_ms,
                sample_rate,
                now()
            ],
        )?;
        Ok(())
    }

    pub fn set_generation_favorite(&self, id: &str, favorite: bool) -> Result<bool> {
        let conn = self.lock();
        Ok(conn.execute(
            "UPDATE generations SET favorite=?2, updated_at=?3 WHERE id=?1",
            params![id, if favorite { 1 } else { 0 }, now()],
        )? > 0)
    }

    pub fn delete_generation(&self, id: &str) -> Result<bool> {
        let conn = self.lock();
        Ok(conn.execute("DELETE FROM generations WHERE id = ?1", params![id])? > 0)
    }

    pub fn recover_running_generations(&self) -> Result<usize> {
        let conn = self.lock();
        Ok(conn.execute(
            "UPDATE generations SET status='failed', error='interrupted by a restart', updated_at=?1 WHERE status='running'",
            params![now()],
        )?)
    }

    // ---------------------------------------------------------------- captures
    pub fn create_capture(
        &self,
        transcript: &str,
        audio_path: Option<String>,
        duration_ms: i64,
        stt_model: &str,
        language: &str,
    ) -> Result<Capture> {
        self.create_capture_timed(
            transcript,
            audio_path,
            duration_ms,
            stt_model,
            language,
            &[],
        )
    }

    pub fn create_capture_timed(
        &self,
        transcript: &str,
        audio_path: Option<String>,
        duration_ms: i64,
        stt_model: &str,
        language: &str,
        segments: &[crate::models::TimedText],
    ) -> Result<Capture> {
        let capture = Capture {
            id: new_id(),
            transcript: transcript.to_string(),
            refined: String::new(),
            audio_path,
            duration_ms,
            stt_model: stt_model.to_string(),
            language: language.to_string(),
            created_at: now(),
            segments: segments.to_vec(),
        };
        let conn = self.lock();
        conn.execute(
            "INSERT INTO captures (id,transcript,refined,audio_path,duration_ms,stt_model,language,created_at,segments) \
             VALUES (?1,?2,'',?3,?4,?5,?6,?7,?8)",
            params![
                capture.id,
                capture.transcript,
                capture.audio_path,
                capture.duration_ms,
                capture.stt_model,
                capture.language,
                capture.created_at,
                serde_json::to_string(&capture.segments)?
            ],
        )?;
        Ok(capture)
    }

    pub fn list_captures(&self, limit: i64, owner: Option<&str>) -> Result<Vec<Capture>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id,transcript,refined,audio_path,duration_ms,stt_model,language,created_at,segments \
             FROM captures WHERE (?2 IS NULL OR owner = ?2) ORDER BY created_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit.clamp(1, 500), owner], |row| {
            let raw: String = row.get(8)?;
            Ok(Capture {
                id: row.get(0)?,
                transcript: row.get(1)?,
                refined: row.get(2)?,
                audio_path: row.get(3)?,
                duration_ms: row.get(4)?,
                stt_model: row.get(5)?,
                language: row.get(6)?,
                created_at: row.get(7)?,
                segments: serde_json::from_str(&raw).unwrap_or_default(),
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_capture(&self, id: &str) -> Result<Option<Capture>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id,transcript,refined,audio_path,duration_ms,stt_model,language,created_at,segments \
             FROM captures WHERE id=?1",
        )?;
        let mut rows = stmt.query(params![id])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let raw: String = row.get(8)?;
        Ok(Some(Capture {
            id: row.get(0)?,
            transcript: row.get(1)?,
            refined: row.get(2)?,
            audio_path: row.get(3)?,
            duration_ms: row.get(4)?,
            stt_model: row.get(5)?,
            language: row.get(6)?,
            created_at: row.get(7)?,
            segments: serde_json::from_str(&raw).unwrap_or_default(),
        }))
    }

    pub fn set_capture_segments(
        &self,
        id: &str,
        segments: &[crate::models::TimedText],
    ) -> Result<bool> {
        let conn = self.lock();
        Ok(conn.execute(
            "UPDATE captures SET segments=?2 WHERE id=?1",
            params![id, serde_json::to_string(segments)?],
        )? > 0)
    }

    pub fn update_capture(
        &self,
        id: &str,
        transcript: Option<&str>,
        refined: Option<&str>,
        audio_path: Option<&str>,
        duration_ms: Option<i64>,
    ) -> Result<bool> {
        let conn = self.lock();
        Ok(conn.execute(
            "UPDATE captures SET transcript=COALESCE(?2,transcript), refined=COALESCE(?3,refined), \
             audio_path=COALESCE(?4,audio_path), duration_ms=COALESCE(?5,duration_ms) WHERE id=?1",
            params![id, transcript, refined, audio_path, duration_ms],
        )? > 0)
    }

    pub fn delete_capture(&self, id: &str) -> Result<bool> {
        let conn = self.lock();
        Ok(conn.execute("DELETE FROM captures WHERE id = ?1", params![id])? > 0)
    }

    // ---------------------------------------------------------------- speakers
    pub fn list_speakers(&self, meeting_id: &str) -> Result<Vec<Speaker>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id,meeting_id,label,display_name,color FROM speakers WHERE meeting_id=?1 ORDER BY label",
        )?;
        let rows = stmt.query_map(params![meeting_id], |row| {
            Ok(Speaker {
                id: row.get(0)?,
                meeting_id: row.get(1)?,
                label: row.get(2)?,
                display_name: row.get(3)?,
                color: row.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Renames one speaker on every line of a meeting. Returns the lines changed.
    pub fn rename_speaker(&self, meeting_id: &str, from: &str, to: &str) -> Result<usize> {
        let conn = self.lock();
        let changed = conn.execute(
            "UPDATE segments SET speaker=?3 WHERE meeting_id=?1 AND speaker=?2",
            params![meeting_id, from, to],
        )?;
        conn.execute(
            "UPDATE speakers SET display_name=?3 WHERE meeting_id=?1 AND (label=?2 OR display_name=?2)",
            params![meeting_id, from, to],
        )?;
        Ok(changed)
    }

    pub fn replace_speakers(&self, meeting_id: &str, labels: &[String]) -> Result<Vec<Speaker>> {
        let palette = [
            "#7c5cff", "#22c1a4", "#f2a33a", "#ef5da8", "#4aa8ff", "#c2d94a",
        ];
        let conn = self.lock();
        conn.execute(
            "DELETE FROM speakers WHERE meeting_id=?1",
            params![meeting_id],
        )?;
        for (i, label) in labels.iter().enumerate() {
            conn.execute(
                "INSERT INTO speakers (id,meeting_id,label,display_name,color) VALUES (?1,?2,?3,?3,?4)",
                params![new_id(), meeting_id, label, palette[i % palette.len()]],
            )?;
        }
        drop(conn);
        self.list_speakers(meeting_id)
    }

    // ------------------------------------------------------------------- audit
    pub fn add_audit(&self, actor: &str, action: &str, target: &str, detail: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO audit (id,at,actor,action,target,detail) VALUES (?1,?2,?3,?4,?5,?6)",
            params![new_id(), now(), actor, action, target, detail],
        )?;
        Ok(())
    }

    pub fn list_audit(&self, limit: i64) -> Result<Vec<AuditEntry>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id,at,actor,action,target,detail FROM audit ORDER BY at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit.clamp(1, 1000)], |row| {
            Ok(AuditEntry {
                id: row.get(0)?,
                at: row.get(1)?,
                actor: row.get(2)?,
                action: row.get(3)?,
                target: row.get(4)?,
                detail: row.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    // ---------------------------------------------------------------- settings
    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                "SELECT value FROM settings WHERE key=?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO settings (key,value) VALUES (?1,?2) \
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn all_settings(&self) -> Result<serde_json::Map<String, serde_json::Value>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT key,value FROM settings ORDER BY key")?;
        let rows = stmt.query_map([], |row| {
            let key: String = row.get(0)?;
            let value: String = row.get(1)?;
            Ok((key, value))
        })?;
        let mut out = serde_json::Map::new();
        for row in rows {
            let (key, value) = row?;
            out.insert(key, serde_json::Value::String(value));
        }
        Ok(out)
    }

    // ---------------------------------------------------------------- api keys
    pub fn add_api_key(&self, name: &str, scopes: &[String]) -> Result<(ApiKeyRecord, String)> {
        let secret = crate::security::generate_key();
        let record = ApiKeyRecord {
            id: new_id(),
            name: name.to_string(),
            scopes: if scopes.is_empty() {
                vec!["*".to_string()]
            } else {
                scopes.to_vec()
            },
            created_at: now(),
            last_used_at: None,
        };
        let conn = self.lock();
        conn.execute(
            "INSERT INTO api_keys (id,name,key_hash,scopes,created_at) VALUES (?1,?2,?3,?4,?5)",
            params![
                record.id,
                record.name,
                crate::security::hash_key(&secret),
                serde_json::to_string(&record.scopes)?,
                record.created_at
            ],
        )?;
        Ok((record, secret))
    }

    pub fn find_api_key(&self, secret: &str) -> Result<Option<ApiKeyRecord>> {
        let hash = crate::security::hash_key(secret);
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id,name,scopes,created_at,last_used_at FROM api_keys WHERE key_hash=?1",
        )?;
        let found = stmt
            .query_row(params![hash], |row| {
                let scopes: String = row.get(2)?;
                Ok(ApiKeyRecord {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    scopes: serde_json::from_str(&scopes).unwrap_or_default(),
                    created_at: row.get(3)?,
                    last_used_at: row.get(4)?,
                })
            })
            .optional()?;
        if let Some(key) = &found {
            conn.execute(
                "UPDATE api_keys SET last_used_at=?2 WHERE id=?1",
                params![key.id, now()],
            )?;
        }
        Ok(found)
    }

    pub fn list_api_keys(&self) -> Result<Vec<ApiKeyRecord>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id,name,scopes,created_at,last_used_at FROM api_keys ORDER BY created_at",
        )?;
        let rows = stmt.query_map([], |row| {
            let scopes: String = row.get(2)?;
            Ok(ApiKeyRecord {
                id: row.get(0)?,
                name: row.get(1)?,
                scopes: serde_json::from_str(&scopes).unwrap_or_default(),
                created_at: row.get(3)?,
                last_used_at: row.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn delete_api_key(&self, id: &str) -> Result<bool> {
        let conn = self.lock();
        Ok(conn.execute("DELETE FROM api_keys WHERE id=?1", params![id])? > 0)
    }

    /// Registers a key supplied by the environment without changing it if the
    /// hash is already known (idempotent restarts).
    pub fn ensure_api_key(&self, name: &str, secret: &str, scopes: &[String]) -> Result<()> {
        let hash = crate::security::hash_key(secret);
        let conn = self.lock();
        conn.execute(
            "INSERT INTO api_keys (id,name,key_hash,scopes,created_at) VALUES (?1,?2,?3,?4,?5) \
             ON CONFLICT(key_hash) DO NOTHING",
            params![new_id(), name, hash, serde_json::to_string(scopes)?, now()],
        )?;
        Ok(())
    }

    pub fn api_key_count(&self) -> Result<i64> {
        let conn = self.lock();
        Ok(conn.query_row("SELECT COUNT(*) FROM api_keys", [], |r| r.get(0))?)
    }

    // ------------------------------------------------------------------ search
    pub fn search(&self, query: &str, limit: i64, owner: Option<&str>) -> Result<Vec<SearchHit>> {
        let like = format!("%{}%", query.trim());
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }
        // A negative LIMIT means "no limit" in SQLite, so clamp before use.
        let limit = limit.clamp(1, 200);
        let conn = self.lock();
        let mut out = Vec::new();
        let mut stmt = conn.prepare(
            "SELECT id,title,started_at,notes FROM meetings WHERE (title LIKE ?1 OR notes LIKE ?1) \
             AND (?3 IS NULL OR owner = ?3) ORDER BY started_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![like, limit, owner], |row| {
            Ok(SearchHit {
                kind: "meeting".into(),
                id: row.get(0)?,
                meeting_id: row.get::<_, String>(0).ok(),
                title: row.get(1)?,
                snippet: row.get(3)?,
                at: row.get(2)?,
            })
        })?;
        for row in rows {
            out.push(row?);
        }

        let mut stmt = conn.prepare(
            "SELECT s.id, s.meeting_id, m.title, s.text, s.created_at FROM segments s \
             JOIN meetings m ON m.id = s.meeting_id WHERE s.text LIKE ?1 \
             AND (?3 IS NULL OR m.owner = ?3) ORDER BY m.started_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![like, limit, owner], |row| {
            let meeting_id: String = row.get(1)?;
            Ok(SearchHit {
                kind: "segment".into(),
                id: row.get(0)?,
                meeting_id: Some(meeting_id),
                title: row.get(2)?,
                snippet: row.get(3)?,
                at: row.get(4)?,
            })
        })?;
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    // ------------------------------------------------------------------- stats
    /// Deletes meetings, finished generations and captures older than `cutoff`
    /// (RFC 3339, same format as `models::now`). Returns the rows removed.
    pub fn prune_older_than(&self, cutoff: &str) -> Result<usize> {
        let conn = self.lock();
        let meetings = conn.execute(
            "DELETE FROM meetings WHERE started_at < ?1",
            params![cutoff],
        )?;
        let generations = conn.execute(
            "DELETE FROM generations WHERE created_at < ?1 \
             AND status IN ('completed','failed')",
            params![cutoff],
        )?;
        let captures = conn.execute(
            "DELETE FROM captures WHERE created_at < ?1",
            params![cutoff],
        )?;
        Ok(meetings + generations + captures)
    }

    pub fn stats(&self) -> Result<StorageStats> {
        let conn = self.lock();
        let count = |table: &str| -> Result<i64> {
            Ok(conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?)
        };
        Ok(StorageStats {
            meetings: count("meetings")?,
            segments: count("segments")?,
            voices: count("voices")?,
            generations: count("generations")?,
            captures: count("captures")?,
            audio_bytes: 0,
        })
    }
}

fn row_to_meeting(row: &Row<'_>) -> rusqlite::Result<Meeting> {
    let participants: String = row.get(7)?;
    Ok(Meeting {
        id: row.get(0)?,
        title: row.get(1)?,
        platform: row.get(2)?,
        status: row.get(3)?,
        language: row.get(4)?,
        started_at: row.get(5)?,
        ended_at: row.get(6)?,
        participants: serde_json::from_str(&participants).unwrap_or_default(),
        notes: row.get(8)?,
        duration_ms: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

fn row_to_voice(row: &Row<'_>) -> rusqlite::Result<Voice> {
    let effects: String = row.get(8)?;
    Ok(Voice {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        language: row.get(3)?,
        engine: row.get(4)?,
        sample_path: row.get(5)?,
        sample_seconds: row.get(6)?,
        persona: row.get(7)?,
        default_effects: serde_json::from_str(&effects).unwrap_or_default(),
        is_preset: row.get::<_, i64>(9)? != 0,
        created_at: row.get(10)?,
    })
}

fn row_to_generation(row: &Row<'_>) -> rusqlite::Result<Generation> {
    let effects: String = row.get(9)?;
    Ok(Generation {
        id: row.get(0)?,
        voice_id: row.get(1)?,
        text: row.get(2)?,
        engine: row.get(3)?,
        status: row.get(4)?,
        error: row.get(5)?,
        audio_path: row.get(6)?,
        duration_ms: row.get(7)?,
        sample_rate: row.get(8)?,
        effects: serde_json::from_str(&effects).unwrap_or_default(),
        version_of: row.get(10)?,
        take: row.get(11)?,
        seed: row.get(12)?,
        favorite: row.get::<_, i64>(13)? != 0,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
    })
}

fn compute_duration(started_at: &str, ended_at: Option<&str>) -> i64 {
    let parse = |s: &str| chrono::DateTime::parse_from_rfc3339(s).ok();
    match (parse(started_at), ended_at.and_then(parse)) {
        (Some(start), Some(end)) => (end - start).num_milliseconds().max(0),
        _ => 0,
    }
}

/// Adds a column to an existing table only when it is missing (idempotent migration step).
/// Kinds of rows that belong to one user on an organisation server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owned {
    Meeting,
    Summary,
    Voice,
    Generation,
    Capture,
    Story,
    CalendarEvent,
    DubProject,
}

impl Owned {
    fn table(self) -> &'static str {
        match self {
            Owned::Meeting => "meetings",
            Owned::Summary => "summaries",
            Owned::Voice => "voices",
            Owned::Generation => "generations",
            Owned::Capture => "captures",
            Owned::Story => "stories",
            Owned::CalendarEvent => "calendar_events",
            Owned::DubProject => "dub_owners",
        }
    }
}

/// v3: calendar events become per-owner, which changes their unique key —
/// SQLite cannot alter a constraint, so the table is rebuilt once.
fn migrate_calendar_owner(conn: &Connection) -> Result<()> {
    let has_owner = conn
        .prepare("SELECT 1 FROM pragma_table_info('calendar_events') WHERE name = 'owner'")?
        .exists([])?;
    if has_owner {
        return Ok(());
    }
    conn.execute_batch(
        "BEGIN;
         CREATE TABLE calendar_events_v3 (
             id TEXT PRIMARY KEY,
             uid TEXT NOT NULL,
             title TEXT NOT NULL,
             starts_at TEXT NOT NULL,
             ends_at TEXT NOT NULL,
             location TEXT NOT NULL DEFAULT '',
             url TEXT NOT NULL DEFAULT '',
             organizer TEXT NOT NULL DEFAULT '',
             attendees TEXT NOT NULL DEFAULT '[]',
             description TEXT NOT NULL DEFAULT '',
             source TEXT NOT NULL DEFAULT '',
             meeting_id TEXT REFERENCES meetings(id) ON DELETE SET NULL,
             created_at TEXT NOT NULL,
             owner TEXT NOT NULL DEFAULT '',
             UNIQUE(owner, uid, starts_at)
         );
         INSERT INTO calendar_events_v3 (id,uid,title,starts_at,ends_at,location,url,organizer,attendees,description,source,meeting_id,created_at)
             SELECT id,uid,title,starts_at,ends_at,location,url,organizer,attendees,description,source,meeting_id,created_at FROM calendar_events;
         DROP TABLE calendar_events;
         ALTER TABLE calendar_events_v3 RENAME TO calendar_events;
         CREATE INDEX IF NOT EXISTS idx_calendar_starts ON calendar_events(starts_at);
         CREATE INDEX IF NOT EXISTS idx_calendar_owner ON calendar_events(owner);
         COMMIT;",
    )?;
    Ok(())
}

fn add_column_if_missing(conn: &Connection, table: &str, column: &str, ddl: &str) -> Result<()> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let exists = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .filter_map(|name| name.ok())
        .any(|name| name == column);
    if !exists {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {ddl}"))?;
    }
    Ok(())
}
