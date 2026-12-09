//! Stories: the multi-track timeline editor from Voicebox, implemented as
//! durable rows so a story survives restarts and can be rendered to one WAV.
//!
//! A story has clips on any number of tracks; each clip has a start offset, a
//! voice, optional effects and its own script. Rendering synthesises every clip
//! on-device and mixes them at their offsets.

use anyhow::Result;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::db::Db;
use crate::models::{new_id, now, Effect};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Story {
    pub id: String,
    pub title: String,
    pub description: String,
    pub language: String,
    pub status: String,
    pub audio_path: Option<String>,
    pub duration_ms: i64,
    pub error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoryClip {
    pub id: String,
    pub story_id: String,
    pub track: i32,
    pub position_ms: i64,
    pub text: String,
    pub voice_id: Option<String>,
    pub engine: Option<String>,
    pub effects: Vec<Effect>,
    pub audio_path: Option<String>,
    pub duration_ms: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewStory {
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_language")]
    pub language: String,
}

fn default_language() -> String {
    "en".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoryUpdate {
    pub title: Option<String>,
    pub description: Option<String>,
    pub language: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewClip {
    #[serde(default)]
    pub track: i32,
    #[serde(default)]
    pub position_ms: i64,
    pub text: String,
    #[serde(default)]
    pub voice_id: Option<String>,
    #[serde(default)]
    pub engine: Option<String>,
    #[serde(default)]
    pub effects: Vec<Effect>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipUpdate {
    pub track: Option<i32>,
    pub position_ms: Option<i64>,
    pub text: Option<String>,
    pub voice_id: Option<String>,
    pub engine: Option<String>,
    pub effects: Option<Vec<Effect>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceSample {
    pub id: String,
    pub voice_id: String,
    pub path: String,
    pub seconds: f64,
    pub created_at: String,
}

const STORY_COLS: &str =
    "id,title,description,language,status,audio_path,duration_ms,error,created_at,updated_at";
const CLIP_COLS: &str =
    "id,story_id,track,position_ms,text,voice_id,engine,effects,audio_path,duration_ms,created_at";

fn row_to_story(row: &rusqlite::Row<'_>) -> rusqlite::Result<Story> {
    Ok(Story {
        id: row.get(0)?,
        title: row.get(1)?,
        description: row.get(2)?,
        language: row.get(3)?,
        status: row.get(4)?,
        audio_path: row.get(5)?,
        duration_ms: row.get(6)?,
        error: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

fn row_to_clip(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoryClip> {
    let effects: String = row.get(7)?;
    Ok(StoryClip {
        id: row.get(0)?,
        story_id: row.get(1)?,
        track: row.get(2)?,
        position_ms: row.get(3)?,
        text: row.get(4)?,
        voice_id: row.get(5)?,
        engine: row.get(6)?,
        effects: serde_json::from_str(&effects).unwrap_or_default(),
        audio_path: row.get(8)?,
        duration_ms: row.get(9)?,
        created_at: row.get(10)?,
    })
}

impl Db {
    // ----------------------------------------------------------------- stories
    pub fn create_story(&self, new: &NewStory) -> Result<Story> {
        let ts = now();
        let story = Story {
            id: new_id(),
            title: if new.title.trim().is_empty() {
                "Untitled story".into()
            } else {
                new.title.trim().to_string()
            },
            description: new.description.clone(),
            language: new.language.clone(),
            status: "draft".into(),
            audio_path: None,
            duration_ms: 0,
            error: None,
            created_at: ts.clone(),
            updated_at: ts,
        };
        let conn = self.lock();
        conn.execute(
            "INSERT INTO stories (id,title,description,language,status,audio_path,duration_ms,error,created_at,updated_at) \
             VALUES (?1,?2,?3,?4,'draft',NULL,0,NULL,?5,?6)",
            params![
                story.id,
                story.title,
                story.description,
                story.language,
                story.created_at,
                story.updated_at
            ],
        )?;
        Ok(story)
    }

    pub fn list_stories(&self, owner: Option<&str>) -> Result<Vec<Story>> {
        let conn = self.lock();
        let sql = format!(
            "SELECT {STORY_COLS} FROM stories WHERE (?1 IS NULL OR owner = ?1) ORDER BY created_at DESC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![owner], row_to_story)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_story(&self, id: &str) -> Result<Option<Story>> {
        let conn = self.lock();
        let sql = format!("SELECT {STORY_COLS} FROM stories WHERE id = ?1");
        let mut stmt = conn.prepare(&sql)?;
        Ok(stmt.query_row(params![id], row_to_story).optional()?)
    }

    pub fn update_story(&self, id: &str, patch: &StoryUpdate) -> Result<Option<Story>> {
        let Some(story) = self.get_story(id)? else {
            return Ok(None);
        };
        let title = patch.title.clone().unwrap_or(story.title);
        let description = patch.description.clone().unwrap_or(story.description);
        let language = patch.language.clone().unwrap_or(story.language);
        {
            let conn = self.lock();
            conn.execute(
                "UPDATE stories SET title=?2, description=?3, language=?4, updated_at=?5 WHERE id=?1",
                params![id, title, description, language, now()],
            )?;
        }
        self.get_story(id)
    }

    pub fn set_story_status(
        &self,
        id: &str,
        status: &str,
        audio_path: Option<&str>,
        duration_ms: i64,
        error: Option<&str>,
    ) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE stories SET status=?2, audio_path=COALESCE(?3, audio_path), duration_ms=?4, \
             error=?5, updated_at=?6 WHERE id=?1",
            params![id, status, audio_path, duration_ms, error, now()],
        )?;
        Ok(())
    }

    pub fn delete_story(&self, id: &str) -> Result<bool> {
        let conn = self.lock();
        Ok(conn.execute("DELETE FROM stories WHERE id = ?1", params![id])? > 0)
    }

    // ------------------------------------------------------------------- clips
    pub fn list_clips(&self, story_id: &str) -> Result<Vec<StoryClip>> {
        let conn = self.lock();
        let sql = format!(
            "SELECT {CLIP_COLS} FROM story_clips WHERE story_id=?1 ORDER BY position_ms, track"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![story_id], row_to_clip)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn add_clip(&self, story_id: &str, new: &NewClip) -> Result<StoryClip> {
        let clip = StoryClip {
            id: new_id(),
            story_id: story_id.to_string(),
            track: new.track.max(0),
            position_ms: new.position_ms.max(0),
            text: new.text.trim().to_string(),
            voice_id: new.voice_id.clone(),
            engine: new.engine.clone(),
            effects: new.effects.clone(),
            audio_path: None,
            duration_ms: 0,
            created_at: now(),
        };
        {
            let conn = self.lock();
            conn.execute(
                "INSERT INTO story_clips (id,story_id,track,position_ms,text,voice_id,engine,effects,audio_path,duration_ms,created_at) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,NULL,0,?9)",
                params![
                    clip.id,
                    clip.story_id,
                    clip.track,
                    clip.position_ms,
                    clip.text,
                    clip.voice_id,
                    clip.engine,
                    serde_json::to_string(&clip.effects)?,
                    clip.created_at
                ],
            )?;
        }
        self.touch_story(story_id)?;
        Ok(clip)
    }

    pub fn update_clip(&self, id: &str, patch: &ClipUpdate) -> Result<Option<StoryClip>> {
        let Some(clip) = self.get_clip(id)? else {
            return Ok(None);
        };
        let track = patch.track.unwrap_or(clip.track);
        let position_ms = patch.position_ms.unwrap_or(clip.position_ms).max(0);
        let text = patch.text.clone().unwrap_or(clip.text);
        let voice_id = patch.voice_id.clone().or(clip.voice_id);
        let engine = patch.engine.clone().or(clip.engine);
        let effects = patch.effects.clone().unwrap_or(clip.effects);
        {
            let conn = self.lock();
            conn.execute(
                "UPDATE story_clips SET track=?2, position_ms=?3, text=?4, voice_id=?5, engine=?6, \
                 effects=?7, audio_path=NULL, duration_ms=0 WHERE id=?1",
                params![
                    id,
                    track,
                    position_ms,
                    text,
                    voice_id,
                    engine,
                    serde_json::to_string(&effects)?
                ],
            )?;
        }
        self.touch_story(&clip.story_id)?;
        self.get_clip(id)
    }

    pub fn get_clip(&self, id: &str) -> Result<Option<StoryClip>> {
        let conn = self.lock();
        let sql = format!("SELECT {CLIP_COLS} FROM story_clips WHERE id = ?1");
        let mut stmt = conn.prepare(&sql)?;
        Ok(stmt.query_row(params![id], row_to_clip).optional()?)
    }

    pub fn set_clip_audio(&self, id: &str, path: &str, duration_ms: i64) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE story_clips SET audio_path=?2, duration_ms=?3 WHERE id=?1",
            params![id, path, duration_ms],
        )?;
        Ok(())
    }

    pub fn delete_clip(&self, id: &str) -> Result<bool> {
        let story_id: Option<String> = {
            let conn = self.lock();
            conn.query_row(
                "SELECT story_id FROM story_clips WHERE id=?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?
        };
        let removed = {
            let conn = self.lock();
            conn.execute("DELETE FROM story_clips WHERE id=?1", params![id])? > 0
        };
        if let Some(story_id) = story_id {
            self.touch_story(&story_id)?;
        }
        Ok(removed)
    }

    fn touch_story(&self, story_id: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE stories SET updated_at=?2 WHERE id=?1",
            params![story_id, now()],
        )?;
        Ok(())
    }

    // --------------------------------------------------------- voice samples
    pub fn add_voice_sample(
        &self,
        voice_id: &str,
        path: &str,
        seconds: f64,
    ) -> Result<VoiceSample> {
        let sample = VoiceSample {
            id: new_id(),
            voice_id: voice_id.to_string(),
            path: path.to_string(),
            seconds,
            created_at: now(),
        };
        {
            let conn = self.lock();
            conn.execute(
                "INSERT INTO voice_samples (id,voice_id,path,seconds,created_at) VALUES (?1,?2,?3,?4,?5)",
                params![sample.id, sample.voice_id, sample.path, sample.seconds, sample.created_at],
            )?;
            // Keep the legacy single-sample column pointing at the newest clip
            // so older clients and the export format keep working.
            conn.execute(
                "UPDATE voices SET sample_path=?2, sample_seconds=?3 WHERE id=?1",
                params![voice_id, path, seconds],
            )?;
        }
        Ok(sample)
    }

    pub fn list_voice_samples(&self, voice_id: &str) -> Result<Vec<VoiceSample>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id,voice_id,path,seconds,created_at FROM voice_samples WHERE voice_id=?1 ORDER BY created_at",
        )?;
        let rows = stmt.query_map(params![voice_id], |row| {
            Ok(VoiceSample {
                id: row.get(0)?,
                voice_id: row.get(1)?,
                path: row.get(2)?,
                seconds: row.get(3)?,
                created_at: row.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn delete_voice_sample(&self, id: &str) -> Result<Option<String>> {
        let path: Option<String> = {
            let conn = self.lock();
            let found = conn
                .query_row(
                    "SELECT path FROM voice_samples WHERE id=?1",
                    params![id],
                    |row| row.get(0),
                )
                .optional()?;
            if found.is_some() {
                conn.execute("DELETE FROM voice_samples WHERE id=?1", params![id])?;
            }
            found
        };
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::NewVoice;

    fn db() -> Db {
        Db::in_memory().expect("db")
    }

    fn voice(db: &Db) -> String {
        let new = NewVoice {
            name: "Morgan".into(),
            description: String::new(),
            language: "en".into(),
            engine: "kokoro".into(),
            persona: String::new(),
            default_effects: vec![],
            sample_base64: None,
            sample_seconds: 0.0,
        };
        db.create_voice(&new, None).expect("voice").id
    }

    #[test]
    fn story_clip_lifecycle() {
        let db = db();
        let story = db
            .create_story(&NewStory {
                title: "Launch trailer".into(),
                description: String::new(),
                language: "en".into(),
            })
            .expect("story");
        assert_eq!(story.status, "draft");

        let clip = db
            .add_clip(
                &story.id,
                &NewClip {
                    track: 1,
                    position_ms: 1500,
                    text: "We are live.".into(),
                    voice_id: None,
                    engine: None,
                    effects: vec![],
                },
            )
            .expect("clip");
        assert_eq!(clip.track, 1);
        assert_eq!(clip.position_ms, 1500);

        let moved = db
            .update_clip(
                &clip.id,
                &ClipUpdate {
                    track: Some(0),
                    position_ms: Some(0),
                    text: None,
                    voice_id: None,
                    engine: None,
                    effects: None,
                },
            )
            .expect("update")
            .expect("present");
        assert_eq!(moved.track, 0);
        assert_eq!(moved.position_ms, 0);

        db.set_clip_audio(&clip.id, "/tmp/clip.wav", 1200)
            .expect("audio");
        let clips = db.list_clips(&story.id).expect("clips");
        assert_eq!(clips[0].duration_ms, 1200);
        assert_eq!(clips[0].audio_path.as_deref(), Some("/tmp/clip.wav"));

        assert!(db.delete_clip(&clip.id).expect("delete"));
        assert!(db.list_clips(&story.id).expect("clips").is_empty());
        assert!(db.delete_story(&story.id).expect("delete story"));
        assert!(db.get_story(&story.id).expect("get").is_none());
    }

    #[test]
    fn deleting_a_story_cascades_clips() {
        let db = db();
        let story = db
            .create_story(&NewStory {
                title: "Cascade".into(),
                description: String::new(),
                language: "en".into(),
            })
            .expect("story");
        db.add_clip(
            &story.id,
            &NewClip {
                track: 0,
                position_ms: 0,
                text: "one".into(),
                voice_id: None,
                engine: None,
                effects: vec![],
            },
        )
        .expect("clip");
        db.delete_story(&story.id).expect("delete");
        assert!(db.list_clips(&story.id).expect("clips").is_empty());
    }

    #[test]
    fn multi_sample_profiles_keep_every_clip() {
        let db = db();
        let id = voice(&db);
        db.add_voice_sample(&id, "/samples/a.wav", 3.0).expect("a");
        db.add_voice_sample(&id, "/samples/b.wav", 4.5).expect("b");
        let samples = db.list_voice_samples(&id).expect("samples");
        assert_eq!(samples.len(), 2);
        let found = db.get_voice(&id).expect("voice").expect("present");
        assert_eq!(
            found.sample_seconds, 4.5,
            "legacy column tracks the newest sample"
        );
        let removed = db
            .delete_voice_sample(&samples[0].id)
            .expect("delete sample");
        assert_eq!(removed.as_deref(), Some("/samples/a.wav"));
        assert_eq!(db.list_voice_samples(&id).expect("samples").len(), 1);
    }
}
