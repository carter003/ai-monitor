//! End-to-end collection tests against a temporary source tree.
//!
//! These exercise the *watermark* behaviour that the per-parser unit tests cannot
//! reach: first-run baseline, incremental reads, replay idempotence, rotation and
//! the `config.toml` mtime refresh.

use herdr_usage::{
    cost::{PriceTable, Priced},
    db, sources,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// A throwaway HOME laid out like the real one.
struct Fixture {
    root: PathBuf,
    paths: sources::SourcePaths,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("herdr-usage-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let paths = sources::SourcePaths {
            omp: root.join(".omp/agent/sessions/-project-x"),
            omp_profiles: root.join(".omp/profiles"),
            codex: root.join(".codex/sessions/2026/09/11"),
            grok_log: root.join(".grok/logs/unified.jsonl"),
            grok_config: root.join(".grok/config.toml"),
            opencode_db: root.join("opencode/opencode.db"),
            agy: root.join(".gemini/antigravity-cli/brain"),
            agy2: root.join(".gemini2/antigravity-cli/brain"),
        };
        let dirs: Vec<&Path> = vec![
            &paths.omp,
            &paths.codex,
            paths.grok_log.parent().expect("parent"),
            paths.opencode_db.parent().expect("parent"),
            &paths.agy,
            &paths.agy2,
        ];
        for dir in dirs {
            fs::create_dir_all(dir).expect("fixture dir");
        }
        fs::write(&paths.grok_config, "[models]\ndefault = \"grok-4.6\"\n").expect("grok config");
        Self { root, paths }
    }

    fn append(&self, path: &Path, text: &str) {
        use std::io::Write;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("open for append");
        file.write_all(text.as_bytes()).expect("append");
    }

    fn db_path(&self) -> PathBuf {
        self.root.join("usage.db")
    }

    fn connection(&self) -> rusqlite::Connection {
        db::open(&self.db_path()).expect("open db")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn count(connection: &rusqlite::Connection, source: &str) -> i64 {
    connection
        .query_row(
            "SELECT COUNT(*) FROM usage_event WHERE source = ?1",
            [source],
            |row| row.get(0),
        )
        .expect("count")
}

const OMP_LINE: &str = r#"{"id":"681cad2e","timestamp":"2026-09-10T16:38:17.999Z","type":"message","message":{"role":"assistant","model":"deepseek-v4.1-flash","provider":"codebuddy","usage":{"input":211,"output":86,"cacheRead":22144,"cacheWrite":0,"totalTokens":22441}}}"#;

const CODEX_TURN: &str = r#"{"timestamp":"2026-09-10T16:00:00.000Z","type":"turn_context","payload":{"turn_id":"t1","model":"gpt-5.6-luna"}}"#;
const CODEX_SESSION_META: &str = r#"{"timestamp":"2026-09-10T15:59:59.000Z","type":"session_meta","payload":{"id":"codex-session-1","session_id":"codex-session-1"}}"#;

const CODEX_TURN_ASTRA: &str = r#"{"timestamp":"2026-09-10T16:00:30.000Z","type":"turn_context","payload":{"turn_id":"t2","model":"gpt-6-astra"}}"#;
const CODEX_COUNT: &str = r#"{"timestamp":"2026-09-10T16:00:01.000Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":29027,"cached_input_tokens":17152,"output_tokens":484,"reasoning_output_tokens":69,"total_tokens":29511},"last_token_usage":{"input_tokens":16067,"cached_input_tokens":12672,"output_tokens":157,"reasoning_output_tokens":0,"total_tokens":16224}}}}"#;

const CODEX_NULL_INFO: &str = r#"{"timestamp":"2026-09-10T16:00:02.000Z","type":"event_msg","payload":{"type":"token_count","info":null}}"#;

const GROK_LINE: &str = r#"{"ts":"2026-09-10T09:51:07.339Z","src":"shell","pid":1,"ver":"1.0.25","lvl":"info","sid":"01a08a84","msg":"shell.turn.inference_done","ctx":{"loop_index":3,"prompt_tokens":323742,"cached_prompt_tokens":321280,"completion_tokens":2792,"reasoning_tokens":506}}"#;

#[test]
fn the_first_round_records_the_baseline_and_backfills_nothing() {
    let fixture = Fixture::new("baseline");
    // Pre-existing history, exactly what must NOT be collected.
    let history = format!("{OMP_LINE}\n{CODEX_TURN}\n{CODEX_COUNT}\n{GROK_LINE}\n");
    let omp_file = fixture.paths.omp.join("old.jsonl");
    fs::write(&omp_file, &history).expect("seed omp");
    let codex_file = fixture.paths.codex.join("rollout-old.jsonl");
    fs::write(&codex_file, &history).expect("seed codex");
    fs::write(&fixture.paths.grok_log, &history).expect("seed grok");

    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    let report = collector.run_round(&mut connection, 1_000).expect("round");

    assert_eq!(report.inserted, 0, "第一轮只记录水位，不回填历史");
    assert_eq!(count(&connection, "omp"), 0);
    assert_eq!(count(&connection, "codex"), 0);
    assert_eq!(count(&connection, "grok"), 0);

    // New activity after the baseline is collected.
    fixture.append(&omp_file, &format!("{OMP_LINE}\n"));
    fixture.append(&codex_file, &format!("{CODEX_COUNT}\n"));
    fixture.append(&fixture.paths.grok_log, &format!("{GROK_LINE}\n"));
    let report = collector
        .run_round(&mut connection, 2_000)
        .expect("round 2");
    assert_eq!(report.inserted, 3);
    assert_eq!(count(&connection, "omp"), 1);
    assert_eq!(count(&connection, "codex"), 1);
    assert_eq!(count(&connection, "grok"), 1);
}

#[test]
fn a_large_backlog_is_batched_without_losing_events_at_chunk_boundaries() {
    let fixture = Fixture::new("chunked-backlog");
    let file = fixture.paths.codex.join("rollout-backlog.jsonl");
    fs::write(&file, format!("{CODEX_SESSION_META}\n{CODEX_TURN}\n")).unwrap();
    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    collector.run_round(&mut connection, 1_000).unwrap();

    fixture.append(&file, &format!("{CODEX_COUNT}\n").repeat(2_000));
    let report = collector.run_round(&mut connection, 2_000).unwrap();
    assert_eq!(report.inserted, 2_000);
    assert_eq!(count(&connection, "codex"), 2_000);
    assert_eq!(
        collector
            .run_round(&mut connection, 3_000)
            .unwrap()
            .inserted,
        0
    );
}

#[test]
fn a_live_file_seen_for_the_first_time_is_read_from_zero() {
    // Regression: omp buffers session writes, so a log can be created minutes
    // after its session started and already hold inference records. The old
    // code baselined any unseen file at its current size, which dropped those
    // records permanently (measured: 11 events / ~318k tokens lost on
    // 2026-09-11). A resumed round must instead read the file from zero.
    let fixture = Fixture::new("live-omp");
    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    // Round 1 over an empty corpus: cold start, records the baseline.
    collector
        .run_round(&mut connection, 1_000)
        .expect("cold round");

    // A brand-new omp file that was born with content (as if omp flushed a
    // buffered session in one write).
    let born = fixture.paths.omp.join("born-with-events.jsonl");
    fs::write(&born, format!("{OMP_LINE}\n{OMP_LINE}\n")).expect("write born file");

    // Resumed round: the file has no watermark, its mtime is fresh, and the
    // collector has run before — the born events must be collected, not
    // baselined away. The duplicate envelope id keeps the count at one.
    let report = collector.run_round(&mut connection, 2_000).expect("round");
    assert_eq!(report.inserted, 1, "born events are collected");
    assert_eq!(count(&connection, "omp"), 1);

    // Replays are still absorbed by the primary key.
    let report = collector
        .run_round(&mut connection, 3_000)
        .expect("round 2");
    assert_eq!(report.inserted, 0);
    assert_eq!(count(&connection, "omp"), 1);
}

#[test]
fn a_cold_start_still_baselines_a_fresh_file_instead_of_backfilling() {
    // The complement of the fix: on the very first round (no persisted cursor)
    // an existing corpus is history by definition, so even a file whose mtime
    // is seconds old must be baselined, not backfilled.
    let fixture = Fixture::new("cold-omp");
    let fresh = fixture.paths.omp.join("fresh-history.jsonl");
    fs::write(&fresh, format!("{OMP_LINE}\n")).expect("seed fresh file");

    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    let report = collector.run_round(&mut connection, 1_000).expect("round");
    assert_eq!(report.inserted, 0, "首轮只记录水位，不回填历史");
    assert_eq!(count(&connection, "omp"), 0);

    // Growth after the baseline is still collected normally.
    fixture.append(&fresh, &format!("{OMP_LINE}\n"));
    let report = collector
        .run_round(&mut connection, 2_000)
        .expect("round 2");
    assert_eq!(report.inserted, 1);
}
#[test]
fn a_resumed_codex_round_recovers_the_model_beyond_the_64k_head() {
    // Regression: a service restart keeps the persisted watermarks but drops
    // the in-memory `turn_context` model map. The old head-recovery scanned
    // only the first 64 KB, while measured rollouts carry their first
    // `turn_context` at ~85 KB — so every `token_count` between the watermark
    // and the next `turn_context` was stored with a NULL model (measured: 240
    // events / 35.2M tokens invisible in the per-model table on 2026-09-11).
    let fixture = Fixture::new("codex-restart");
    let file = fixture.paths.codex.join("rollout-restart.jsonl");

    // History written before the collector ever ran: the turn_context sits at
    // ~85 KB, past the old 64 KB recovery window, followed by filler that
    // keeps it there.
    let filler = "{\"type\":\"other\"}\n".repeat(2000);
    let mut history = format!("{CODEX_TURN}\n{filler}");
    // Pad the turn_context line region to just past 64 KB before the counts.
    while history.len() < 70 * 1024 {
        history.push_str("{\"type\":\"other\"}\n");
    }
    fs::write(&file, &history).expect("seed codex history");

    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    collector
        .run_round(&mut connection, 1_000)
        .expect("baseline");

    // Simulate a restart: a fresh collector resumes from the persisted
    // watermark, while the file keeps a model switch in its history region.
    let mut restarted = sources::Collector::new(fixture.paths.clone());

    // The session switched models mid-file (e.g. `/model`), past the head of
    // the file: a second turn_context deep in the history region selects
    // gpt-6-astra, so the recovered model must be the latest one, not the
    // file's initial gpt-5.6-luna.
    fixture.append(&file, &format!("{CODEX_TURN_ASTRA}\n"));
    restarted
        .run_round(&mut connection, 1_500)
        .expect("astra turn");

    fixture.append(&file, &format!("{CODEX_COUNT}\n"));
    let report = restarted
        .run_round(&mut connection, 2_000)
        .expect("resumed round");
    assert_eq!(report.inserted, 1);
    let model: Option<String> = connection
        .query_row(
            "SELECT model FROM usage_event WHERE source = 'codex'",
            [],
            |row| row.get(0),
        )
        .expect("model");
    assert_eq!(
        model.as_deref(),
        Some("gpt-6-astra"),
        "the latest turn_context before the watermark must win"
    );
}

#[test]
fn a_second_omp_profile_session_tree_is_collected_too() {
    // The `pro2` profile is a second omp login; its sessions live outside
    // `~/.omp/agent/sessions` and were invisible before the second root.
    let fixture = Fixture::new("omp-profiles");
    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    collector
        .run_round(&mut connection, 1_000)
        .expect("cold round");

    let sessions = fixture.paths.omp_profiles.join("pro2/agent/sessions/-p2");
    fs::create_dir_all(&sessions).expect("profile sessions dir");
    fs::write(sessions.join("x.jsonl"), format!("{OMP_LINE}\n")).expect("seed profile session");

    let report = collector.run_round(&mut connection, 2_000).expect("round");
    assert_eq!(
        report.inserted, 1,
        "the second profile's events are collected"
    );
    let (source, provider): (String, Option<String>) = connection
        .query_row(
            "SELECT source, provider FROM usage_event WHERE event_id = '681cad2e'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("profile event");
    assert_eq!(source, "omp", "both profiles stay under the omp source");
    assert_eq!(provider.as_deref(), Some("codebuddy"));
}

#[test]
fn backfill_fills_the_provider_of_rows_written_before_the_column_existed() {
    let fixture = Fixture::new("omp-backfill");
    let file = fixture.paths.omp.join("old.jsonl");
    fs::write(&file, format!("{OMP_LINE}\n")).expect("seed session");
    let mut connection = fixture.connection();
    connection
        .execute(
            "INSERT INTO usage_event(source, event_id, model, model_source, input_total, cache_read, cache_write, output_total, reasoning, cost_usd, occurred_at)
             VALUES ('omp','681cad2e','deepseek-v4.1-flash','event',22355,22144,0,86,0,NULL,1789058297999)",
            [],
        )
        .expect("pre-provider row");
    let roots = vec![fixture.paths.omp.clone()];
    assert_eq!(
        sources::backfill_omp_provider(&mut connection, &roots).expect("backfill"),
        1
    );
    let provider: Option<String> = connection
        .query_row(
            "SELECT provider FROM usage_event WHERE event_id = '681cad2e'",
            [],
            |row| row.get(0),
        )
        .expect("provider");
    assert_eq!(provider.as_deref(), Some("codebuddy"));
    // Idempotent: nothing is left to fill on a second pass.
    assert_eq!(
        sources::backfill_omp_provider(&mut connection, &roots).expect("second pass"),
        0
    );
}

#[test]
fn opencode_account_rotation_is_stored_per_request() {
    let fixture = Fixture::new("omp-opencode-account-timeline");
    let file = fixture.paths.omp.join("session.jsonl");
    fs::write(&file, "").expect("seed session file");

    let auth_db = fixture
        .paths
        .omp
        .parent()
        .expect("sessions parent")
        .join("agent.db");
    let auth = rusqlite::Connection::open(auth_db).expect("auth db");
    auth.execute_batch(
        "CREATE TABLE auth_credentials(
             id INTEGER PRIMARY KEY, provider TEXT, credential_type TEXT, data TEXT
         );
         CREATE TABLE cache(key TEXT PRIMARY KEY, value TEXT);
         INSERT INTO auth_credentials VALUES
             (7, 'opencode-go', 'api_key', '{\"key\":\"account-a\"}'),
             (8, 'opencode-go', 'api_key', '{\"key\":\"account-b\"}');",
    )
    .expect("auth schema");
    drop(auth);

    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    collector
        .run_round(&mut connection, 1_000)
        .expect("baseline");

    let message = |id: &str, at: i64| {
        format!(
            r#"{{"id":"{id}","type":"message","message":{{"role":"assistant","provider":"opencode-go","model":"m","timestamp":{at},"duration":10,"usage":{{"input":1,"output":2}}}}}}"#
        )
    };
    let lines = [
        r#"{"type":"session","id":"session-1"}"#.to_owned(),
        r#"{"type":"custom","customType":"herdr-api-key-sticky-v1","data":{"action":"pin","provider":"opencode-go","sessionId":"session-1","credentialId":7,"at":100}}"#.to_owned(),
        message("request-a", 1000),
        r#"{"type":"custom","customType":"herdr-api-key-sticky-v1","data":{"action":"release","provider":"opencode-go","sessionId":"session-1","reason":"rotation","at":1200}}"#.to_owned(),
        r#"{"type":"custom","customType":"herdr-api-key-sticky-v1","data":{"action":"pin","provider":"opencode-go","sessionId":"session-1","credentialId":8,"at":1300}}"#.to_owned(),
        message("request-b", 2000),
    ];
    fixture.append(&file, &format!("{}\n", lines.join("\n")));
    assert_eq!(
        collector
            .run_round(&mut connection, 2_000)
            .expect("timeline round")
            .inserted,
        2
    );

    // Simulate rows produced by the former final-sticky-only collector. The
    // one-off migration must recover both exact request owners from the file.
    connection
        .execute(
            "UPDATE usage_event SET account_key='old', account_label='old',
             account_source='sticky_cache'",
            [],
        )
        .expect("downgrade account metadata");
    assert_eq!(
        sources::backfill_omp_api_key_timeline(
            &mut connection,
            std::slice::from_ref(&fixture.paths.omp),
        )
        .expect("timeline backfill"),
        2
    );

    let rows: Vec<(String, String, String)> = connection
        .prepare(
            "SELECT event_id, account_label, account_source
             FROM usage_event ORDER BY occurred_at",
        )
        .expect("query")
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .expect("rows")
        .collect::<Result<_, _>>()
        .expect("collect rows");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].0, "request-a");
    assert_eq!(rows[1].0, "request-b");
    assert_ne!(rows[0].1, rows[1].1, "one session must retain both keys");
    assert_eq!(rows[0].2, "session_pin");
    assert_eq!(rows[1].2, "session_pin");
}

