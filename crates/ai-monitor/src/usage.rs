//! Read-only queries over the herdr token-usage database.
//!
//! One owner for the aggregation SQL (§9.13) and the interval boundaries, so the
//! numbers the TUI shows cannot drift from the collector's accounting rules.
//!
//! The connection is opened read-only and kept for the life of the worker thread;
//! reopening it every frame would re-resolve the path and re-read the schema.
//! A missing file is not an error to panic on: `SQLITE_OPEN_READ_ONLY` returns
//! `Err` and the caller degrades to the "not connected" state.

use crate::model::{HalfHourUsage, ModelUsage, UsageStats, UsageTotal};
use chrono::{Datelike, Duration as ChronoDuration, Local, NaiveDate, TimeZone, Timelike};
use rusqlite::{Connection, OpenFlags};
use std::path::Path;

const HALF_HOUR_MS: i64 = 1_800_000;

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

        let [day_total, week_total, month_total, year_total, all_total] =
            self.totals([day_start, week_start, month_start, year_start])?;
        Ok(UsageStats {
            models: self.models(rolling_24h)?,
            half_hourly_24h: self.half_hourly_24h(&now)?,
            month_models: self.models_with_limit(month_start, 10)?,
            day_total,
            week_total,
            month_total,
            year_total,
            all_total,
            running_days: self.running_days(now, usage_start)?,
            error: None,
        })
    }

    /// The latest 48 real half-hours, including the current partial bucket.
    /// Read raw events because `usage_hourly` cannot recover their half-hour
    /// distribution. The collector's hourly rollup retains these events.
    /// Elapsed-time buckets keep repeated DST clock times distinct and skip
    /// nonexistent local times without inventing or splitting hourly totals.
    fn half_hourly_24h(
        &self,
        now: &chrono::DateTime<Local>,
    ) -> rusqlite::Result<Vec<HalfHourUsage>> {
        let current = half_hour_start(*now);
        let slots: Vec<_> = (0..48i64)
            .map(|index| current - ChronoDuration::minutes((47 - index) * 30))
            .collect();
        self.half_hourly_for_slots(&slots, now.timestamp_millis())
    }

    fn half_hourly_for_slots<Tz: TimeZone>(
        &self,
        slots: &[chrono::DateTime<Tz>],
        now_ms: i64,
    ) -> rusqlite::Result<Vec<HalfHourUsage>> {
        let Some(first) = slots.first() else {
            return Ok(Vec::new());
        };
        let origin_ms = first.timestamp_millis();
        let mut buckets = vec![0u64; slots.len()];
        let mut statement = self.connection.prepare(
            "SELECT occurred_at, input_total, output_total
             FROM usage_event
             WHERE occurred_at >= ?1 AND occurred_at < ?2",
        )?;
        let rows = statement.query_map([origin_ms, now_ms.saturating_add(1)], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        for row in rows {
            let (at, input, output) = row?;
            let index = (at.saturating_sub(origin_ms) / HALF_HOUR_MS) as usize;
            if let Some(bucket) = buckets.get_mut(index) {
                // Count gross input/output exactly once. Reading the fields
                // separately also avoids SQLite promoting their sum to REAL.
                *bucket = bucket
                    .saturating_add(input.max(0) as u64)
                    .saturating_add(output.max(0) as u64);
            }
        }
        Ok(slots
            .iter()
            .zip(buckets)
            .map(|(at, tokens)| HalfHourUsage {
                start_ms: at.timestamp_millis(),
                hour: at.hour() as u8,
                minute: at.minute() as u8,
                tokens,
            })
            .collect())
    }

    /// Share one scan across overlapping calendar periods. Every event counts,
    /// including unpriced events and models omitted from the rankings.
    fn totals(&self, starts: [i64; 4]) -> rusqlite::Result<[UsageTotal; 5]> {
        self.connection.query_row(
            "SELECT
                SUM(input_total + output_total) FILTER (WHERE occurred_at >= ?1),
                SUM(cost_usd) FILTER (WHERE occurred_at >= ?1),
                SUM(input_total + output_total) FILTER (WHERE occurred_at >= ?2),
                SUM(cost_usd) FILTER (WHERE occurred_at >= ?2),
                SUM(input_total + output_total) FILTER (WHERE occurred_at >= ?3),
                SUM(cost_usd) FILTER (WHERE occurred_at >= ?3),
                SUM(input_total + output_total) FILTER (WHERE occurred_at >= ?4),
                SUM(cost_usd) FILTER (WHERE occurred_at >= ?4),
                SUM(input_total + output_total), SUM(cost_usd)
             FROM usage_event",
            starts,
            |row| {
                let total = |column: usize| -> rusqlite::Result<UsageTotal> {
                    Ok(UsageTotal {
                        tokens: row.get::<_, Option<i64>>(column)?.unwrap_or(0).max(0) as u64,
                        cost: row.get::<_, Option<f64>>(column + 1)?.unwrap_or(0.0),
                    })
                };
                Ok([total(0)?, total(2)?, total(4)?, total(6)?, total(8)?])
            },
        )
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

/// Round down by elapsed time instead of re-resolving a local wall clock.
/// `with_minute` can become ambiguous during DST fall-back and would lose
/// which occurrence of that clock time contains the current event.
fn half_hour_start<Tz: TimeZone>(now: chrono::DateTime<Tz>) -> chrono::DateTime<Tz> {
    let elapsed = ChronoDuration::minutes(i64::from(now.minute() % 30))
        + ChronoDuration::seconds(i64::from(now.second()))
        + ChronoDuration::nanoseconds(i64::from(now.nanosecond()));
    now - elapsed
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
        let total = &reader(connection).totals([0; 4]).expect("totals")[4];
        assert_eq!(total.tokens, 33);
        assert_eq!(total.cost, 0.5);
    }

    #[test]
    fn an_empty_table_totals_zero() {
        let total = &reader(seeded()).totals([0; 4]).expect("totals")[4];
        assert_eq!(total.tokens, 0);
        assert_eq!(total.cost, 0.0);
    }

    #[test]
    fn half_hours_use_real_event_times_even_when_the_hour_has_been_archived() {
        let connection = seeded();
        let now = Local
            .with_ymd_and_hms(2026, 12, 6, 14, 37, 0)
            .single()
            .expect("now");
        let current = half_hour_start(now);
        let closed_hour = current - ChronoDuration::minutes(90);
        let middle = closed_hour + ChronoDuration::minutes(30);
        archive_hour(&connection, closed_hour, 9999);
        set_watermark(
            &connection,
            (current - ChronoDuration::minutes(30)).timestamp_millis(),
        );
        connection
            .execute(
                "INSERT INTO model_alias VALUES ('free', NULL, 1, 'ignore', NULL)",
                [],
            )
            .expect("ignored model");
        // Unequal halves of the closed hour must remain 25 and 75, not half
        // of either the raw hour's total or its deliberately wrong archive.
        // Cache hits belong to gross input already; unpriced/ignored events
        // count just like priced events in the overall usage trend.
        insert(
            &connection,
            "omp",
            "before",
            "m",
            20,
            15,
            5,
            Some(1.0),
            middle.timestamp_millis() - 1,
        );
        insert(
            &connection,
            "opencode",
            "boundary",
            "free",
            60,
            20,
            15,
            None,
            middle.timestamp_millis(),
        );
        insert(
            &connection,
            "omp",
            "at-now",
            "m",
            1,
            0,
            0,
            None,
            now.timestamp_millis(),
        );
        insert(
            &connection,
            "omp",
            "future",
            "m",
            999,
            0,
            0,
            None,
            now.timestamp_millis() + 1,
        );

        let halves = reader(connection)
            .half_hourly_24h(&now)
            .expect("half-hours");
        assert_eq!(halves.len(), 48);
        assert_eq!(
            (halves[44].hour, halves[44].minute, halves[44].tokens),
            (13, 0, 25)
        );
        assert_eq!(
            (halves[45].hour, halves[45].minute, halves[45].tokens),
            (13, 30, 75)
        );
        assert_eq!(halves[46].tokens, 0);
        assert_eq!(halves[47].tokens, 1);
        assert_eq!(halves[47].start_ms, current.timestamp_millis());
        assert!(halves[..44].iter().all(|slot| slot.tokens == 0));
        assert!(
            halves
                .windows(2)
                .all(|pair| pair[1].start_ms - pair[0].start_ms == HALF_HOUR_MS)
        );
    }

    #[test]
    fn half_hour_window_boundaries_are_half_open_and_old_events_stay_out() {
        let connection = seeded_events_only();
        let now = Local
            .with_ymd_and_hms(2026, 12, 6, 14, 37, 0)
            .single()
            .expect("now");
        let origin = half_hour_start(now) - ChronoDuration::minutes(47 * 30);
        let origin_ms = origin.timestamp_millis();
        for (id, tokens, at) in [
            ("too-old", 999, origin_ms - 1),
            ("first", 40, origin_ms),
            ("last-in-first", 10, origin_ms + HALF_HOUR_MS - 1),
            ("second", 60, origin_ms + HALF_HOUR_MS),
        ] {
            insert(&connection, "omp", id, "m", tokens, 0, 0, None, at);
        }
        let halves = reader(connection)
            .half_hourly_24h(&now)
            .expect("half-hours");
        assert_eq!(halves[0].start_ms, origin_ms);
        assert_eq!(halves[0].tokens, 50);
        assert_eq!(halves[1].tokens, 60);
        assert_eq!(halves.iter().map(|slot| slot.tokens).sum::<u64>(), 110);
    }

    #[test]
    fn load_without_hourly_table_keeps_totals_and_fills_empty_half_hours() {
        let empty = reader(seeded_events_only()).load(None).expect("empty load");
        assert_eq!(empty.half_hourly_24h.len(), 48);
        assert!(empty.half_hourly_24h.iter().all(|slot| slot.tokens == 0));

        let connection = seeded_events_only();
        let at = Local::now().timestamp_millis();
        insert(&connection, "omp", "1", "m", 10, 0, 1, Some(0.5), at);
        let stats = reader(connection).load(None).expect("load");
        assert!(stats.error.is_none());
        assert_eq!(stats.all_total.tokens, 11);
        assert_eq!(stats.half_hourly_24h.len(), 48);
        assert_eq!(
            stats
                .half_hourly_24h
                .iter()
                .map(|slot| slot.tokens)
                .sum::<u64>(),
            11
        );
    }

    #[test]
    fn half_hours_keep_their_dates_and_values_across_midnight() {
        let connection = seeded_events_only();
        let now = Local
            .with_ymd_and_hms(2026, 12, 6, 0, 37, 0)
            .single()
            .expect("now");
        let current = half_hour_start(now);
        let midnight = current - ChronoDuration::minutes(30);
        insert(
            &connection,
            "omp",
            "yesterday",
            "m",
            77,
            0,
            0,
            None,
            midnight.timestamp_millis() - 1,
        );
        insert(
            &connection,
            "omp",
            "midnight",
            "m",
            23,
            0,
            0,
            None,
            midnight.timestamp_millis(),
        );
        insert(
            &connection,
            "omp",
            "today",
            "m",
            11,
            0,
            0,
            None,
            current.timestamp_millis(),
        );
        let halves = reader(connection)
            .half_hourly_24h(&now)
            .expect("half-hours");
        assert_eq!(
            (halves[45].hour, halves[45].minute, halves[45].tokens),
            (23, 30, 77)
        );
        assert_eq!(
            (halves[46].hour, halves[46].minute, halves[46].tokens),
            (0, 0, 23)
        );
        assert_eq!(
            (halves[47].hour, halves[47].minute, halves[47].tokens),
            (0, 30, 11)
        );
        assert_eq!(
            Local
                .timestamp_millis_opt(halves[45].start_ms)
                .single()
                .unwrap()
                .day(),
            5
        );
        assert_eq!(
            Local
                .timestamp_millis_opt(halves[46].start_ms)
                .single()
                .unwrap()
                .day(),
            6
        );
    }

    #[test]
    fn elapsed_buckets_keep_repeated_dst_clock_times_distinct() {
        // Fixed offsets model the two occurrences without changing the
        // process-wide TZ while Rust tests run concurrently.
        let slots = [
            "2026-10-25T02:00:00+02:00",
            "2026-10-25T02:30:00+02:00",
            "2026-10-25T02:00:00+01:00",
            "2026-10-25T02:30:00+01:00",
            "2026-10-25T03:00:00+01:00",
        ]
        .map(|at| chrono::DateTime::parse_from_rfc3339(at).unwrap());
        let connection = seeded_events_only();
        for (index, (slot, tokens)) in slots.iter().zip([11, 12, 21, 22, 31]).enumerate() {
            insert(
                &connection,
                "omp",
                &index.to_string(),
                "m",
                tokens,
                0,
                0,
                None,
                slot.timestamp_millis() + 15 * 60 * 1000,
            );
        }
        let now_ms = slots.last().unwrap().timestamp_millis() + 20 * 60 * 1000;
        let halves = reader(connection)
            .half_hourly_for_slots(&slots, now_ms)
            .expect("half-hours");
        assert_eq!(
            halves.iter().map(|slot| slot.tokens).collect::<Vec<_>>(),
            [11, 12, 21, 22, 31]
        );
        assert_eq!(
            (halves[0].hour, halves[0].minute),
            (halves[2].hour, halves[2].minute)
        );
        assert_eq!(halves[2].start_ms - halves[0].start_ms, 3_600_000);
        assert!(
            halves
                .windows(2)
                .all(|pair| pair[1].start_ms - pair[0].start_ms == HALF_HOUR_MS)
        );

        for clock in [
            "2026-10-25T02:37:41.123+02:00",
            "2026-10-25T02:37:41.123+01:00",
        ] {
            let now = chrono::DateTime::parse_from_rfc3339(clock).unwrap();
            let start = half_hour_start(now);
            assert_eq!(
                (
                    start.hour(),
                    start.minute(),
                    start.second(),
                    start.nanosecond()
                ),
                (2, 30, 0, 0)
            );
            assert_eq!(start.offset(), now.offset());
            assert_eq!(now.timestamp_millis() - start.timestamp_millis(), 461_123);
        }
    }

    #[test]
    fn elapsed_buckets_skip_nonexistent_dst_clock_times() {
        let slots = [
            "2026-03-29T01:30:00+01:00",
            "2026-03-29T03:00:00+02:00",
            "2026-03-29T03:30:00+02:00",
        ]
        .map(|at| chrono::DateTime::parse_from_rfc3339(at).unwrap());
        let connection = seeded_events_only();
        for (index, slot) in slots.iter().enumerate() {
            insert(
                &connection,
                "omp",
                &index.to_string(),
                "m",
                index as i64 + 1,
                0,
                0,
                None,
                slot.timestamp_millis(),
            );
        }
        let now_ms = slots.last().unwrap().timestamp_millis();
        let halves = reader(connection)
            .half_hourly_for_slots(&slots, now_ms)
            .expect("half-hours");
        assert_eq!(
            halves
                .iter()
                .map(|slot| (slot.hour, slot.minute, slot.tokens))
                .collect::<Vec<_>>(),
            [(1, 30, 1), (3, 0, 2), (3, 30, 3)]
        );
        assert!(
            halves
                .windows(2)
                .all(|pair| pair[1].start_ms - pair[0].start_ms == HALF_HOUR_MS)
        );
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
        let total = &reader(connection).totals([day_start; 4]).expect("totals")[0];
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
