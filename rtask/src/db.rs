use crate::model::{
    DashboardCounts, DepItem, DepRelation, Horizon, RoadmapRecord, RoadmapScope, RoadmapStatus,
    RoadmapSummary, SourceState, TaskDetail, TaskKind, TaskLog, TaskRecord, TaskScope, TaskStatus,
    TodayTaskSummary, now_iso,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::Path;
use std::str::FromStr;

const INIT_SQL: &str = include_str!("../migrations/001_init.sql");

pub struct Db {
    conn: Connection,
}

#[derive(Default, Debug, Clone)]
pub struct TaskFilter {
    pub scope: Option<TaskScope>,
    pub roadmap_code: Option<String>,
    pub unassigned_only: bool,
    pub horizon: Option<Horizon>,
    pub statuses: Vec<TaskStatus>,
    pub exclude_closed: bool,
    pub kind: Option<TaskKind>,
    pub domain: Option<String>,
    pub pinned_only: bool,
    pub query: Option<String>,
}

pub struct NewRoadmap {
    pub code: String,
    pub title: String,
    pub scope: RoadmapScope,
    pub horizon: Horizon,
    pub status: RoadmapStatus,
    pub priority: i64,
    pub target_window: Option<String>,
    pub goal: Option<String>,
    pub sort_order: i64,
}

#[derive(Default)]
pub struct UpdateRoadmap {
    pub title: Option<String>,
    pub scope: Option<RoadmapScope>,
    pub horizon: Option<Horizon>,
    pub status: Option<RoadmapStatus>,
    pub priority: Option<i64>,
    pub target_window: Option<Option<String>>,
    pub goal: Option<Option<String>>,
    pub sort_order: Option<i64>,
}

pub struct NewTask {
    pub code: Option<String>,
    pub title: String,
    pub scope: TaskScope,
    pub affects: String,
    pub roadmap_code: Option<String>,
    pub horizon: Horizon,
    pub kind: TaskKind,
    pub status: TaskStatus,
    pub priority: i64,
    pub domain: Option<String>,
    pub next_action: Option<String>,
    pub blocker: Option<String>,
    pub source_path: Option<String>,
    pub source_state: SourceState,
    pub source_date: Option<String>,
    pub source_mtime: Option<i64>,
    pub due_date: Option<String>,
    pub pinned: bool,
    pub notes: Option<String>,
}

#[derive(Default)]
pub struct UpdateTask {
    pub title: Option<String>,
    pub scope: Option<TaskScope>,
    pub affects: Option<String>,
    pub roadmap: Option<Option<String>>,
    pub horizon: Option<Horizon>,
    pub kind: Option<TaskKind>,
    pub priority: Option<i64>,
    pub domain: Option<Option<String>>,
    pub next_action: Option<Option<String>>,
    pub blocker: Option<Option<String>>,
    pub due_date: Option<Option<String>>,
    pub pinned: Option<bool>,
    pub notes: Option<Option<String>>,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("无法创建数据库目录 {}: {e}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .map_err(|e| format!("无法打开数据库 {}: {e}", path.display()))?;
        conn.execute_batch(INIT_SQL)
            .map_err(|e| format!("初始化数据库结构失败: {e}"))?;
        Ok(Self { conn })
    }

    pub fn data_version(&self) -> Result<i64, String> {
        self.conn
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            .map_err(|e| format!("读取 data_version 失败: {e}"))
    }

    pub fn backup_to(&self, dest: &Path) -> Result<(), String> {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("创建备份目录失败 {}: {e}", parent.display()))?;
        }
        let mut dst = Connection::open(dest)
            .map_err(|e| format!("创建备份目标失败 {}: {e}", dest.display()))?;
        let backup = rusqlite::backup::Backup::new(&self.conn, &mut dst)
            .map_err(|e| format!("初始化热备失败: {e}"))?;
        backup
            .run_to_completion(100, std::time::Duration::from_millis(5), None)
            .map_err(|e| format!("执行热备失败: {e}"))?;
        Ok(())
    }

    // ---------------- Roadmaps ----------------

    pub fn add_roadmap(&self, input: NewRoadmap) -> Result<RoadmapRecord, String> {
        let code = input.code.trim().to_ascii_uppercase();
        if code.is_empty() {
            return Err("Roadmap code 不能为空".into());
        }
        let now = now_iso();
        self.conn
            .execute(
                "INSERT INTO roadmaps
                 (code, title, scope, horizon, status, priority, target_window, goal, sort_order, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                params![
                    code,
                    input.title.trim(),
                    input.scope.as_str(),
                    input.horizon.as_str(),
                    input.status.as_str(),
                    input.priority.clamp(0, 3),
                    input.target_window,
                    input.goal,
                    input.sort_order,
                    now,
                ],
            )
            .map_err(|e| format!("创建 Roadmap 失败: {e}"))?;
        self.get_roadmap(&code)?
            .ok_or_else(|| "创建后读取 Roadmap 失败".into())
    }

    pub fn get_roadmap(&self, key: &str) -> Result<Option<RoadmapRecord>, String> {
        let trimmed = key.trim().trim_start_matches('#');
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, code, title, scope, horizon, status, priority, target_window, goal,
                        sort_order, created_at, updated_at
                 FROM roadmaps
                 WHERE UPPER(code) = UPPER(?1) OR CAST(id AS TEXT) = ?1
                 LIMIT 1",
            )
            .map_err(|e| e.to_string())?;
        stmt.query_row([trimmed], row_to_roadmap)
            .optional()
            .map_err(|e| format!("查询 Roadmap 失败: {e}"))
    }

    pub fn update_roadmap(&self, key: &str, patch: UpdateRoadmap) -> Result<RoadmapRecord, String> {
        let existing = self
            .get_roadmap(key)?
            .ok_or_else(|| format!("未找到 Roadmap: {key}"))?;
        let title = patch.title.unwrap_or(existing.title);
        let scope = patch.scope.unwrap_or(existing.scope);
        let horizon = patch.horizon.unwrap_or(existing.horizon);
        let status = patch.status.unwrap_or(existing.status);
        let priority = patch.priority.unwrap_or(existing.priority).clamp(0, 3);
        let target_window = patch.target_window.unwrap_or(existing.target_window);
        let goal = patch.goal.unwrap_or(existing.goal);
        let sort_order = patch.sort_order.unwrap_or(existing.sort_order);
        let now = now_iso();

        self.conn
            .execute(
                "UPDATE roadmaps
                 SET title = ?1, scope = ?2, horizon = ?3, status = ?4, priority = ?5,
                     target_window = ?6, goal = ?7, sort_order = ?8, updated_at = ?9
                 WHERE id = ?10",
                params![
                    title.trim(),
                    scope.as_str(),
                    horizon.as_str(),
                    status.as_str(),
                    priority,
                    target_window,
                    goal,
                    sort_order,
                    now,
                    existing.id
                ],
            )
            .map_err(|e| format!("更新 Roadmap 失败: {e}"))?;

        self.get_roadmap(&existing.code)?
            .ok_or_else(|| "更新后读取 Roadmap 失败".into())
    }

    pub fn list_roadmaps(
        &self,
        status: Option<RoadmapStatus>,
        scope: Option<RoadmapScope>,
        include_archived: bool,
    ) -> Result<Vec<RoadmapSummary>, String> {
        let mut sql = String::from(
            "SELECT r.id, r.code, r.title, r.scope, r.horizon, r.status, r.priority,
                    r.target_window, r.goal, r.sort_order, r.created_at, r.updated_at,
                    COUNT(CASE WHEN t.status != 'dropped' AND t.kind != 'evergreen' THEN 1 END) AS total_tasks,
                    COUNT(CASE WHEN t.status = 'done' AND t.kind != 'evergreen' THEN 1 END) AS done_tasks,
                    COUNT(CASE WHEN t.status = 'doing' AND t.kind != 'evergreen' THEN 1 END) AS doing_tasks,
                    COUNT(CASE WHEN t.status = 'ready_release' AND t.kind != 'evergreen' THEN 1 END) AS ready_release_tasks,
                    COUNT(CASE WHEN t.status = 'verifying' AND t.kind != 'evergreen' THEN 1 END) AS verifying_tasks,
                    COUNT(CASE WHEN t.status = 'blocked' AND t.kind != 'evergreen' THEN 1 END) AS blocked_tasks,
                    COUNT(CASE WHEN t.status != 'dropped' AND t.kind != 'evergreen' AND t.scope = 'core' THEN 1 END) AS core_tasks,
                    COUNT(CASE WHEN t.status != 'dropped' AND t.kind != 'evergreen' AND t.scope = 'sofi' THEN 1 END) AS sofi_tasks,
                    COUNT(CASE WHEN t.status != 'dropped' AND t.kind != 'evergreen' AND t.scope = 'pml' THEN 1 END) AS pml_tasks
             FROM roadmaps r
             LEFT JOIN tasks t ON t.roadmap_id = r.id
             WHERE 1=1",
        );
        let mut binds: Vec<String> = Vec::new();
        if let Some(st) = status {
            sql.push_str(" AND r.status = ?");
            binds.push(st.as_str().to_owned());
        } else if !include_archived {
            sql.push_str(" AND r.status != 'archived'");
        }
        if let Some(sc) = scope {
            sql.push_str(" AND r.scope = ?");
            binds.push(sc.as_str().to_owned());
        }
        sql.push_str(
            " GROUP BY r.id
              ORDER BY CASE r.status
                         WHEN 'active' THEN 0
                         WHEN 'planned' THEN 1
                         WHEN 'paused' THEN 2
                         WHEN 'done' THEN 3
                         ELSE 4
                       END,
                       r.priority ASC, r.sort_order ASC, r.id ASC",
        );

        let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(binds.iter()), |row| {
                let roadmap = row_to_roadmap(row)?;
                Ok(RoadmapSummary {
                    roadmap,
                    total_tasks: row.get::<_, i64>(12)? as usize,
                    done_tasks: row.get::<_, i64>(13)? as usize,
                    doing_tasks: row.get::<_, i64>(14)? as usize,
                    ready_release_tasks: row.get::<_, i64>(15)? as usize,
                    verifying_tasks: row.get::<_, i64>(16)? as usize,
                    blocked_tasks: row.get::<_, i64>(17)? as usize,
                    core_tasks: row.get::<_, i64>(18)? as usize,
                    sofi_tasks: row.get::<_, i64>(19)? as usize,
                    pml_tasks: row.get::<_, i64>(20)? as usize,
                })
            })
            .map_err(|e| format!("列出 Roadmap 失败: {e}"))?;

        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    // ---------------- Tasks ----------------

    pub fn next_task_code(&self, scope: TaskScope) -> Result<String, String> {
        let prefix = format!("{}-", scope.code_prefix());
        let like = format!("{prefix}%");
        let mut stmt = self
            .conn
            .prepare("SELECT code FROM tasks WHERE code LIKE ?1")
            .map_err(|e| e.to_string())?;
        let codes = stmt
            .query_map([like], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;

        let mut max_num: u32 = 0;
        for c in codes.flatten() {
            if let Some(rest) = c.strip_prefix(&prefix)
                && let Ok(n) = rest.parse::<u32>()
            {
                max_num = max_num.max(n);
            }
        }
        Ok(format!("{prefix}{:03}", max_num + 1))
    }

    pub fn add_task(&self, input: NewTask) -> Result<TaskRecord, String> {
        let roadmap_id = match input.roadmap_code.as_deref() {
            Some(code) if !code.trim().is_empty() => {
                let rm = self
                    .get_roadmap(code)?
                    .ok_or_else(|| format!("Roadmap 不存在: {code}"))?;
                Some(rm.id)
            }
            _ => None,
        };

        let code = match input.code {
            Some(c) if !c.trim().is_empty() => c.trim().to_ascii_uppercase(),
            _ => self.next_task_code(input.scope)?,
        };
        let now = now_iso();
        let completed_at = if input.status == TaskStatus::Done {
            Some(now.clone())
        } else {
            None
        };

        self.conn
            .execute(
                "INSERT INTO tasks
                 (code, title, scope, affects, roadmap_id, horizon, kind, status, priority, domain,
                  next_action, blocker, source_path, source_state, source_date, source_mtime,
                  due_date, pinned, notes, created_at, updated_at, completed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10,
                         ?11, ?12, ?13, ?14, ?15, ?16,
                         ?17, ?18, ?19, ?20, ?20, ?21)",
                params![
                    code,
                    input.title.trim(),
                    input.scope.as_str(),
                    input.affects.trim(),
                    roadmap_id,
                    input.horizon.as_str(),
                    input.kind.as_str(),
                    input.status.as_str(),
                    input.priority.clamp(0, 3),
                    input.domain,
                    input.next_action,
                    input.blocker,
                    input.source_path,
                    input.source_state.as_str(),
                    input.source_date,
                    input.source_mtime,
                    input.due_date,
                    i64::from(input.pinned),
                    input.notes,
                    now,
                    completed_at,
                ],
            )
            .map_err(|e| format!("创建任务失败 ({code}): {e}"))?;

        let task = self
            .get_task(&code)?
            .ok_or_else(|| "创建任务后读取失败".to_owned())?;
        let (log_kind, log_msg) =
            if input.source_state == SourceState::Linked && input.status == TaskStatus::Inbox {
                ("sync", format!("扫描入库 [{}]", task.status.label_zh()))
            } else {
                ("status", format!("创建任务 [{}]", task.status.label_zh()))
            };
        self.insert_log(task.id, log_kind, &log_msg)?;
        Ok(task)
    }

    pub fn get_task(&self, key: &str) -> Result<Option<TaskRecord>, String> {
        let trimmed = key.trim().trim_start_matches('#');
        let sql = format!(
            "{TASK_SELECT_SQL}
             WHERE UPPER(t.code) = UPPER(?1) OR CAST(t.id AS TEXT) = ?1
             LIMIT 1"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
        stmt.query_row([trimmed], row_to_task)
            .optional()
            .map_err(|e| format!("查询任务失败: {e}"))
    }

    pub fn get_task_by_source_path(&self, source_path: &str) -> Result<Option<TaskRecord>, String> {
        let sql = format!("{TASK_SELECT_SQL} WHERE t.source_path = ?1 LIMIT 1");
        let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
        stmt.query_row([source_path], row_to_task)
            .optional()
            .map_err(|e| format!("按路径查询任务失败: {e}"))
    }

    pub fn list_tasks(&self, filter: &TaskFilter) -> Result<Vec<TaskRecord>, String> {
        let mut sql = String::from(TASK_SELECT_SQL);
        sql.push_str(" WHERE 1=1");
        let mut binds: Vec<String> = Vec::new();

        if let Some(scope) = filter.scope {
            sql.push_str(" AND t.scope = ?");
            binds.push(scope.as_str().to_owned());
        }
        if filter.unassigned_only {
            sql.push_str(" AND t.roadmap_id IS NULL");
        } else if let Some(ref rm_code) = filter.roadmap_code {
            sql.push_str(" AND UPPER(r.code) = UPPER(?)");
            binds.push(rm_code.trim().to_owned());
        }
        if let Some(horizon) = filter.horizon {
            sql.push_str(" AND t.horizon = ?");
            binds.push(horizon.as_str().to_owned());
        }
        if !filter.statuses.is_empty() {
            let placeholders = vec!["?"; filter.statuses.len()].join(",");
            sql.push_str(&format!(" AND t.status IN ({placeholders})"));
            for st in &filter.statuses {
                binds.push(st.as_str().to_owned());
            }
        } else if filter.exclude_closed {
            sql.push_str(" AND t.status NOT IN ('done', 'dropped')");
        }
        if let Some(kind) = filter.kind {
            sql.push_str(" AND t.kind = ?");
            binds.push(kind.as_str().to_owned());
        }
        if let Some(ref domain) = filter.domain {
            sql.push_str(" AND LOWER(COALESCE(t.domain, '')) = LOWER(?)");
            binds.push(domain.trim().to_owned());
        }
        if filter.pinned_only {
            sql.push_str(" AND t.pinned = 1");
        }
        if let Some(ref q) = filter.query {
            let pat = format!("%{}%", q.trim());
            sql.push_str(
                " AND (t.code LIKE ? OR t.title LIKE ? OR COALESCE(t.next_action, '') LIKE ?
                       OR COALESCE(t.blocker, '') LIKE ? OR COALESCE(t.domain, '') LIKE ?
                       OR COALESCE(t.source_path, '') LIKE ? OR COALESCE(t.notes, '') LIKE ?)",
            );
            for _ in 0..7 {
                binds.push(pat.clone());
            }
        }

        sql.push_str(
            " ORDER BY t.pinned DESC,
                       CASE t.status
                         WHEN 'doing' THEN 0
                         WHEN 'blocked' THEN 1
                         WHEN 'ready_release' THEN 2
                         WHEN 'verifying' THEN 3
                         WHEN 'planned' THEN 4
                         WHEN 'inbox' THEN 5
                         WHEN 'done' THEN 6
                         ELSE 7
                       END,
                       t.priority ASC,
                       COALESCE(t.source_date, '') DESC,
                       t.updated_at DESC,
                       t.id DESC",
        );

        let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(binds.iter()), row_to_task)
            .map_err(|e| format!("查询任务列表失败: {e}"))?;

        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn update_task(&self, key: &str, patch: UpdateTask) -> Result<TaskRecord, String> {
        let existing = self
            .get_task(key)?
            .ok_or_else(|| format!("未找到任务: {key}"))?;

        let mut roadmap_changed: Option<String> = None;
        let roadmap_id = match patch.roadmap {
            None => existing.roadmap_id,
            Some(None) => {
                if existing.roadmap_id.is_some() {
                    roadmap_changed = Some("移出 Roadmap".into());
                }
                None
            }
            Some(Some(ref code)) => {
                let rm = self
                    .get_roadmap(code)?
                    .ok_or_else(|| format!("Roadmap 不存在: {code}"))?;
                if existing.roadmap_id != Some(rm.id) {
                    roadmap_changed = Some(format!("归入 Roadmap {}", rm.code));
                }
                Some(rm.id)
            }
        };

        let title = patch.title.unwrap_or(existing.title);
        let scope = patch.scope.unwrap_or(existing.scope);
        let affects = patch.affects.unwrap_or(existing.affects);
        let horizon = patch.horizon.unwrap_or(existing.horizon);
        let kind = patch.kind.unwrap_or(existing.kind);
        let priority = patch.priority.unwrap_or(existing.priority).clamp(0, 3);
        let domain = patch.domain.unwrap_or(existing.domain);
        let next_action = patch.next_action.unwrap_or(existing.next_action);
        let blocker = patch.blocker.unwrap_or(existing.blocker);
        let due_date = patch.due_date.unwrap_or(existing.due_date);
        let pinned = patch.pinned.unwrap_or(existing.pinned);
        let notes = patch.notes.unwrap_or(existing.notes);
        let now = now_iso();

        self.conn
            .execute(
                "UPDATE tasks
                 SET title = ?1, scope = ?2, affects = ?3, roadmap_id = ?4, horizon = ?5,
                     kind = ?6, priority = ?7, domain = ?8, next_action = ?9, blocker = ?10,
                     due_date = ?11, pinned = ?12, notes = ?13, updated_at = ?14
                 WHERE id = ?15",
                params![
                    title.trim(),
                    scope.as_str(),
                    affects.trim(),
                    roadmap_id,
                    horizon.as_str(),
                    kind.as_str(),
                    priority,
                    domain,
                    next_action,
                    blocker,
                    due_date,
                    i64::from(pinned),
                    notes,
                    now,
                    existing.id,
                ],
            )
            .map_err(|e| format!("更新任务失败: {e}"))?;

        if let Some(msg) = roadmap_changed {
            self.insert_log(existing.id, "roadmap", &msg)?;
        }

        self.get_task(&existing.code)?
            .ok_or_else(|| "更新任务后读取失败".into())
    }

    pub fn set_task_status(
        &self,
        key: &str,
        new_status: TaskStatus,
        next_action: Option<String>,
        blocker: Option<String>,
        note: Option<String>,
    ) -> Result<TaskRecord, String> {
        let existing = self
            .get_task(key)?
            .ok_or_else(|| format!("未找到任务: {key}"))?;
        let now = now_iso();
        let completed_at = match new_status {
            TaskStatus::Done => Some(now.clone()),
            _ => None,
        };
        let final_next = next_action.or(existing.next_action.clone());
        let final_blocker = match new_status {
            TaskStatus::Blocked => blocker.or(existing.blocker.clone()),
            TaskStatus::Done | TaskStatus::Dropped => None,
            _ => blocker.or(existing.blocker.clone()),
        };

        self.conn
            .execute(
                "UPDATE tasks
                 SET status = ?1, next_action = ?2, blocker = ?3, updated_at = ?4, completed_at = ?5
                 WHERE id = ?6",
                params![
                    new_status.as_str(),
                    final_next,
                    final_blocker,
                    now,
                    completed_at,
                    existing.id
                ],
            )
            .map_err(|e| format!("更新任务状态失败: {e}"))?;

        let mut summary = format!(
            "{} → {}",
            existing.status.label_zh(),
            new_status.label_zh()
        );
        if let Some(ref extra) = note
            && !extra.trim().is_empty()
        {
            summary.push_str(" · ");
            summary.push_str(extra.trim());
        }
        self.insert_log(existing.id, "status", &summary)?;

        self.get_task(&existing.code)?
            .ok_or_else(|| "状态更新后读取失败".into())
    }

    pub fn toggle_pin(&self, key: &str) -> Result<TaskRecord, String> {
        let existing = self
            .get_task(key)?
            .ok_or_else(|| format!("未找到任务: {key}"))?;
        self.update_task(
            &existing.code,
            UpdateTask {
                pinned: Some(!existing.pinned),
                ..Default::default()
            },
        )
    }

    pub fn delete_task(&self, key: &str) -> Result<TaskRecord, String> {
        let existing = self
            .get_task(key)?
            .ok_or_else(|| format!("未找到任务: {key}"))?;
        self.conn
            .execute("DELETE FROM tasks WHERE id = ?1", [existing.id])
            .map_err(|e| format!("删除任务失败: {e}"))?;
        Ok(existing)
    }

    pub fn update_source_sync(
        &self,
        task_id: i64,
        source_state: SourceState,
        source_mtime: Option<i64>,
        log_msg: Option<&str>,
    ) -> Result<(), String> {
        let now = now_iso();
        self.conn
            .execute(
                "UPDATE tasks SET source_state = ?1, source_mtime = COALESCE(?2, source_mtime), updated_at = ?3
                 WHERE id = ?4",
                params![source_state.as_str(), source_mtime, now, task_id],
            )
            .map_err(|e| format!("更新同步状态失败: {e}"))?;
        if let Some(msg) = log_msg {
            self.insert_log(task_id, "sync", msg)?;
        }
        Ok(())
    }

    // ---------------- Logs ----------------

    pub fn insert_log(&self, task_id: i64, kind: &str, summary: &str) -> Result<(), String> {
        let now = now_iso();
        self.conn
            .execute(
                "INSERT INTO task_logs (task_id, kind, summary, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![task_id, kind, summary.trim(), now],
            )
            .map_err(|e| format!("写入进展日志失败: {e}"))?;
        Ok(())
    }

    pub fn add_task_log(&self, key: &str, summary: &str) -> Result<TaskRecord, String> {
        let task = self
            .get_task(key)?
            .ok_or_else(|| format!("未找到任务: {key}"))?;
        let now = now_iso();
        self.insert_log(task.id, "note", summary)?;
        self.conn
            .execute(
                "UPDATE tasks SET updated_at = ?1 WHERE id = ?2",
                params![now, task.id],
            )
            .map_err(|e| e.to_string())?;
        self.get_task(&task.code)?
            .ok_or_else(|| "写入日志后读取失败".into())
    }

    pub fn list_logs_for_task(&self, task_id: i64, limit: usize) -> Result<Vec<TaskLog>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT l.id, l.task_id, t.code, t.title, l.kind, l.summary, l.created_at
                 FROM task_logs l
                 JOIN tasks t ON t.id = l.task_id
                 WHERE l.task_id = ?1
                 ORDER BY l.id DESC
                 LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![task_id, limit as i64], row_to_log)
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    // ---------------- Dependencies ----------------

    pub fn add_dep(
        &self,
        task_key: &str,
        upstream_key: &str,
        relation: DepRelation,
    ) -> Result<(TaskRecord, TaskRecord), String> {
        let task = self
            .get_task(task_key)?
            .ok_or_else(|| format!("未找到下游任务: {task_key}"))?;
        let upstream = self
            .get_task(upstream_key)?
            .ok_or_else(|| format!("未找到前置任务: {upstream_key}"))?;
        if task.id == upstream.id {
            return Err("任务不能依赖自身".into());
        }
        if self.would_create_cycle(task.id, upstream.id)? {
            return Err(format!(
                "拒绝添加循环依赖: {} -> {}",
                task.code, upstream.code
            ));
        }

        self.conn
            .execute(
                "INSERT OR REPLACE INTO task_deps (task_id, depends_on_id, relation)
                 VALUES (?1, ?2, ?3)",
                params![task.id, upstream.id, relation.as_str()],
            )
            .map_err(|e| format!("添加依赖失败: {e}"))?;
        self.insert_log(
            task.id,
            "note",
            &format!("关联前置 {} ({})", upstream.code, relation.label_zh()),
        )?;
        Ok((task, upstream))
    }

    pub fn remove_dep(&self, task_key: &str, upstream_key: &str) -> Result<usize, String> {
        let task = self
            .get_task(task_key)?
            .ok_or_else(|| format!("未找到任务: {task_key}"))?;
        let upstream = self
            .get_task(upstream_key)?
            .ok_or_else(|| format!("未找到前置任务: {upstream_key}"))?;
        let changed = self
            .conn
            .execute(
                "DELETE FROM task_deps WHERE task_id = ?1 AND depends_on_id = ?2",
                params![task.id, upstream.id],
            )
            .map_err(|e| format!("移除依赖失败: {e}"))?;
        Ok(changed)
    }

    fn would_create_cycle(&self, task_id: i64, upstream_id: i64) -> Result<bool, String> {
        // Check if `task_id` is already reachable by walking upstream from `upstream_id`.
        let mut visited = HashSet::new();
        let mut queue = VecDeque::new();
        queue.push_back(upstream_id);
        while let Some(curr) = queue.pop_front() {
            if curr == task_id {
                return Ok(true);
            }
            if !visited.insert(curr) {
                continue;
            }
            let mut stmt = self
                .conn
                .prepare("SELECT depends_on_id FROM task_deps WHERE task_id = ?1")
                .map_err(|e| e.to_string())?;
            let nexts = stmt
                .query_map([curr], |row| row.get::<_, i64>(0))
                .map_err(|e| e.to_string())?;
            for n in nexts.flatten() {
                queue.push_back(n);
            }
        }
        Ok(false)
    }

    pub fn get_task_detail(&self, key: &str) -> Result<TaskDetail, String> {
        let task = self
            .get_task(key)?
            .ok_or_else(|| format!("未找到任务: {key}"))?;

        let mut up_stmt = self
            .conn
            .prepare(
                "SELECT t.id, t.code, t.title, t.scope, t.status, d.relation
                 FROM task_deps d
                 JOIN tasks t ON t.id = d.depends_on_id
                 WHERE d.task_id = ?1
                 ORDER BY t.priority ASC, t.code ASC",
            )
            .map_err(|e| e.to_string())?;
        let upstream = up_stmt
            .query_map([task.id], row_to_dep)
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        let mut down_stmt = self
            .conn
            .prepare(
                "SELECT t.id, t.code, t.title, t.scope, t.status, d.relation
                 FROM task_deps d
                 JOIN tasks t ON t.id = d.task_id
                 WHERE d.depends_on_id = ?1
                 ORDER BY t.priority ASC, t.code ASC",
            )
            .map_err(|e| e.to_string())?;
        let downstream = down_stmt
            .query_map([task.id], row_to_dep)
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        let logs = self.list_logs_for_task(task.id, 12)?;
        Ok(TaskDetail {
            task,
            upstream,
            downstream,
            logs,
        })
    }

    // ---------------- Dashboard & Today Pulse ----------------

    pub fn dashboard_counts(&self) -> Result<DashboardCounts, String> {
        self.conn
            .query_row(
                "SELECT
                    COUNT(*) AS total,
                    COUNT(CASE WHEN status NOT IN ('done', 'dropped') AND kind != 'evergreen' THEN 1 END) AS active_total,
                    COUNT(CASE WHEN status NOT IN ('done', 'dropped') AND kind != 'evergreen' AND scope = 'core' THEN 1 END) AS core_active,
                    COUNT(CASE WHEN status NOT IN ('done', 'dropped') AND kind != 'evergreen' AND scope = 'sofi' THEN 1 END) AS sofi_active,
                    COUNT(CASE WHEN status NOT IN ('done', 'dropped') AND kind != 'evergreen' AND scope = 'pml' THEN 1 END) AS pml_active,
                    COUNT(CASE WHEN status = 'doing' AND kind != 'evergreen' THEN 1 END) AS doing,
                    COUNT(CASE WHEN status NOT IN ('done', 'dropped') AND kind != 'evergreen' AND pinned = 1 THEN 1 END) AS pinned,
                    COUNT(CASE WHEN status = 'ready_release' AND kind != 'evergreen' THEN 1 END) AS ready_release,
                    COUNT(CASE WHEN status = 'verifying' AND kind != 'evergreen' THEN 1 END) AS verifying,
                    COUNT(CASE WHEN status = 'blocked' AND kind != 'evergreen' THEN 1 END) AS blocked,
                    COUNT(CASE WHEN status = 'planned' AND kind != 'evergreen' THEN 1 END) AS planned,
                    COUNT(CASE WHEN status = 'inbox' AND kind != 'evergreen' THEN 1 END) AS inbox,
                    COUNT(CASE WHEN status = 'done' THEN 1 END) AS done,
                    COUNT(CASE WHEN status NOT IN ('done', 'dropped') AND kind != 'evergreen' AND roadmap_id IS NULL THEN 1 END) AS unassigned_active
                 FROM tasks",
                [],
                |row| {
                    Ok(DashboardCounts {
                        total: row.get::<_, i64>(0)? as usize,
                        active_total: row.get::<_, i64>(1)? as usize,
                        core_active: row.get::<_, i64>(2)? as usize,
                        sofi_active: row.get::<_, i64>(3)? as usize,
                        pml_active: row.get::<_, i64>(4)? as usize,
                        doing: row.get::<_, i64>(5)? as usize,
                        pinned: row.get::<_, i64>(6)? as usize,
                        ready_release: row.get::<_, i64>(7)? as usize,
                        verifying: row.get::<_, i64>(8)? as usize,
                        blocked: row.get::<_, i64>(9)? as usize,
                        planned: row.get::<_, i64>(10)? as usize,
                        inbox: row.get::<_, i64>(11)? as usize,
                        done: row.get::<_, i64>(12)? as usize,
                        unassigned_active: row.get::<_, i64>(13)? as usize,
                    })
                },
            )
            .map_err(|e| format!("统计看板数据失败: {e}"))
    }

    pub fn today_summary(&self, date: &str) -> Result<TodayTaskSummary, String> {
        let prefix = format!("{date}%");

        let sql_done = format!(
            "{TASK_SELECT_SQL}
             WHERE t.status = 'done' AND t.completed_at LIKE ?1
             ORDER BY t.completed_at DESC"
        );
        let mut done_stmt = self.conn.prepare(&sql_done).map_err(|e| e.to_string())?;
        let completed_tasks = done_stmt
            .query_map([&prefix], row_to_task)
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        let mut log_stmt = self
            .conn
            .prepare(
                "SELECT l.id, l.task_id, t.code, t.title, l.kind, l.summary, l.created_at
                 FROM task_logs l
                 JOIN tasks t ON t.id = l.task_id
                 WHERE l.created_at LIKE ?1 AND l.kind != 'sync'
                 ORDER BY l.id DESC
                 LIMIT 30",
            )
            .map_err(|e| e.to_string())?;
        let progressed_logs = log_stmt
            .query_map([&prefix], row_to_log)
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        let touched_task_count: usize = self
            .conn
            .query_row(
                "SELECT COUNT(DISTINCT task_id)
                 FROM task_logs
                 WHERE created_at LIKE ?1 AND kind != 'sync'",
                [&prefix],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|e| e.to_string())? as usize;

        Ok(TodayTaskSummary {
            date: date.to_owned(),
            completed_tasks,
            progressed_logs,
            touched_task_count,
        })
    }

    pub fn all_tracked_source_tasks(&self) -> Result<Vec<TaskRecord>, String> {
        let sql = format!("{TASK_SELECT_SQL} WHERE t.source_path IS NOT NULL");
        let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], row_to_task)
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        Ok(rows)
    }
}