#[test]
fn a_second_round_with_no_new_bytes_inserts_nothing() {
    let fixture = Fixture::new("idle");
    let omp_file = fixture.paths.omp.join("s.jsonl");
    fs::write(&omp_file, "").expect("seed");
    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    collector
        .run_round(&mut connection, 1_000)
        .expect("baseline");
    fixture.append(&omp_file, &format!("{OMP_LINE}\n"));
    assert_eq!(
        collector
            .run_round(&mut connection, 2_000)
            .expect("round")
            .inserted,
        1
    );
    // Measured constraint: “不读已消费字节”. Nothing new means no events, and the
    // same line must not be counted twice.
    for at in 3_000..3_010 {
        assert_eq!(
            collector
                .run_round(&mut connection, at)
                .expect("round")
                .inserted,
            0
        );
    }
    assert_eq!(count(&connection, "omp"), 1);
}

#[test]
fn a_partial_line_is_held_back_until_it_is_complete() {
    let fixture = Fixture::new("partial");
    let omp_file = fixture.paths.omp.join("s.jsonl");
    fs::write(&omp_file, "").expect("seed");
    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    collector
        .run_round(&mut connection, 1_000)
        .expect("baseline");

    // Half a JSON object flushed without a newline, as a mid-write flush looks.
    let split = OMP_LINE.len() / 2;
    fixture.append(&omp_file, &OMP_LINE[..split]);
    assert_eq!(
        collector
            .run_round(&mut connection, 2_000)
            .expect("round")
            .inserted,
        0,
        "a truncated line must not be parsed"
    );
    fixture.append(&omp_file, &format!("{}\n", &OMP_LINE[split..]));
    assert_eq!(
        collector
            .run_round(&mut connection, 3_000)
            .expect("round")
            .inserted,
        1,
        "the completed line must be picked up exactly once"
    );
    assert_eq!(count(&connection, "omp"), 1);
}

