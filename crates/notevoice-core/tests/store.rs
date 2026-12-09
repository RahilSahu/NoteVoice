use notevoice_core::db::{Db, SCHEMA_VERSION};
use notevoice_core::models::*;
use notevoice_core::security;

fn db() -> Db {
    let db = Db::in_memory().expect("in-memory database");
    db.seed_presets().expect("preset voices");
    db
}

fn sample_meeting(db: &Db) -> Meeting {
    db.create_meeting(&NewMeeting {
        title: "Platform review".into(),
        platform: Some("notevoice".into()),
        language: Some("en".into()),
        started_at: Some("2026-02-01T09:00:00Z".into()),
        participants: vec!["Ada".into(), "Grace".into()],
        notes: None,
    })
    .expect("meeting created")
}

#[test]
fn meeting_lifecycle() {
    let db = db();
    let meeting = sample_meeting(&db);
    assert_eq!(meeting.status, "recording");
    assert_eq!(db.list_meetings(None, 10, None).unwrap().len(), 1);

    db.add_segment(
        &meeting.id,
        &NewSegment {
            start_ms: 0,
            end_ms: 2000,
            speaker: Some("Ada".into()),
            text: "Let's ship the privacy release.".into(),
            confidence: 0.95,
            source: Some("live".into()),
        },
    )
    .unwrap();
    db.add_segment(
        &meeting.id,
        &NewSegment {
            start_ms: 2000,
            end_ms: 5000,
            speaker: Some("Grace".into()),
            text: "Audit logs are green.".into(),
            confidence: 0.9,
            source: Some("live".into()),
        },
    )
    .unwrap();

    let segments = db.list_segments(&meeting.id).unwrap();
    assert_eq!(segments.len(), 2);
    assert_eq!(segments[1].speaker, "Grace");

    let updated = db
        .update_meeting(
            &meeting.id,
            &MeetingUpdate {
                title: Some("Privacy release review".into()),
                notes: None,
                language: None,
                status: None,
                ended_at: Some("2026-02-01T09:31:00Z".into()),
                participants: None,
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(updated.status, "completed");
    assert_eq!(updated.duration_ms, 31 * 60 * 1000);

    let hits = db.search("privacy", 10, None).unwrap();
    assert!(!hits.is_empty());

    assert!(db.delete_meeting(&meeting.id).unwrap());
    assert!(db.list_segments(&meeting.id).unwrap().is_empty());
    assert!(db.list_meetings(None, 10, None).unwrap().is_empty());
}

#[test]
fn presets_are_idempotent() {
    let db = db();
    let first = db.list_voices(None).unwrap();
    assert!(first.len() >= 20);
    assert!(first.iter().all(|v| v.is_preset));
    assert_eq!(db.seed_presets().unwrap(), 0);
    assert_eq!(db.list_voices(None).unwrap().len(), first.len());
}

#[test]
fn presets_cover_at_least_50_kokoro_voices() {
    let db = db();
    let presets: Vec<_> = db
        .list_voices(None)
        .unwrap()
        .into_iter()
        .filter(|voice| voice.is_preset)
        .collect();
    assert!(
        presets.len() >= 50,
        "expected >= 50 presets, got {}",
        presets.len()
    );
    assert_eq!(presets.len(), notevoice_core::db::PRESET_VOICES.len());
    assert_eq!(notevoice_core::db::PRESET_VOICES.len(), 54);

    // Every preset name is a real Kokoro voice id: <family><f|m>_<name>,
    // with a family letter from the Kokoro language families.
    let mut names: Vec<&str> = notevoice_core::db::PRESET_VOICES
        .iter()
        .map(|(name, _, _)| *name)
        .collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), 54, "preset ids must be unique");
    for (name, lang, _) in notevoice_core::db::PRESET_VOICES {
        let mut chars = name.chars();
        let family = chars.next().expect("family letter");
        let gender = chars.next().expect("gender letter");
        assert!(
            matches!(family, 'a' | 'b' | 'e' | 'f' | 'h' | 'i' | 'j' | 'p' | 'z'),
            "unexpected Kokoro family in {name}"
        );
        assert!(
            matches!(gender, 'f' | 'm'),
            "unexpected gender letter in {name}"
        );
        assert_eq!(chars.next(), Some('_'), "missing separator in {name}");
        assert!(!lang.is_empty());
        assert!(
            presets
                .iter()
                .any(|voice| voice.name == *name && voice.engine == "kokoro"),
            "preset {name} was not seeded as a Kokoro voice"
        );
    }
    // Spot-check well-known Kokoro ids across families.
    for known in [
        "af_heart",
        "am_michael",
        "bf_emma",
        "ff_siwis",
        "hf_alpha",
        "jm_kumo",
        "zf_xiaobei",
    ] {
        assert!(names.contains(&known), "missing Kokoro voice {known}");
    }
}

