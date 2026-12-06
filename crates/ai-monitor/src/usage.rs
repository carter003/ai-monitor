//! Read-only queries over the herdr token-usage database.
//!
//! One owner for the aggregation SQL (§9.13) and the interval boundaries, so the
//! numbers the TUI shows cannot drift from the collector's accounting rules.
//!
//! The connection is opened read-only and kept for the life of the worker thread;
//! reopening it every frame would re-resolve the path and re-read the schema.
//! A missing file is not an error to panic on: `SQLITE_OPEN_READ_ONLY` returns
//! `Err` and the caller degrades to the "not connected" state.

use crate::model::{HourUsage, ModelUsage, UsageStats, UsageTotal};
use chrono::{Datelike, Duration as ChronoDuration, Local, NaiveDate, TimeZone, Timelike};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

/// Everything the token page needs, read in one pass.
pub struct Reader {
    connection: Connection,
}

impl Reader {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        Ok(Self { connection })
    }

    /// Read every panel. Returns an error only when a query fails; an empty
    /// database is a valid, all-zero result.
    pub fn load(&self, usage_start: Option<NaiveDate>) -> rusqlite::Result<UsageStats> {
        let now = Local::now();
        let day_start = local_midnight(now, Period::Day);
        let week_start = local_midnight(now, Period::Week);
        let month_start = local_midnight(now, Period::Month);
        let year_start = local_midnight(now, Period::Year);
        let rolling_24h = now.timestamp_millis() - 24 * 3600 * 1000;

        let all_total = self.total(None)?;
        let hourly_24h = match self.hourly_24h(&now) {
            Ok(hours) => hours,
            Err(error) if is_missing_table(&error) => Vec::new(),
            Err(error) => return Err(error),
        };
        Ok(UsageStats {
            models: self.models(rolling_24h)?,
            hourly_24h,
            month_models: self.models_with_limit(month_start, 10)?,
            day_total: self.total(Some(day_start))?,
            week_total: self.total(Some(week_start))?,
            month_total: self.total(Some(month_start))?,
            year_total: self.total(Some(year_start))?,
            all_total,
            running_days: self.running_days(now, usage_start)?,
            error: None,
        })
    }

    /// Rolling 24 local hours: closed hours come from the collector's hourly
    /// rollup, the in-progress hour from the raw events. Hours the rollup has
    /// not archived yet, and windows that contain a repeated local hour
    /// (DST fall-back), are filled from elapsed-hour event buckets. A database
    /// from before `usage_hourly` existed still loads; the trend then uses
    /// events only.
    fn hourly_24h(&self, now: &chrono::DateTime<Local>) -> rusqlite::Result<Vec<HourUsage>> {
        let current = hour_start(*now);
        let slots: Vec<_> = (0..24i64)
            .map(|back| current - ChronoDuration::hours(23 - back))
            .collect();
        self.hourly_for_slots(&slots, now)
    }

    fn hourly_for_slots(
        &self,
        slots: &[chrono::DateTime<Local>],
        now: &chrono::DateTime<Local>,
    ) -> rusqlite::Result<Vec<HourUsage>> {
        let Some(first) = slots.first() else {
            return Ok(Vec::new());
        };
        let Some(last) = slots.last() else {
            return Ok(Vec::new());
        };
        let origin_ms = first.timestamp_millis();
        let now_ms = now.timestamp_millis();
        let use_events = !self.table_exists("usage_hourly")? || repeated_local_hours(slots);
        let live_from_ms = if use_events {
            origin_ms
        } else {
            self.hourly_watermark_ms()?
                .clamp(origin_ms, last.timestamp_millis())
        };
        let live = self.elapsed_hour_tokens(
            origin_ms,
            live_from_ms,
            now_ms.saturating_add(1),
            slots.len(),
        )?;
        let archived = if use_events || live_from_ms <= origin_ms {
            HashMap::new()
        } else {
            self.hourly_archive(slots)?
        };
        Ok(slots
            .iter()
            .enumerate()
            .map(|(index, at)| {
                let tokens = if at.timestamp_millis() >= live_from_ms {
                    live[index]
                } else {
                    archived
                        .get(&(at.format("%Y-%m-%d").to_string(), at.hour() as u8))
                        .copied()
                        .unwrap_or(0)
                };
                HourUsage {
                    hour: at.hour() as u8,
                    tokens,
                }
            })
            .collect())
    }

    fn table_exists(&self, name: &str) -> rusqlite::Result<bool> {
        self.connection
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [name],
                |_| Ok(()),
            )
            .optional()
            .map(|row| row.is_some())
    }

    fn hourly_watermark_ms(&self) -> rusqlite::Result<i64> {
        if !self.table_exists("collect_offset")? {
            return Ok(0);
        }
        let cursor: Option<String> = self
            .connection
            .query_row(
                "SELECT cursor FROM collect_offset WHERE kind = ?1",
                [herdr_usage::db::HOURLY_ROLLUP_KIND],
                |row| row.get(0),
            )
            .optional()?;
        Ok(cursor.and_then(|value| value.parse().ok()).unwrap_or(0))
    }

    fn hourly_archive(
        &self,
        slots: &[chrono::DateTime<Local>],
    ) -> rusqlite::Result<HashMap<(String, u8), u64>> {
        let Some(first) = slots.first() else {
            return Ok(HashMap::new());
        };
        let Some(last) = slots.last() else {
            return Ok(HashMap::new());
        };
        let mut statement = self.connection.prepare(
            "SELECT day, hour, tokens FROM usage_hourly
             WHERE model = ''
               AND day >= ?1 AND day <= ?2
               AND (day > ?1 OR hour >= ?3)
               AND (day < ?2 OR hour <= ?4)",
        )?;
        let rows = statement.query_map(
            rusqlite::params![
                first.format("%Y-%m-%d").to_string(),
                last.format("%Y-%m-%d").to_string(),
                i64::from(first.hour()),
                i64::from(last.hour())
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, u8>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )?;
        let mut archived = HashMap::new();
        for row in rows {
            let (day, hour, tokens) = row?;
            archived.insert((day, hour), tokens.max(0) as u64);
        }
        Ok(archived)
    }

    fn elapsed_hour_tokens(
        &self,
        origin_ms: i64,
        from_ms: i64,
        end_ms: i64,
        slots: usize,
    ) -> rusqlite::Result<Vec<u64>> {
        let mut buckets = vec![0u64; slots];
        if slots == 0 || end_ms <= from_ms {
            return Ok(buckets);
        }
        let mut statement = self.connection.prepare(
            "SELECT occurred_at, input_total + output_total
             FROM usage_event
             WHERE occurred_at >= ?1 AND occurred_at < ?2",
        )?;
        let rows = statement.query_map([from_ms, end_ms], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?))
        })?;
        for row in rows {
            let (at, tokens) = row?;
            let delta = at - origin_ms;
            if delta < 0 {
                continue;
            }
            let index = (delta / 3_600_000) as usize;
            if index < slots {
                buckets[index] = buckets[index].saturating_add(tokens.unwrap_or(0).max(0) as u64);
            }
        }
        Ok(buckets)
    }

    /// Interval totals: tokens and money since `since_ms`, or over the whole
    /// table when it is `None`.
    ///
    /// No join to `model_alias`: the totals count every event, including models
    /// the ranking filters out, and aliasing is the ranking's business.
    fn total(&self, since_ms: Option<i64>) -> rusqlite::Result<UsageTotal> {
        let (clause, parameter) = match since_ms {
            Some(value) => ("WHERE occurred_at >= ?1", Some(value)),
            None => ("", None),
        };
        let sql = format!(
            "SELECT SUM(input_total + output_total),
                    SUM(cost_usd)
             FROM usage_event
             {clause}"
        );
        let read = |row: &rusqlite::Row<'_>| {
            // `SUM` over an empty table is NULL, not 0, so both aggregates are
            // read as an Option.
            let tokens: Option<i64> = row.get(0)?;
            let cost: Option<f64> = row.get(1)?;
            Ok((tokens.unwrap_or(0), cost.unwrap_or(0.0)))
        };
        let (tokens, cost) = match parameter {
            Some(value) => self.connection.query_row(&sql, [value], read)?,
            None => self.connection.query_row(&sql, [], read)?,
        };
        Ok(UsageTotal {
            tokens: tokens.max(0) as u64,
            cost,
        })
    }

    /// Inclusive number of local calendar days from the first event through today.
    /// When `usage_start` is set (config key `usage_start`), the first day is
    /// taken from that date instead of the earliest record in the database.
    fn running_days(
        &self,
        now: chrono::DateTime<Local>,
        usage_start: Option<NaiveDate>,
    ) -> rusqlite::Result<u64> {
        let first: Option<i64> =
            self.connection
                .query_row("SELECT MIN(occurred_at) FROM usage_event", [], |row| {
                    row.get(0)
                })?;
        let Some(first_ms) = first else {
            return Ok(0);
        };
        let Some(first) = Local.timestamp_millis_opt(first_ms).single() else {
            return Ok(0);
        };
        let first_date = usage_start.unwrap_or(first.date_naive());
        let elapsed = (now.date_naive() - first_date).num_days();
        Ok(elapsed.max(0) as u64 + 1)
    }
    /// The existing model table: rolling 24-hour totals, top six.
    fn models(&self, since_ms: i64) -> rusqlite::Result<Vec<ModelUsage>> {
        self.models_with_limit(since_ms, 6)
    }

    /// Model ranking over an arbitrary interval and row limit.
    ///
    /// Grouping is by `COALESCE(alias.model_id, event.model)` so one model seen
    /// through two clients (an omp `vendor/model` and an opencode `provider/model`)
    /// collapses into a single row instead of two.
    fn models_with_limit(&self, since_ms: i64, limit: i64) -> rusqlite::Result<Vec<ModelUsage>> {
        let mut statement = self.connection.prepare(
            "SELECT COALESCE(a.model_id, e.model)              AS model,
                    SUM(e.input_total)                         AS input_total,
                    SUM(e.cache_read)                          AS cache_read,
                    SUM(e.output_total)                        AS output,
                    SUM(e.reasoning)                           AS reasoning,
                    SUM(e.cost_usd)                            AS cost
             FROM usage_event e
             LEFT JOIN model_alias a ON a.raw_model = e.model
             WHERE e.occurred_at >= ?1
               AND e.model IS NOT NULL
               AND IFNULL(a.ignore, 0) = 0
             -- Grouping by the bare name `model` would bind to the base column
             -- `e.model`, not to the aliased expression, so one model reported
             -- under two client spellings would stay two rows.
             GROUP BY COALESCE(a.model_id, e.model)
             ORDER BY SUM(e.input_total + e.output_total) DESC, model ASC
             LIMIT ?2",
        )?;
        let rows = statement.query_map(rusqlite::params![since_ms, limit], |row| {
            let input_total: Option<i64> = row.get(1)?;
            let cache_read: Option<i64> = row.get(2)?;
            let output: Option<i64> = row.get(3)?;
            let reasoning: Option<i64> = row.get(4)?;
            let cost: Option<f64> = row.get(5)?;
            Ok(ModelUsage {
                model: row.get(0)?,
                input_total: input_total.unwrap_or(0).max(0) as u64,
                cache_read: cache_read.unwrap_or(0).max(0) as u64,
                output: output.unwrap_or(0).max(0) as u64,
                reasoning: reasoning.unwrap_or(0).max(0) as u64,
                cost,
            })
        })?;
        rows.collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Period {
    Day,
    Week,
    Month,
    Year,
}

/// Local-time start of the containing day / month / year, as UTC epoch ms.
///
/// `occurred_at` is stored in UTC, but "today" means today where the operator
/// sits, so the boundary is computed in the local zone and passed to SQL as an
/// instant.
fn local_midnight(now: chrono::DateTime<Local>, period: Period) -> i64 {
    let date = match period {
        Period::Day => now.date_naive(),
        Period::Week => {
            let days = now.weekday().num_days_from_monday();
            now.date_naive() - ChronoDuration::days(i64::from(days))
        }
        Period::Month => now.date_naive().with_day(1).unwrap_or(now.date_naive()),
        Period::Year => now
            .date_naive()
            .with_month(1)
            .and_then(|date| date.with_day(1))
            .unwrap_or(now.date_naive()),
    };
    let naive = date
        .and_hms_opt(0, 0, 0)
        .expect("midnight is always a valid time");
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|at| at.timestamp_millis())
        // A spring-forward day may not have a 00:00 instant; the next valid
        // moment is the honest boundary.
        .unwrap_or_else(|| {
            Local
                .from_local_datetime(&(naive + ChronoDuration::hours(1)))
                .earliest()
                .map(|at| at.timestamp_millis())
                .unwrap_or_else(|| now.timestamp_millis())
        })
}