const TASK_SELECT_SQL: &str = "
SELECT t.id, t.code, t.title, t.scope, t.affects, t.roadmap_id, r.code, r.title,
       t.horizon, t.kind, t.status, t.priority, t.domain, t.next_action, t.blocker,
       t.source_path, t.source_state, t.source_date, t.source_mtime, t.due_date,
       t.pinned, t.notes, t.created_at, t.updated_at, t.completed_at,
       (SELECT COUNT(*) FROM task_deps d WHERE d.task_id = t.id) AS upstream_count,
       (SELECT COUNT(*) FROM task_deps d WHERE d.depends_on_id = t.id) AS downstream_count
FROM tasks t
LEFT JOIN roadmaps r ON r.id = t.roadmap_id
";

fn row_to_roadmap(row: &rusqlite::Row<'_>) -> rusqlite::Result<RoadmapRecord> {
    let scope_s: String = row.get(3)?;
    let horizon_s: String = row.get(4)?;
    let status_s: String = row.get(5)?;
    Ok(RoadmapRecord {
        id: row.get(0)?,
        code: row.get(1)?,
        title: row.get(2)?,
        scope: RoadmapScope::from_str(&scope_s).unwrap_or(RoadmapScope::Core),
        horizon: Horizon::from_str(&horizon_s).unwrap_or(Horizon::Mid),
        status: RoadmapStatus::from_str(&status_s).unwrap_or(RoadmapStatus::Active),
        priority: row.get(6)?,
        target_window: row.get(7)?,
        goal: row.get(8)?,
        sort_order: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

fn row_to_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskRecord> {
    let scope_s: String = row.get(3)?;
    let horizon_s: String = row.get(8)?;
    let kind_s: String = row.get(9)?;
    let status_s: String = row.get(10)?;
    let source_state_s: String = row.get(16)?;
    Ok(TaskRecord {
        id: row.get(0)?,
        code: row.get(1)?,
        title: row.get(2)?,
        scope: TaskScope::from_str(&scope_s).unwrap_or(TaskScope::Core),
        affects: row.get(4)?,
        roadmap_id: row.get(5)?,
        roadmap_code: row.get(6)?,
        roadmap_title: row.get(7)?,
        horizon: Horizon::from_str(&horizon_s).unwrap_or(Horizon::Short),
        kind: TaskKind::from_str(&kind_s).unwrap_or(TaskKind::Feature),
        status: TaskStatus::from_str(&status_s).unwrap_or(TaskStatus::Inbox),
        priority: row.get(11)?,
        domain: row.get(12)?,
        next_action: row.get(13)?,
        blocker: row.get(14)?,
        source_path: row.get(15)?,
        source_state: SourceState::from_str(&source_state_s).unwrap_or(SourceState::Manual),
        source_date: row.get(17)?,
        source_mtime: row.get(18)?,
        due_date: row.get(19)?,
        pinned: row.get::<_, i64>(20)? != 0,
        notes: row.get(21)?,
        created_at: row.get(22)?,
        updated_at: row.get(23)?,
        completed_at: row.get(24)?,
        upstream_count: row.get::<_, i64>(25)? as usize,
        downstream_count: row.get::<_, i64>(26)? as usize,
    })
}

fn row_to_dep(row: &rusqlite::Row<'_>) -> rusqlite::Result<DepItem> {
    let scope_s: String = row.get(3)?;
    let status_s: String = row.get(4)?;
    let rel_s: String = row.get(5)?;
    Ok(DepItem {
        task_id: row.get(0)?,
        code: row.get(1)?,
        title: row.get(2)?,
        scope: TaskScope::from_str(&scope_s).unwrap_or(TaskScope::Core),
        status: TaskStatus::from_str(&status_s).unwrap_or(TaskStatus::Inbox),
        relation: DepRelation::from_str(&rel_s).unwrap_or(DepRelation::Blocks),
    })
}

fn row_to_log(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskLog> {
    Ok(TaskLog {
        id: row.get(0)?,
        task_id: row.get(1)?,
        task_code: row.get(2)?,
        task_title: row.get(3)?,
        kind: row.get(4)?,
        summary: row.get(5)?,
        created_at: row.get(6)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::today_date;
    use tempfile::tempdir;

    fn sample_task(scope: TaskScope, title: &str, roadmap: Option<&str>) -> NewTask {
        NewTask {
            code: None,
            title: title.to_owned(),
            scope,
            affects: String::new(),
            roadmap_code: roadmap.map(str::to_owned),
            horizon: Horizon::Short,
            kind: TaskKind::Feature,
            status: TaskStatus::Planned,
            priority: 1,
            domain: Some("procurement".into()),
            next_action: Some("补验收".into()),
            blocker: None,
            source_path: None,
            source_state: SourceState::Manual,
            source_date: None,
            source_mtime: None,
            due_date: None,
            pinned: false,
            notes: None,
        }
    }

    #[test]
    fn roadmap_progress_and_deps_cycle_guard() {
        let dir = tempdir().unwrap();
        let db = Db::open(&dir.path().join("tasks.db")).unwrap();

        db.add_roadmap(NewRoadmap {
            code: "rm-arch".into(),
            title: "去公司化装配".into(),
            scope: RoadmapScope::Core,
            horizon: Horizon::Long,
            status: RoadmapStatus::Active,
            priority: 0,
            target_window: Some("2027-Q1".into()),
            goal: Some("按业务能力装配".into()),
            sort_order: 10,
        })
        .unwrap();

        let core = db
            .add_task(sample_task(TaskScope::Core, "底座契约重构", Some("RM-ARCH")))
            .unwrap();
        let pml = db
            .add_task(sample_task(TaskScope::Pml, "胖猫来适配", Some("RM-ARCH")))
            .unwrap();
        assert_eq!(core.code, "C-001");
        assert_eq!(pml.code, "P-001");

        db.add_dep(&pml.code, &core.code, DepRelation::Blocks)
            .unwrap();
        // Cycle should be rejected
        assert!(db.add_dep(&core.code, &pml.code, DepRelation::Blocks).is_err());

        db.set_task_status(&core.code, TaskStatus::Done, None, None, Some("已闭环".into()))
            .unwrap();

        let rms = db.list_roadmaps(None, None, false).unwrap();
        assert_eq!(rms.len(), 1);
        assert_eq!(rms[0].total_tasks, 2);
        assert_eq!(rms[0].done_tasks, 1);
        assert_eq!(rms[0].core_tasks, 1);
        assert_eq!(rms[0].pml_tasks, 1);

        let today = db.today_summary(&today_date()).unwrap();
        assert_eq!(today.completed_tasks.len(), 1);
        assert_eq!(today.completed_tasks[0].code, "C-001");

        let detail = db.get_task_detail(&pml.code).unwrap();
        assert_eq!(detail.upstream.len(), 1);
        assert_eq!(detail.upstream[0].code, "C-001");
    }
}