#[test]
fn voice_clone_and_persona() {
    let db = db();
    let voice = db
        .create_voice(
            &NewVoice {
                name: "Boardroom".into(),
                description: "Measured executive tone".into(),
                language: "en".into(),
                engine: "chatterbox".into(),
                persona: "A calm CFO who never exaggerates.".into(),
                default_effects: vec![Effect {
                    kind: "compression".into(),
                    amount: 0.4,
                }],
                sample_base64: None,
                sample_seconds: 12.5,
            },
            Some("/tmp/sample.wav".into()),
        )
        .unwrap();
    assert_eq!(voice.sample_seconds, 12.5);
    assert_eq!(voice.default_effects[0].kind, "compression");

    let patched = db
        .update_voice(&voice.id, None, None, Some("A blunt CFO."), None, None)
        .unwrap()
        .unwrap();
    assert_eq!(patched.persona, "A blunt CFO.");
    assert!(db.delete_voice(&voice.id).unwrap());

    // Presets cannot be deleted.
    let preset = db
        .list_voices(None)
        .unwrap()
        .into_iter()
        .find(|v| v.is_preset)
        .unwrap();
    assert!(!db.delete_voice(&preset.id).unwrap());
}

#[test]
fn generation_queue_states() {
    let db = db();
    let generation = db
        .create_generation(
            &NewGeneration {
                text: "Hello from the local stack".into(),
                voice_id: None,
                engine: Some("kokoro".into()),
                effects: Vec::new(),
                version_of: None,
                take: None,
                seed: Some(7),
                persona: false,
            },
            "kokoro",
        )
        .unwrap();
    assert_eq!(generation.status, "queued");

    db.set_generation_status(&generation.id, "running", None, None, 0, 24000)
        .unwrap();
    assert_eq!(db.recover_running_generations().unwrap(), 1);
    let recovered = db.get_generation(&generation.id).unwrap().unwrap();
    assert_eq!(recovered.status, "failed");
    assert!(recovered.error.unwrap().contains("restart"));

    db.set_generation_status(
        &generation.id,
        "completed",
        None,
        Some("/tmp/x.wav"),
        1500,
        24000,
    )
    .unwrap();
    assert!(db.set_generation_favorite(&generation.id, true).unwrap());
    assert_eq!(db.list_generations(10, true, None).unwrap().len(), 1);
}

#[test]
fn api_keys_are_hashed() {
    let db = db();
    let (record, secret) = db
        .add_api_key("ci", &["read".into(), "write".into()])
        .unwrap();
    assert!(secret.starts_with("nv_"));
    assert!(db.find_api_key(&secret).unwrap().is_some());
    assert!(db.find_api_key("nv_deadbeef").unwrap().is_none());
    assert_eq!(db.list_api_keys().unwrap().len(), 1);
    assert_ne!(record.scopes.len(), 0);
    assert!(db.delete_api_key(&record.id).unwrap());

    // Re-registering the same environment key is a no-op.
    db.ensure_api_key("bootstrap", "nv_test_key", &["*".into()])
        .unwrap();
    db.ensure_api_key("bootstrap", "nv_test_key", &["*".into()])
        .unwrap();
    assert!(db.find_api_key("nv_test_key").unwrap().is_some());
}