#[test]
fn a_restart_in_the_middle_of_a_line_recovers_the_completed_record() {
    let fixture = Fixture::new("resume");
    let omp_file = fixture.paths.omp.join("s.jsonl");
    fs::write(&omp_file, "").expect("seed");
    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    collector
        .run_round(&mut connection, 1_000)
        .expect("baseline");

    // A writer flushes half a line and the collector consumes those bytes; the
    // fragment is held in the watermark, not in memory, because the process can
    // restart at any moment.
    let split = OMP_LINE.len() / 2;
    fixture.append(&omp_file, &OMP_LINE[..split]);
    collector.run_round(&mut connection, 2_000).expect("round");

    // Restart: a fresh collector with fresh in-memory state.
    let mut restarted = sources::Collector::new(fixture.paths.clone());
    restarted
        .run_round(&mut connection, 2_500)
        .expect("idle round");

    // The writer completes the line. The resumed collector must recover the whole
    // record, not just the tail fragment.
    fixture.append(&omp_file, &format!("{}\n", &OMP_LINE[split..]));
    let report = restarted.run_round(&mut connection, 3_000).expect("round");
    assert_eq!(
        report.inserted, 1,
        "the completed line must be recovered after a restart"
    );
    let id: String = connection
        .query_row(
            "SELECT event_id FROM usage_event WHERE source='omp'",
            [],
            |row| row.get(0),
        )
        .expect("row");
    assert_eq!(
        id, "681cad2e",
        "the recovered line must parse as the original JSON"
    );
}