fn hour_start(now: chrono::DateTime<Local>) -> chrono::DateTime<Local> {
    now.with_minute(0)
        .and_then(|at| at.with_second(0))
        .and_then(|at| at.with_nanosecond(0))
        .unwrap_or(now)
}

fn repeated_local_hours(slots: &[chrono::DateTime<Local>]) -> bool {
    let mut seen = HashSet::with_capacity(slots.len());
    slots
        .iter()
        .any(|at| !seen.insert((at.date_naive(), at.hour())))
}

fn is_missing_table(error: &rusqlite::Error) -> bool {
    match error {
        rusqlite::Error::SqliteFailure(_, Some(message)) => message.contains("no such table"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike;

    fn seeded() -> Connection {
        let connection = Connection::open_in_memory().expect("memory db");
        connection
            .execute_batch(
                "CREATE TABLE usage_event(
                     source TEXT NOT NULL, event_id TEXT NOT NULL, model TEXT, model_source TEXT,
                     input_total INTEGER NOT NULL, cache_read INTEGER NOT NULL,
                     cache_write INTEGER NOT NULL, output_total INTEGER NOT NULL,
                     reasoning INTEGER NOT NULL, cost_usd REAL, occurred_at INTEGER NOT NULL,
                     PRIMARY KEY(source, event_id)) WITHOUT ROWID;
                 CREATE TABLE model_alias(
                     raw_model TEXT PRIMARY KEY, model_id TEXT, ignore INTEGER NOT NULL DEFAULT 0,
                     resolved_by TEXT NOT NULL, remark TEXT);
                 CREATE TABLE collect_offset(
                     kind TEXT PRIMARY KEY, cursor TEXT NOT NULL);
                 CREATE TABLE usage_hourly(
                     day TEXT NOT NULL, hour INTEGER NOT NULL, model TEXT NOT NULL DEFAULT '',
                     input_total INTEGER NOT NULL, output_total INTEGER NOT NULL,
                     tokens INTEGER NOT NULL, cache_read INTEGER NOT NULL,
                     cost_usd REAL, events INTEGER NOT NULL,
                     PRIMARY KEY(day, hour, model));",
            )
            .expect("schema");
        connection
    }

    #[allow(clippy::too_many_arguments)]
    fn insert(
        connection: &Connection,
        source: &str,
        id: &str,
        model: &str,
        input: i64,
        cache: i64,
        output: i64,
        cost: Option<f64>,
        at: i64,
    ) {
        connection
            .execute(
                "INSERT INTO usage_event(source, event_id, model, model_source, input_total, cache_read, cache_write, output_total, reasoning, cost_usd, occurred_at)
                 VALUES (?1, ?2, ?3, 'event', ?4, ?5, 0, ?6, 0, ?7, ?8)",
                rusqlite::params![source, id, model, input, cache, output, cost, at],
            )
            .expect("insert");
    }

    fn reader(connection: Connection) -> Reader {
        Reader { connection }
    }

    fn set_watermark(connection: &Connection, ms: i64) {
        connection
            .execute(
                "INSERT INTO collect_offset(kind, cursor) VALUES (?1, ?2)
                 ON CONFLICT(kind) DO UPDATE SET cursor = excluded.cursor",
                rusqlite::params![herdr_usage::db::HOURLY_ROLLUP_KIND, ms.to_string()],
            )
            .expect("watermark");
    }

    fn seeded_events_only() -> Connection {
        let connection = Connection::open_in_memory().expect("memory db");
        connection
            .execute_batch(
                "CREATE TABLE usage_event(
                     source TEXT NOT NULL, event_id TEXT NOT NULL, model TEXT, model_source TEXT,
                     input_total INTEGER NOT NULL, cache_read INTEGER NOT NULL,
                     cache_write INTEGER NOT NULL, output_total INTEGER NOT NULL,
                     reasoning INTEGER NOT NULL, cost_usd REAL, occurred_at INTEGER NOT NULL,
                     PRIMARY KEY(source, event_id)) WITHOUT ROWID;
                 CREATE TABLE model_alias(
                     raw_model TEXT PRIMARY KEY, model_id TEXT, ignore INTEGER NOT NULL DEFAULT 0,
                     resolved_by TEXT NOT NULL, remark TEXT);",
            )
            .expect("schema");
        connection
    }

    fn archive_hour(connection: &Connection, at: chrono::DateTime<Local>, tokens: i64) {
        connection
            .execute(
                "INSERT INTO usage_hourly(day, hour, model, input_total, output_total, tokens, cache_read, cost_usd, events)
                 VALUES (?1, ?2, '', 0, 0, ?3, 0, 0.0, 1)",
                rusqlite::params![at.format("%Y-%m-%d").to_string(), i64::from(at.hour()), tokens],
            )
            .expect("archived hour");
    }

    #[test]
    fn totals_count_every_event_ignored_models_included() {
        let connection = seeded();
        // Two unpriced events of a model the ranking ignores, one priced event.
        insert(
            &connection,
            "opencode",
            "1",
            "opencode/free",
            10,
            0,
            1,
            None,
            100,
        );
        insert(
            &connection,
            "opencode",
            "2",
            "opencode/free",
            10,
            0,
            1,
            None,
            100,
        );
        insert(
            &connection,
            "omp",
            "3",
            "vendor/paid",
            10,
            0,
            1,
            Some(0.5),
            100,
        );
        connection
            .execute(
                "INSERT INTO model_alias VALUES ('opencode/free', NULL, 1, 'ignore', NULL)",
                [],
            )
            .expect("alias");
        let total = reader(connection).total(None).expect("total");
        assert_eq!(total.tokens, 33);
        assert_eq!(total.cost, 0.5);
    }

    #[test]
    fn an_empty_table_totals_zero() {
        let total = reader(seeded()).total(None).expect("total");
        assert_eq!(total.tokens, 0);
        assert_eq!(total.cost, 0.0);
    }

    #[test]
    fn rolling_24h_hours_fill_gaps_and_use_live_events_for_the_current_hour() {
        let connection = seeded();
        let now = Local
            .with_ymd_and_hms(2026, 12, 6, 14, 37, 0)
            .single()
            .expect("now");
        let current = hour_start(now);
        let two_hours_ago = current - ChronoDuration::hours(2);
        archive_hour(&connection, two_hours_ago, 1234);
        insert(
            &connection,
            "omp",
            "now",
            "m",
            60,
            0,
            40,
            Some(1.0),
            now.timestamp_millis(),
        );
        set_watermark(&connection, current.timestamp_millis());
        let hours = reader(connection).hourly_24h(&now).expect("hours");
        assert_eq!(hours.len(), 24);
        assert_eq!(hours[23].hour, 14);
        assert_eq!(hours[23].tokens, 100);
        assert_eq!(hours[21].tokens, 1234);
        assert_eq!(hours[22].tokens, 0);
    }

    #[test]
    fn load_without_hourly_table_keeps_totals() {
        let connection = seeded_events_only();
        let at = Local::now().timestamp_millis();
        insert(&connection, "omp", "1", "m", 10, 0, 1, Some(0.5), at);
        let stats = reader(connection).load(None).expect("load");
        assert!(stats.error.is_none());
        assert_eq!(stats.all_total.tokens, 11);
        assert_eq!(stats.hourly_24h.len(), 24);
        assert_eq!(
            stats.hourly_24h.iter().map(|hour| hour.tokens).sum::<u64>(),
            11
        );
    }

    #[test]
    fn unarchived_closed_hour_uses_raw_events() {
        let connection = seeded();
        let now = Local
            .with_ymd_and_hms(2026, 12, 6, 14, 37, 0)
            .single()
            .expect("now");
        let current = hour_start(now);
        let two_hours_ago = current - ChronoDuration::hours(2);
        let one_hour_ago = current - ChronoDuration::hours(1);
        archive_hour(&connection, two_hours_ago, 1234);
        insert(
            &connection,
            "omp",
            "closed",
            "m",
            70,
            0,
            30,
            Some(1.0),
            (one_hour_ago + ChronoDuration::minutes(15)).timestamp_millis(),
        );
        set_watermark(&connection, one_hour_ago.timestamp_millis());
        let hours = reader(connection).hourly_24h(&now).expect("hours");
        assert_eq!(hours[21].tokens, 1234);
        assert_eq!(hours[22].tokens, 100);
        assert_eq!(hours[23].tokens, 0);
    }

    #[test]
    fn elapsed_hour_buckets_follow_timestamps() {
        let connection = seeded();
        let now = Local
            .with_ymd_and_hms(2026, 12, 6, 14, 37, 0)
            .single()
            .expect("now");
        let current = hour_start(now);
        let origin = current - ChronoDuration::hours(23);
        insert(
            &connection,
            "omp",
            "h0",
            "m",
            40,
            0,
            0,
            Some(0.0),
            origin.timestamp_millis() + 1_000,
        );
        insert(
            &connection,
            "omp",
            "h1",
            "m",
            60,
            0,
            0,
            Some(0.0),
            origin.timestamp_millis() + 3_600_000 + 1_000,
        );
        let hours = reader(connection).hourly_24h(&now).expect("hours");
        assert_eq!(hours[0].tokens, 40);
        assert_eq!(hours[1].tokens, 60);
    }

    #[test]
    fn repeated_local_hours_ignore_archive_totals() {
        let connection = seeded();
        let now = Local
            .with_ymd_and_hms(2026, 12, 6, 14, 37, 0)
            .single()
            .expect("now");
        let current = hour_start(now);
        let mut slots: Vec<_> = (0..24i64)
            .map(|back| current - ChronoDuration::hours(23 - back))
            .collect();
        slots[5] = slots[4] + ChronoDuration::minutes(1);
        archive_hour(&connection, slots[4], 5000);
        set_watermark(&connection, current.timestamp_millis());
        let hours = reader(connection)
            .hourly_for_slots(&slots, &now)
            .expect("hours");
        assert_eq!(hours[4].tokens, 0);
        assert_eq!(hours[5].tokens, 0);
    }

    #[test]
    fn repeated_local_hours_are_detected_from_clock_keys() {
        let first = Local
            .with_ymd_and_hms(2026, 12, 6, 1, 0, 0)
            .single()
            .expect("first");
        let same_hour = first + ChronoDuration::minutes(30);
        let later = first + ChronoDuration::hours(2);
        assert!(repeated_local_hours(&[first, same_hour]));
        assert!(!repeated_local_hours(&[first, later]));
    }

    #[test]
    fn archive_lookup_uses_the_day_range_across_midnight() {
        let connection = seeded();
        let now = Local
            .with_ymd_and_hms(2026, 12, 6, 0, 37, 0)
            .single()
            .expect("now");
        let current = hour_start(now);
        let yesterday = current - ChronoDuration::hours(1);
        archive_hour(&connection, yesterday, 777);
        set_watermark(&connection, current.timestamp_millis());
        let hours = reader(connection).hourly_24h(&now).expect("hours");
        assert_eq!(hours[22].hour, 23);
        assert_eq!(hours[22].tokens, 777);
        assert_eq!(hours[23].hour, 0);
    }

    #[test]
    fn running_days_are_inclusive_and_empty_db_is_zero() {
        let empty = reader(seeded());
        assert_eq!(empty.running_days(Local::now(), None).expect("days"), 0);

        let connection = seeded();
        let now = Local
            .with_ymd_and_hms(2026, 9, 14, 8, 0, 0)
            .single()
            .expect("now");
        let first = Local
            .with_ymd_and_hms(2026, 9, 11, 23, 59, 0)
            .single()
            .expect("first");
        insert(
            &connection,
            "omp",
            "first",
            "m",
            1,
            0,
            0,
            Some(0.0),
            first.timestamp_millis(),
        );
        assert_eq!(reader(connection).running_days(now, None).expect("days"), 4);
    }

    #[test]
    fn ignored_models_leave_the_model_table_entirely() {
        let connection = seeded();
        insert(
            &connection,
            "omp",
            "1",
            "vendor/paid",
            100,
            0,
            10,
            Some(1.0),
            100,
        );
        insert(
            &connection,
            "opencode",
            "2",
            "opencode/free",
            900,
            0,
            90,
            None,
            100,
        );
        connection
            .execute(
                "INSERT INTO model_alias VALUES ('opencode/free', NULL, 1, 'ignore', NULL)",
                [],
            )
            .expect("alias");
        let models = reader(connection).models(0).expect("models");
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].model, "vendor/paid");
    }

    #[test]
    fn one_model_seen_through_two_clients_is_a_single_row() {
        let connection = seeded();
        insert(
            &connection,
            "opencode",
            "1",
            "opencode-go/deepseek-v4-flash",
            100,
            0,
            10,
            Some(1.0),
            100,
        );
        insert(
            &connection,
            "omp",
            "2",
            "deepseek-v4-flash",
            200,
            0,
            20,
            Some(1.0),
            100,
        );
        connection
            .execute(
                "INSERT INTO model_alias VALUES ('opencode-go/deepseek-v4-flash', 'deepseek/deepseek-v4-flash', 0, 'bare', NULL)",
                [],
            )
            .expect("alias 1");
        connection
            .execute(
                "INSERT INTO model_alias VALUES ('deepseek-v4-flash', 'deepseek/deepseek-v4-flash', 0, 'bare', NULL)",
                [],
            )
            .expect("alias 2");
        let models = reader(connection).models(0).expect("models");
        assert_eq!(
            models.len(),
            1,
            "the same model must not split into two rows"
        );
        assert_eq!(models[0].model, "deepseek/deepseek-v4-flash");
        assert_eq!(models[0].total_tokens(), 330);
    }

    #[test]
    fn models_with_equal_totals_keep_a_stable_order() {
        let connection = seeded();
        insert(&connection, "omp", "1", "b", 100, 0, 0, Some(1.0), 100);
        insert(&connection, "omp", "2", "a", 100, 0, 0, Some(1.0), 100);
        let models = reader(connection).models(0).expect("models");
        let names: Vec<&str> = models.iter().map(|m| m.model.as_str()).collect();
        assert_eq!(names, vec!["a", "b"], "ties break on the model name");
    }

    #[test]
    fn monthly_model_query_can_return_ten() {
        let connection = seeded();
        for index in 0..12 {
            insert(
                &connection,
                "omp",
                &format!("id-{index}"),
                &format!("vendor/model-{index}"),
                100 + index,
                0,
                10,
                Some(1.0),
                100,
            );
        }
        let models = reader(connection)
            .models_with_limit(0, 10)
            .expect("monthly models");
        assert_eq!(models.len(), 10);
        assert_eq!(models[0].model, "vendor/model-11");
    }

    #[test]
    fn events_older_than_rolling_window_are_excluded_from_models() {
        let connection = seeded();
        insert(
            &connection,
            "omp",
            "1",
            "old-model",
            1000,
            0,
            100,
            Some(1.0),
            1000,
        );
        insert(
            &connection,
            "omp",
            "2",
            "recent-model",
            500,
            0,
            50,
            Some(0.5),
            100_000,
        );
        let models = reader(connection).models(50_000).expect("models");
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].model, "recent-model");
    }

    #[test]
    fn the_day_boundary_is_local_midnight_not_utc() {
        let now = Local
            .with_ymd_and_hms(2026, 9, 11, 13, 30, 0)
            .single()
            .expect("valid instant");
        let start = local_midnight(now, Period::Day);
        let start_local = Local.timestamp_millis_opt(start).single().expect("valid");
        assert_eq!(start_local.hour(), 0);
        assert_eq!(start_local.day(), 11);
        assert_eq!(
            start_local.offset().local_minus_utc(),
            now.offset().local_minus_utc()
        );
    }

    #[test]
    fn the_month_and_year_boundaries_land_on_the_first() {
        let now = Local
            .with_ymd_and_hms(2026, 9, 11, 13, 30, 0)
            .single()
            .expect("valid instant");
        let month = Local
            .timestamp_millis_opt(local_midnight(now, Period::Month))
            .single()
            .expect("valid");
        assert_eq!((month.year(), month.month(), month.day()), (2026, 9, 1));
        let year = Local
            .timestamp_millis_opt(local_midnight(now, Period::Year))
            .single()
            .expect("valid");
        assert_eq!((year.year(), year.month(), year.day()), (2026, 1, 1));
    }

    #[test]
    fn the_week_boundary_lands_on_monday() {
        let now = Local
            .with_ymd_and_hms(2026, 4, 3, 15, 0, 0)
            .single()
            .expect("valid instant");
        let start = local_midnight(now, Period::Week);
        let week = Local.timestamp_millis_opt(start).single().expect("valid");
        assert_eq!((week.year(), week.month(), week.day()), (2026, 3, 30));
        assert_eq!(week.hour(), 0);
    }

    #[test]
    fn only_events_inside_the_interval_are_counted() {
        let connection = seeded();
        let now = Local::now();
        let day_start = local_midnight(now, Period::Day);
        insert(
            &connection,
            "omp",
            "inside",
            "m",
            10,
            0,
            1,
            Some(1.0),
            day_start + 1,
        );
        insert(
            &connection,
            "omp",
            "before",
            "m",
            999,
            0,
            99,
            Some(1.0),
            day_start - 1,
        );
        let total = reader(connection).total(Some(day_start)).expect("total");
        assert_eq!(total.tokens, 11, "the pre-midnight event is outside today");
    }

    #[test]
    fn production_db_rolling_24h_excludes_hy3() {
        let db_path = std::path::Path::new("/home/carter003/.local/share/herdr/usage.db");
        if !db_path.exists() {
            return;
        }
        let reader = Reader::open(db_path).expect("open production db");
        let stats = reader.load(None).expect("load stats");
        assert!(!stats.models.is_empty(), "models should not be empty");
        for m in &stats.models {
            assert!(
                !m.model.contains("hy3"),
                "hy3 should not be in 24H models: {}",
                m.model
            );
            assert!(
                !m.model.contains("ox-alpha-free"),
                "ox-alpha-free should not be in 24H models: {}",
                m.model
            );
            println!(
                "24H Model: {:<35} IN(HIT): {:<14} OUT: {:<8} COST: {:?}",
                m.model,
                m.input_display(),
                m.output,
                m.cost
            );
        }
    }
}