#[test]
fn security_helpers() {
    assert!(security::constant_time_eq("abc", "abc"));
    assert!(!security::constant_time_eq("abc", "abd"));
    assert!(!security::constant_time_eq("abc", "abcd"));
    assert!(security::has_scope(&["*".into()], "write"));
    assert!(security::has_scope(
        &["read".into(), "write".into()],
        "read"
    ));
    assert!(!security::has_scope(&["read".into()], "write"));
    let key = security::generate_key();
    assert_eq!(key.len(), 35);
    assert_ne!(key, security::generate_key());
    let hash = security::hash_key("secret");
    assert_eq!(hash.len(), 64);
    assert_ne!(hash, security::hash_key("secret2"));
}

#[test]
fn summaries_and_speakers() {
    let db = db();
    let meeting = sample_meeting(&db);
    db.add_segment(
        &meeting.id,
        &NewSegment {
            start_ms: 0,
            end_ms: 1000,
            speaker: Some("Speaker 1".into()),
            text: "Action: publish the audit report.".into(),
            confidence: 1.0,
            source: None,
        },
    )
    .unwrap();

    let summary = db
        .add_summary(
            &meeting.id,
            "standard",
            "local",
            "qwen3-1.7b",
            "## Summary\nWe reviewed the release.",
            &[ActionItem {
                owner: "Ada".into(),
                task: "Publish the audit report".into(),
                due: "Friday".into(),
            }],
        )
        .unwrap();
    assert_eq!(summary.actions.len(), 1);
    assert_eq!(db.list_summaries(&meeting.id).unwrap().len(), 1);

    let speakers = db
        .replace_speakers(&meeting.id, &["Speaker 1".into(), "Speaker 2".into()])
        .unwrap();
    assert_eq!(speakers.len(), 2);
    assert_ne!(speakers[0].color, speakers[1].color);
}

#[test]
fn captures_refine_and_settings() {
    let db = db();
    let capture = db
        .create_capture(
            "um so we should, uh, ship it",
            None,
            4200,
            "whisper-base",
            "en",
        )
        .unwrap();
    db.update_capture(&capture.id, None, Some("We should ship it."), None, None)
        .unwrap();
    let refreshed = db.get_capture(&capture.id).unwrap().unwrap();
    assert_eq!(refreshed.refined, "We should ship it.");

    db.set_setting("summary.provider", "ollama").unwrap();
    assert_eq!(
        db.get_setting("summary.provider").unwrap().as_deref(),
        Some("ollama")
    );
    assert_eq!(db.all_settings().unwrap().len(), 1);

    db.add_audit("key:ci", "meeting.export", "m1", "srt")
        .unwrap();
    assert_eq!(db.list_audit(10).unwrap().len(), 1);

    assert!(db.delete_capture(&capture.id).unwrap());
    let stats = db.stats().unwrap();
    assert_eq!(stats.captures, 0);
    assert!(stats.voices >= 20);
}

#[test]
fn retention_prunes_only_old_records() {
    let db = db();
    let meeting = sample_meeting(&db);
    db.create_capture("old dictation", None, 1000, "whisper-base", "en")
        .unwrap();

    // A cutoff in the past must not touch live data.
    assert_eq!(db.prune_older_than("1970-01-01T00:00:00.000Z").unwrap(), 0);
    assert!(db.get_meeting(&meeting.id).unwrap().is_some());

    // A cutoff in the future removes the meeting, its segments and captures.
    let removed = db.prune_older_than("2999-01-01T00:00:00.000Z").unwrap();
    assert_eq!(removed, 2);
    assert!(db.get_meeting(&meeting.id).unwrap().is_none());
    assert_eq!(db.stats().unwrap().captures, 0);
}