#[test]
fn rotation_restarts_the_read_from_zero_without_duplicating() {
    let fixture = Fixture::new("rotate");
    let grok = fixture.paths.grok_log.clone();
    fs::write(&grok, "").expect("seed");
    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    collector
        .run_round(&mut connection, 1_000)
        .expect("baseline");

    fixture.append(&grok, &format!("{GROK_LINE}\n"));
    assert_eq!(
        collector
            .run_round(&mut connection, 2_000)
            .expect("round")
            .inserted,
        1
    );

    // Truncate: the same bytes are written again, which the primary key absorbs.
    fs::write(&grok, format!("{GROK_LINE}\n")).expect("truncate");
    let report = collector.run_round(&mut connection, 3_000).expect("round");
    assert_eq!(report.inserted, 0, "replayed bytes must be ignored");
    assert_eq!(count(&connection, "grok"), 1);
}

#[test]
fn codex_model_is_recovered_from_turn_context_and_survives_later_files() {
    let fixture = Fixture::new("codex-context");
    let file = fixture.paths.codex.join("rollout-a.jsonl");
    fs::write(&file, "").expect("seed");
    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    collector
        .run_round(&mut connection, 1_000)
        .expect("baseline");

    // A token_count before any turn_context has no model at all.
    fixture.append(&file, &format!("{CODEX_COUNT}\n"));
    collector.run_round(&mut connection, 2_000).expect("round");
    let model: Option<String> = connection
        .query_row(
            "SELECT model FROM usage_event WHERE source = 'codex'",
            [],
            |row| row.get(0),
        )
        .expect("model");
    assert_eq!(model, None, "no turn_context has been seen yet");

    // After the turn_context the model is recovered, and `info: null` is skipped
    // rather than panicking.
    fixture.append(
        &file,
        &format!("{CODEX_TURN}\n{CODEX_NULL_INFO}\n{CODEX_COUNT}\n"),
    );
    let report = collector.run_round(&mut connection, 3_000).expect("round");
    assert_eq!(report.inserted, 1, "info: null must be skipped, not stored");
    let rows: Vec<(Option<String>, Option<String>)> = {
        let mut statement = connection
            .prepare("SELECT model, model_source FROM usage_event WHERE source='codex' ORDER BY occurred_at")
            .expect("prepare");
        let mapped = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("query");
        mapped.filter_map(Result::ok).collect()
    };
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].0.as_deref(), Some("gpt-5.6-luna"));
    assert_eq!(rows[1].1.as_deref(), Some("context"));
}

#[test]
fn codex_seeds_the_model_from_a_pre_watermark_turn_context() {
    let fixture = Fixture::new("codex-seed");
    let file = fixture.paths.codex.join("rollout-seed.jsonl");
    // History that the baseline round will skip: it still describes the session.
    fs::write(&file, format!("{CODEX_SESSION_META}\n{CODEX_TURN}\n")).expect("seed history");
    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    collector
        .run_round(&mut connection, 1_000)
        .expect("baseline");

    // A new append after the watermark belongs to the turn_context above, so it
    // must carry that model rather than NULL.
    fixture.append(&file, &format!("{CODEX_COUNT}\n"));
    let report = collector.run_round(&mut connection, 2_000).expect("round");
    assert_eq!(report.inserted, 1);
    let (model, source, session, provider): (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = connection
        .query_row(
            "SELECT model, model_source, session_id, provider
             FROM usage_event WHERE source='codex'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("row");
    assert_eq!(model.as_deref(), Some("gpt-5.6-luna"));
    assert_eq!(source.as_deref(), Some("context"));
    assert_eq!(session.as_deref(), Some("codex-session-1"));
    assert_eq!(provider.as_deref(), Some("openai-codex"));
}

#[test]
fn grok_model_falls_back_to_config_and_refreshes_on_mtime_change() {
    let fixture = Fixture::new("grok-config");
    let grok = fixture.paths.grok_log.clone();
    fs::write(&grok, "").expect("seed");
    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    collector
        .run_round(&mut connection, 1_000)
        .expect("baseline");

    fixture.append(&grok, &format!("{GROK_LINE}\n"));
    collector.run_round(&mut connection, 2_000).expect("round");
    let (model, source): (Option<String>, Option<String>) = connection
        .query_row(
            "SELECT model, model_source FROM usage_event WHERE source='grok'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("row");
    assert_eq!(model.as_deref(), Some("grok-4.6"));
    assert_eq!(source.as_deref(), Some("config_fallback"));

    // Switch the default model and touch the file; the next round must pick it up
    // without a restart.
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(
        &fixture.paths.grok_config,
        "[models]\ndefault = \"grok-4.5\"\n",
    )
    .expect("rewrite config");
    let later = GROK_LINE.replace(
        "\"ts\":\"2026-09-10T09:51:07.339Z\"",
        "\"ts\":\"2026-09-10T10:00:00.000Z\"",
    );
    fixture.append(&grok, &format!("{later}\n"));
    collector.run_round(&mut connection, 3_000).expect("round");
    let models: Vec<String> = {
        let mut statement = connection
            .prepare("SELECT model FROM usage_event WHERE source='grok' ORDER BY occurred_at")
            .expect("prepare");
        let mapped = statement.query_map([], |row| row.get(0)).expect("query");
        mapped.filter_map(Result::ok).collect()
    };
    assert_eq!(models, vec!["grok-4.6", "grok-4.5"]);
}

#[test]
fn the_grok_default_model_reader_ignores_the_fork_secondary_model() {
    // `fork_secondary_model` lives under [ui] and must never be used.
    let text = "[ui]\nfork_secondary_model = \"grok-4.5\"\n\n[models]\ndefault = \"grok-4.6\"\n";
    assert_eq!(sources::default_model(text).as_deref(), Some("grok-4.6"));
    assert_eq!(sources::default_model("[ui]\nx = 1\n"), None);
    assert_eq!(sources::default_model(""), None);
}

fn seed_opencode(path: &Path) {
    let connection = rusqlite::Connection::open(path).expect("opencode db");
    connection
        .execute("CREATE TABLE message(id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, time_updated INTEGER, data TEXT)", [])
        .expect("schema");
}

fn insert_message(connection: &rusqlite::Connection, rowid: i64, model: &str, input: i64) {
    let data = format!(
        r#"{{"role":"assistant","modelID":"{model}","providerID":"opencode-go","tokens":{{"input":{input},"output":10,"reasoning":0,"cache":{{"read":5,"write":0}}}},"time":{{"created":1700000000000}}}}"#
    );
    connection
        .execute(
            "INSERT INTO message(rowid, id, data) VALUES (?1, ?2, ?3)",
            rusqlite::params![rowid, format!("m{rowid}"), data],
        )
        .expect("insert message");
}

#[test]
fn the_first_opencode_round_baselines_instead_of_backfilling() {
    let fixture = Fixture::new("opencode-baseline");
    seed_opencode(&fixture.paths.opencode_db);
    {
        let reader = rusqlite::Connection::open(&fixture.paths.opencode_db).expect("open");
        // Pre-collector history, exactly what must NOT be collected.
        for rowid in 1..=3 {
            insert_message(&reader, rowid, "deepseek-v4-flash", 100);
        }
    }
    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());

    let report = collector
        .run_round(&mut connection, 1_000)
        .expect("first round");
    assert_eq!(report.inserted, 0, "第一轮只记录水位，不回填 opencode 历史");
    assert_eq!(count(&connection, "opencode"), 0);

    // Activity after the baseline is collected; the replayed window must not
    // resurrect the baselined rows.
    {
        let reader = rusqlite::Connection::open(&fixture.paths.opencode_db).expect("open");
        insert_message(&reader, 4, "deepseek-v4-flash", 200);
    }
    let report = collector
        .run_round(&mut connection, 2_000)
        .expect("second round");
    assert_eq!(report.inserted, 1);
    for at in 3_000..3_003 {
        assert_eq!(
            collector
                .run_round(&mut connection, at)
                .expect("replay round")
                .inserted,
            0,
            "every later round re-reads the window; rows must stay single"
        );
    }
    assert_eq!(count(&connection, "opencode"), 1);
}

#[test]
fn opencode_replays_its_window_without_double_counting() {
    let fixture = Fixture::new("opencode-window");
    seed_opencode(&fixture.paths.opencode_db);
    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    collector
        .run_round(&mut connection, 1_000)
        .expect("baseline");

    {
        let reader = rusqlite::Connection::open(&fixture.paths.opencode_db).expect("open");
        insert_message(&reader, 1, "deepseek-v4-flash", 100);
    }
    assert_eq!(
        collector
            .run_round(&mut connection, 2_000)
            .expect("round")
            .inserted,
        1
    );
    {
        let reader = rusqlite::Connection::open(&fixture.paths.opencode_db).expect("open");
        insert_message(&reader, 2, "deepseek-v4-flash", 200);
    }
    assert_eq!(
        collector
            .run_round(&mut connection, 3_000)
            .expect("round")
            .inserted,
        1
    );
    // Every later round re-reads the same 2000-row window; both rows must stay
    // single rows rather than being counted again.
    for at in 4_000..4_005 {
        assert_eq!(
            collector
                .run_round(&mut connection, at)
                .expect("round")
                .inserted,
            0
        );
    }
    assert_eq!(count(&connection, "opencode"), 2);
}

#[test]
fn an_opencode_row_filled_after_the_first_pass_is_picked_up_later() {
    let fixture = Fixture::new("opencode-backfill");
    seed_opencode(&fixture.paths.opencode_db);
    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    collector
        .run_round(&mut connection, 1_000)
        .expect("baseline");
    {
        let reader = rusqlite::Connection::open(&fixture.paths.opencode_db).expect("open");
        // A row that exists but has no usage yet — the measured "先建后填" shape,
        // created while the collector is already running.
        let empty = r#"{"role":"assistant","modelID":"deepseek-v4-flash","providerID":"opencode-go","tokens":{"input":0,"output":0,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":1700000000000}}"#;
        reader
            .execute(
                "INSERT INTO message(rowid, id, data) VALUES (1, 'm1', ?1)",
                rusqlite::params![empty],
            )
            .expect("insert empty");
    }
    collector.run_round(&mut connection, 2_000).expect("round");
    assert_eq!(
        count(&connection, "opencode"),
        0,
        "an all-zero row is not stored"
    );

    // The backfill lands later. Because the row was never stored as a zero row,
    // the replay window can insert the real numbers.
    {
        let reader = rusqlite::Connection::open(&fixture.paths.opencode_db).expect("open");
        let data = r#"{"role":"assistant","modelID":"deepseek-v4-flash","providerID":"opencode-go","tokens":{"input":700,"output":42,"reasoning":7,"cache":{"read":9,"write":0}},"time":{"created":1700000000000}}"#;
        reader
            .execute(
                "UPDATE message SET data = ?1 WHERE rowid = 1",
                rusqlite::params![data],
            )
            .expect("backfill");
    }
    let report = collector.run_round(&mut connection, 3_000).expect("round");
    assert_eq!(report.inserted, 1);
    let (input, output, reasoning): (i64, i64, i64) = connection
        .query_row(
            "SELECT input_total, output_total, reasoning FROM usage_event WHERE source='opencode'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("row");
    assert_eq!(input, 709, "700 net + 9 cache");
    assert_eq!(output, 49, "42 output + 7 reasoning");
    assert_eq!(reasoning, 7);
}

#[test]
fn pricing_is_applied_from_the_round_tables_and_re_read_each_round() {
    let fixture = Fixture::new("pricing");
    let omp_file = fixture.paths.omp.join("s.jsonl");
    fs::write(&omp_file, "").expect("seed");
    let mut connection = fixture.connection();
    // Price the model only after the collector has already seen it, to prove the
    // per-round reload works without a restart.
    let mut collector = sources::Collector::new(fixture.paths.clone());
    collector
        .run_round(&mut connection, 1_000)
        .expect("baseline");

    let line = OMP_LINE.replace(
        "\"timestamp\":\"2026-09-10T16:38:17.999Z\"",
        "\"timestamp\":\"2026-09-10T16:38:18.999Z\"",
    );
    fixture.append(&omp_file, &format!("{line}\n"));
    collector.run_round(&mut connection, 2_000).expect("round");
    let cost: Option<f64> = connection
        .query_row(
            "SELECT cost_usd FROM usage_event WHERE source='omp'",
            [],
            |row| row.get(0),
        )
        .expect("cost");
    assert_eq!(cost, None, "an unpriceable model stores NULL rather than 0");
    let unresolved: i64 = connection
        .query_row("SELECT COUNT(*) FROM unresolved_model", [], |row| {
            row.get(0)
        })
        .expect("count");
    assert_eq!(unresolved, 1);

    connection
        .execute(
            "INSERT INTO model_price(model_id, prompt, completion, cache_read, cache_write, remark, updated_at)
             VALUES ('codebuddy/deepseek-v4.1-flash', 0.000001, 0.000002, 0.0000001, NULL, NULL, 0)",
            [],
        )
        .expect("price");
    // A new event is required: the existing row keeps its NULL cost, which is the
    // documented "不阻断" behaviour.
    let line2 = OMP_LINE
        .replace(
            "\"timestamp\":\"2026-09-10T16:38:17.999Z\"",
            "\"timestamp\":\"2026-09-10T16:38:19.999Z\"",
        )
        .replace("\"id\":\"681cad2e\"", "\"id\":\"aaaabbbb\"");
    fixture.append(&omp_file, &format!("{line2}\n"));
    let report = collector.run_round(&mut connection, 3_000).expect("round");
    assert_eq!(
        report.inserted, 1,
        "an unpriced model must not block collection"
    );
    let priced: Option<f64> = connection
        .query_row(
            "SELECT cost_usd FROM usage_event WHERE event_id='aaaabbbb'",
            [],
            |row| row.get(0),
        )
        .expect("cost");
    // 211 fresh input + 22144 cache + 86 output.
    let expected = 211.0 * 0.000001 + 22_144.0 * 0.0000001 + 86.0 * 0.000002;
    assert!(
        priced.is_some_and(|value| (value - expected).abs() < 1e-12),
        "expected {expected}, got {priced:?}"
    );
}

#[test]
fn the_free_model_rule_keeps_usage_but_leaves_it_out_of_coverage() {
    let fixture = Fixture::new("free");
    let path = fixture.db_path();
    fs::write(fixture.paths.omp.join("s.jsonl"), "").expect("seed");
    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    collector
        .run_round(&mut connection, 1_000)
        .expect("baseline");

    // Every 2026-09 `-free` model observed locally: 12 of them.
    let free_models = [
        "deepseek-v4-flash-free",
        "minimax-m2.1-free",
        "hy3-free",
        "mimo-v2.5-free",
        "ox-alpha-free",
        "ling-3.0-flash-free",
        "glm-4.7-free",
        "muse-spark-1.3-contributor-free",
        "north-mini-code-free",
        "laguna-s-2.1-free",
        "nemotron-3-ultra-free",
        "minimax-m2.5-free",
    ];
    for model in free_models {
        connection
            .execute(
                "INSERT INTO model_alias(raw_model, model_id, ignore, resolved_by, remark)
                 VALUES (?1, NULL, 1, 'ignore', '免费通道不计价')",
                rusqlite::params![format!("opencode/{model}")],
            )
            .expect("alias");
    }
    let table = PriceTable::load(&connection).expect("load");
    for model in free_models {
        assert_eq!(
            table.resolve(&format!("opencode/{model}"), &zero_usage()),
            Priced::Ignored,
            "{model} must be ignored, not priced at 0"
        );
    }
    assert_eq!(table.price_count(), 0, "ignored models carry no price row");
    let _ = path;
}

fn zero_usage() -> herdr_usage::event::UsageEvent {
    herdr_usage::event::UsageEvent {
        input_total: 0,
        cache_read: 0,
        cache_write: 0,
        output_total: 0,
        reasoning: 0,
    }
}

#[test]
fn the_real_price_table_prices_the_measured_models() {
    // Guards the §6.4 matching chain against a price-table shape change: an
    // OpenRouter id is `vendor/model`, while the clients report `provider/model`
    // with their own provider names, so only the bare-name step can join them.
    let connection = rusqlite::Connection::open_in_memory().expect("memory db");
    db::initialize(&connection).expect("schema");
    for (model_id, prompt, completion, cache_read) in [
        (
            "meta/muse-spark-1.3-contributor",
            0.0000004,
            0.0000016,
            0.00000004,
        ),
        ("tencent/hy3", 0.0000001, 0.0000002, 0.00000001),
        (
            "deepseek/deepseek-v4-flash",
            0.00000008708,
            0.00000017416,
            0.000000017416,
        ),
    ] {
        connection
            .execute(
                "INSERT INTO model_price(model_id, prompt, completion, cache_read, cache_write, remark, updated_at)
                 VALUES (?1, ?2, ?3, ?4, NULL, NULL, 0)",
                rusqlite::params![model_id, prompt, completion, cache_read],
            )
            .expect("price");
    }
    let table = PriceTable::load(&connection).expect("load");
    let usage = herdr_usage::event::UsageEvent {
        input_total: 1_000,
        cache_read: 400,
        cache_write: 0,
        output_total: 200,
        reasoning: 0,
    };
    for raw in [
        "opencode-go/muse-spark-1.3-contributor",
        "opencode-go/hy3",
        "opencode-go/deepseek-v4-flash",
        "muse-spark-1.3-contributor",
    ] {
        match table.resolve(raw, &usage) {
            Priced::Cost(value) => assert!(value > 0.0, "{raw} priced at zero"),
            other => panic!("{raw} did not resolve: {other:?}"),
        }
    }
}

#[test]
fn a_model_absent_from_the_price_table_stays_unresolved() {
    let connection = rusqlite::Connection::open_in_memory().expect("memory db");
    db::initialize(&connection).expect("schema");
    connection
        .execute(
            "INSERT INTO model_price(model_id, prompt, completion, cache_read, cache_write, remark, updated_at)
             VALUES ('vendor/known', 0.1, 0.2, NULL, NULL, NULL, 0)",
            [],
        )
        .expect("price");
    let table = PriceTable::load(&connection).expect("load");
    let usage = zero_usage();
    // `ox-alpha-free` has no OpenRouter row at all; it must be reported, never
    // silently billed at zero.
    assert_eq!(
        table.resolve("opencode-go/ox-alpha-free", &usage),
        Priced::Unresolved
    );
    assert_eq!(table.resolve("brand-new-model", &usage), Priced::Unresolved);
}

#[test]
fn omp_model_usage_is_collected() {
    let fixture = Fixture::new("omp-model-usage");
    let omp_file = fixture.paths.omp.join("session.jsonl");
    fs::write(&omp_file, "").unwrap();

    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    collector.run_round(&mut connection, 1_000).unwrap();

    let model_usage_line = r#"{"type":"model_usage","id":"mu-001","timestamp":"2026-10-30T10:00:00.000Z","purpose":"find","role":"typesafe","api":"typesafe","provider":"typesafe","model":"jev-latest","usage":{"input":1000,"output":200,"cacheRead":0,"cacheWrite":0,"totalTokens":1200,"reasoningTokens":50}}"#;
    fixture.append(&omp_file, &format!("{model_usage_line}\n"));

    let report = collector.run_round(&mut connection, 2_000).unwrap();
    assert_eq!(report.inserted, 1);
    assert_eq!(count(&connection, "omp"), 1);

    let (model, provider, input, output): (String, String, i64, i64) = connection
        .query_row(
            "SELECT model, provider, input_total, output_total FROM usage_event WHERE event_id = 'mu-001'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(model, "jev-latest");
    assert_eq!(provider, "typesafe");
    assert_eq!(input, 1000);
    assert_eq!(output, 200);
}

#[test]
fn codex_token_usage_record_is_collected_and_ignores_duplicate_token_count() {
    let fixture = Fixture::new("codex-tur");
    let codex_file = fixture.paths.codex.join("rollout-tur.jsonl");
    fs::write(&codex_file, "").unwrap();

    let mut connection = fixture.connection();
    let mut collector = sources::Collector::new(fixture.paths.clone());
    collector.run_round(&mut connection, 1_000).unwrap();

    let turn = r#"{"timestamp":"2026-10-30T10:00:00.000Z","type":"turn_context","payload":{"turn_id":"t1","model":"gpt-6.1-sol"}}"#;
    let ur = r#"{"timestamp":"2026-10-30T10:00:05.000Z","type":"token_usage_record","payload":{"response_id":"resp-123","usage":{"input_tokens":5000,"cached_input_tokens":1000,"cache_write_input_tokens":0,"output_tokens":300,"reasoning_output_tokens":50,"total_tokens":5300}}}"#;
    let tc_dup1 = r#"{"timestamp":"2026-10-30T10:00:06.000Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":5000,"cached_input_tokens":1000,"output_tokens":300,"total_tokens":5300},"last_token_usage":{"input_tokens":5000,"cached_input_tokens":1000,"output_tokens":300,"total_tokens":5300}}}}"#;
    let tc_dup2 = r#"{"timestamp":"2026-10-30T10:00:10.000Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":5000,"cached_input_tokens":1000,"output_tokens":300,"total_tokens":5300},"last_token_usage":{"input_tokens":5000,"cached_input_tokens":1000,"output_tokens":300,"total_tokens":5300}}}}"#;

    fixture.append(
        &codex_file,
        &format!("{turn}\n{ur}\n{tc_dup1}\n{tc_dup2}\n"),
    );

    let report = collector.run_round(&mut connection, 2_000).unwrap();
    // Exactly 1 event inserted (the token_usage_record), both duplicate token_counts ignored!
    assert_eq!(report.inserted, 1);
    assert_eq!(count(&connection, "codex"), 1);

    let (model, input, output): (String, i64, i64) = connection
        .query_row(
            "SELECT model, input_total, output_total FROM usage_event WHERE source = 'codex'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(model, "gpt-6.1-sol");
    assert_eq!(input, 5000);
    assert_eq!(output, 300);
}

#[test]
fn agy_and_agy2_transcripts_are_collected_priced_and_backfilled() {
    let fixture = Fixture::new("agy-both");
    let agy_logs = fixture.paths.agy.join("conv-agy-1/.system_generated/logs");
    let agy2_logs = fixture
        .paths
        .agy2
        .join("conv-agy2-1/.system_generated/logs");
    fs::create_dir_all(&agy_logs).unwrap();
    fs::create_dir_all(&agy2_logs).unwrap();

    let agy_file = agy_logs.join("transcript.jsonl");
    let agy_full = agy_logs.join("transcript_full.jsonl");
    let agy2_file = agy2_logs.join("transcript.jsonl");

    let turn_agy = r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-11-26T10:00:00Z","model":"gemini-3.8-flash-high","input_tokens":2000,"cache_read_tokens":10000,"output_tokens":500}"#;
    let turn_agy2 = r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-11-26T10:01:00Z","model":"gemini-4-neon-high","input_tokens":3000,"cache_read_tokens":20000,"output_tokens":400}"#;
    let turn_claude = r#"{"step_index":4,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-11-26T10:02:00Z","model":"claude-opus-5-5-high","input_tokens":1000,"cache_read_tokens":5000,"output_tokens":200}"#;
    let checkpoint = r#"{"step_index":9,"source":"SYSTEM","type":"CHECKPOINT","status":"DONE","created_at":"2026-11-26T10:03:00Z","input_tokens":500,"cache_read_tokens":25000,"output_tokens":300}"#;

    fs::write(&agy_file, format!("{turn_agy}\n")).unwrap();
    // transcript_full.jsonl duplicates the same lines and must be ignored.
    fs::write(&agy_full, format!("{turn_agy}\n")).unwrap();
    fs::write(&agy2_file, format!("{turn_agy2}\n")).unwrap();

    let mut connection = fixture.connection();
    connection
        .execute_batch(
            "INSERT INTO model_price(model_id, prompt, completion, cache_read, cache_write, remark, updated_at) VALUES
             ('google/gemini-3.8-flash', 8.25e-7, 4.125e-6, 8.25e-8, NULL, NULL, 0),
             ('google/gemini-4-neon', 3e-6, 1.5e-5, 1.5e-7, NULL, NULL, 0),
             ('anthropic/claude-opus-5.5', 4e-6, 2e-5, 2e-7, NULL, NULL, 0);",
        )
        .unwrap();

    // Historical backfill imports both profiles, ignores transcript_full.jsonl,
    // and seeds the `agy` watermark so subsequent rounds have zero gap and zero duplicates.
    let backfilled = sources::backfill_agy_history(&mut connection, &fixture.paths).unwrap();
    assert_eq!(backfilled, 2);
    assert_eq!(count(&connection, "agy"), 2);

    // Subsequent live round sees no duplicate inserts, then picks up appended
    // Claude + Checkpoint lines and a brand-new live conversation file.
    let mut collector = sources::Collector::new(fixture.paths.clone());
    assert_eq!(
        collector
            .run_round(&mut connection, 1_000)
            .unwrap()
            .inserted,
        0
    );

    fixture.append(&agy2_file, &format!("{turn_claude}\n{checkpoint}\n"));
    let new_conv_logs = fixture.paths.agy.join("conv-agy-2/.system_generated/logs");
    fs::create_dir_all(&new_conv_logs).unwrap();
    fs::write(
        new_conv_logs.join("transcript.jsonl"),
        format!("{turn_agy}\n"),
    )
    .unwrap();

    let report = collector.run_round(&mut connection, 2_000).unwrap();
    assert_eq!(report.inserted, 3);
    assert_eq!(count(&connection, "agy"), 5);

    // (account_label, session_id, model, input_total, cache_read, output_total, cost_usd)
    type EventRow = (String, String, String, i64, i64, i64, Option<f64>);

    let rows: Vec<EventRow> = {
        let mut stmt = connection
            .prepare(
                "SELECT account_label, session_id, model, input_total, cache_read, output_total, cost_usd
                 FROM usage_event
                 WHERE source = 'agy'
                 ORDER BY occurred_at, session_id",
            )
            .unwrap();
        stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    };

    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0].0, "AGY");
    assert_eq!(rows[0].2, "gemini-3.8-flash");
    assert_eq!((rows[0].3, rows[0].4, rows[0].5), (12000, 10000, 500));
    assert!(rows[0].6.unwrap() > 0.0);

    assert_eq!(rows[2].0, "AGY2");
    assert_eq!(rows[2].2, "gemini-4-neon");
    assert_eq!((rows[2].3, rows[2].4, rows[2].5), (23000, 20000, 400));
    assert!(rows[2].6.unwrap() > 0.0);

    assert_eq!(rows[3].0, "AGY2");
    assert_eq!(rows[3].2, "claude-opus-5.5");
    assert_eq!((rows[3].3, rows[3].4, rows[3].5), (6000, 5000, 200));
    assert!(rows[3].6.unwrap() > 0.0);

    // Checkpoint inherited `claude-opus-5.5` from the preceding turn in conv-agy2-1.
    assert_eq!(rows[4].0, "AGY2");
    assert_eq!(rows[4].2, "claude-opus-5.5");
    assert_eq!((rows[4].3, rows[4].4, rows[4].5), (25500, 25000, 300));
    assert!(rows[4].6.unwrap() > 0.0);
}