#[test]
fn search_limits_are_clamped() {
    let db = db();
    for index in 0..3 {
        let meeting = db
            .create_meeting(&NewMeeting {
                title: format!("Budget {index}"),
                platform: None,
                language: None,
                started_at: None,
                participants: Vec::new(),
                notes: Some("budget review".into()),
            })
            .unwrap();
        db.add_segment(
            &meeting.id,
            &NewSegment {
                start_ms: 0,
                end_ms: 500,
                speaker: None,
                text: "budget notes".into(),
                confidence: 1.0,
                source: None,
            },
        )
        .unwrap();
    }
    // Negative and zero limits used to mean "no LIMIT" in SQLite.
    assert!(db.search("budget", -1, None).unwrap().len() <= 2);
    assert!(db.search("budget", 0, None).unwrap().len() <= 2);
}

#[test]
fn schema_version_is_stamped_and_newer_files_are_refused() {
    let dir = std::env::temp_dir().join(format!("notevoice-schema-{}", uuid_like()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("notevoice.db");

    let db = Db::open(&path).expect("fresh database");
    assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
    drop(db);

    // Reopening an existing file must be idempotent and keep the version.
    let db = Db::open(&path).expect("reopen");
    assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
    drop(db);

    // A file from a newer release must be refused instead of written to.
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
    drop(conn);
    let error = match Db::open(&path) {
        Ok(_) => panic!("a newer schema must be refused"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("newer than this build"),
        "unexpected error: {error}"
    );

    std::fs::remove_dir_all(&dir).ok();
}

fn uuid_like() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-{}", std::process::id(), nanos)
}

#[test]
fn a_0_2_database_upgrades_in_place_to_the_current_schema() {
    let dir = std::env::temp_dir().join(format!("notevoice-upgrade-{}", uuid_like()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("notevoice.db");
    {
        // The 0.2.0 captures table (no `segments` column), stamped v1, with a row.
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE captures (id TEXT PRIMARY KEY, transcript TEXT NOT NULL, refined TEXT NOT NULL DEFAULT '', \
             audio_path TEXT, duration_ms INTEGER NOT NULL DEFAULT 0, stt_model TEXT NOT NULL DEFAULT '', \
             language TEXT NOT NULL DEFAULT 'en', created_at TEXT NOT NULL); \
             INSERT INTO captures (id, transcript, created_at) VALUES ('old', 'kept from 0.2', '2026-11-01T00:00:00Z'); \
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }
    let db = Db::open(&path).expect("upgrade");
    assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
    let old = db
        .get_capture("old")
        .unwrap()
        .expect("old capture survives");
    assert_eq!(old.transcript, "kept from 0.2");
    assert!(old.segments.is_empty());
    let segments = vec![notevoice_core::models::TimedText {
        start_ms: 0,
        end_ms: 900,
        text: "hello".into(),
    }];
    let new = db
        .create_capture_timed("hello", None, 900, "whisper-base", "en", &segments)
        .unwrap();
    assert_eq!(db.get_capture(&new.id).unwrap().unwrap().segments, segments);
    drop(db);
    // Opening again is a no-op.
    assert_eq!(
        Db::open(&path).unwrap().schema_version().unwrap(),
        SCHEMA_VERSION
    );
    std::fs::remove_dir_all(&dir).ok();
}

fn temp_db(tag: &str) -> (Db, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("notevoice-{tag}-{}", uuid_like()));
    std::fs::create_dir_all(&dir).unwrap();
    (Db::open(&dir.join("notevoice.db")).unwrap(), dir)
}

#[test]
fn rows_are_filtered_by_owner_and_admin_sees_all() {
    use notevoice_core::db::Owned;
    use notevoice_core::models::NewMeeting;
    let (db, dir) = temp_db("owners");
    let meeting = |title: &str| NewMeeting {
        title: title.into(),
        platform: None,
        language: None,
        started_at: None,
        participants: vec![],
        notes: Some("budget review".into()),
    };
    let a = db.create_meeting(&meeting("Alice sync")).unwrap();
    db.set_owner(Owned::Meeting, &a.id, "key:alice").unwrap();
    let b = db.create_meeting(&meeting("Bob sync")).unwrap();
    db.set_owner(Owned::Meeting, &b.id, "key:bob").unwrap();

    let alice = db.list_meetings(None, 50, Some("key:alice")).unwrap();
    assert_eq!(alice.len(), 1);
    assert_eq!(alice[0].id, a.id);
    assert_eq!(db.list_meetings(None, 50, None).unwrap().len(), 2);
    assert!(db
        .search("budget", 50, Some("key:bob"))
        .unwrap()
        .iter()
        .all(|hit| hit.meeting_id.as_deref() == Some(b.id.as_str())));
    assert_eq!(
        db.owner_of(Owned::Meeting, &a.id).unwrap().as_deref(),
        Some("key:alice")
    );
    assert_eq!(db.owner_of(Owned::Meeting, "missing").unwrap(), None);

    // Presets stay visible to everyone; a cloned voice only to its owner.
    let presets = db.list_voices(Some("key:bob")).unwrap();
    assert!(presets.iter().all(|v| v.is_preset));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_0_3_0_calendar_table_is_rebuilt_with_per_owner_keys() {
    let dir = std::env::temp_dir().join(format!("notevoice-cal-{}", uuid_like()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("notevoice.db");
    drop(Db::open(&path).unwrap());
    {
        // Simulate a v2 file: drop the owner column by restoring the v2 table.
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "DROP TABLE calendar_events;
             CREATE TABLE calendar_events (id TEXT PRIMARY KEY, uid TEXT NOT NULL, title TEXT NOT NULL,
               starts_at TEXT NOT NULL, ends_at TEXT NOT NULL, location TEXT NOT NULL DEFAULT '',
               url TEXT NOT NULL DEFAULT '', organizer TEXT NOT NULL DEFAULT '', attendees TEXT NOT NULL DEFAULT '[]',
               description TEXT NOT NULL DEFAULT '', source TEXT NOT NULL DEFAULT '', meeting_id TEXT,
               created_at TEXT NOT NULL, UNIQUE(uid, starts_at));
             INSERT INTO calendar_events (id,uid,title,starts_at,ends_at,created_at)
               VALUES ('e1','u1','Kept','2030-01-01T10:00:00+00:00','2030-01-01T11:00:00+00:00','2026-01-01');
             PRAGMA user_version = 2;",
        )
        .unwrap();
    }
    let db = Db::open(&path).unwrap();
    assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
    assert_eq!(
        db.get_calendar_event("e1").unwrap().unwrap()["title"],
        "Kept"
    );

    // The same invite imported by two users is two rows, one each.
    let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:shared\r\nSUMMARY:All hands\r\nDTSTART:20300102T100000Z\r\nDURATION:PT1H\r\nEND:VEVENT\r\nEND:VCALENDAR";
    let from = chrono::DateTime::parse_from_rfc3339("2030-01-01T00:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let events = notevoice_core::calendar::parse(ics, from, from + chrono::Duration::days(5));
    db.upsert_calendar_events(&events, "a.ics", "key:alice")
        .unwrap();
    db.upsert_calendar_events(&events, "b.ics", "key:bob")
        .unwrap();
    let window = ("2030-01-01T00:00:00+00:00", "2030-01-05T00:00:00+00:00");
    assert_eq!(
        db.calendar_between(window.0, window.1, 50, Some("key:alice"))
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        db.calendar_between(window.0, window.1, 50, None)
            .unwrap()
            .len(),
        3
    );
    assert_eq!(db.clear_calendar(Some("key:bob")).unwrap(), 1);
    std::fs::remove_dir_all(&dir).ok();
}
