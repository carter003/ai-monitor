use crate::cli::{TuiStartView, split_now_next};
use crate::config::Config;
use crate::db::{Db, TaskFilter};
use crate::git_stats::{GitTodayStats, collect_today_git_stats};
use crate::model::{
    DashboardCounts, Horizon, RoadmapSummary, TaskDetail, TaskRecord, TaskScope, TaskStatus,
    TodayTaskSummary, today_date,
};
use crate::scanner::{is_doc_newer_than_db, scan_repo};
use crate::tui::layout::FrameLayout;
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveView {
    Command,
    All,
    Release,
    Inbox,
    Today,
}

impl ActiveView {
    pub const ALL: [Self; 5] = [
        Self::Command,
        Self::All,
        Self::Release,
        Self::Inbox,
        Self::Today,
    ];

    pub fn from_start(v: TuiStartView) -> Self {
        match v {
            TuiStartView::Command => Self::Command,
            TuiStartView::All => Self::All,
            TuiStartView::Release => Self::Release,
            TuiStartView::Inbox => Self::Inbox,
            TuiStartView::Today => Self::Today,
        }
    }

    pub const fn key_num(self) -> char {
        match self {
            Self::Command => '1',
            Self::All => '2',
            Self::Release => '3',
            Self::Inbox => '4',
            Self::Today => '5',
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Command => "指挥台",
            Self::All => "全部任务",
            Self::Release => "待发/验收",
            Self::Inbox => "Inbox分拣",
            Self::Today => "今日战报",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusPane {
    Roadmap,
    Tasks,
}

#[derive(Clone, Debug)]
pub enum DisplayRow {
    SectionHeader { title: String, count: usize, is_now: bool },
    Task(usize), // index into `visible_tasks`
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputMode {
    Normal,
    Search,
    StatusPicker,
}

pub struct AppState {
    pub cfg: Config,
    pub view: ActiveView,
    pub focus: FocusPane,
    pub input_mode: InputMode,

    pub scope_filter: Option<TaskScope>,
    pub horizon_filter: Option<Horizon>,
    pub roadmap_filter: Option<String>, // Some("RM-ARCH") or Some("__UNASSIGNED__")
    pub search_query: String,

    pub roadmap_collapsed: bool,
    pub detail_collapsed: bool,

    // Cached snapshot
    pub counts: DashboardCounts,
    pub roadmaps: Vec<RoadmapSummary>,
    pub all_tasks: Vec<TaskRecord>,
    pub visible_tasks: Vec<TaskRecord>,
    pub display_rows: Vec<DisplayRow>,
    pub today_tasks: TodayTaskSummary,
    pub today_git: GitTodayStats,
    pub doc_newer_codes: HashSet<String>,
    pub git_touched_codes: Vec<String>,
    pub selected_detail: Option<TaskDetail>,

    // Cursors & scrolls
    pub roadmap_idx: usize,
    pub roadmap_scroll: usize,
    pub task_idx: usize, // index into `visible_tasks`
    pub task_scroll: usize,
    pub today_scroll: usize,

    // Sync bookkeeping
    pub last_data_version: i64,
    pub last_git_refresh: Instant,
    pub flash_message: Option<(String, Instant)>,

    // Hit-test geometry filled during render
    pub last_layout: FrameLayout,
    pub tab_hits: Vec<(u16, u16, ActiveView)>,
}

impl AppState {
    pub fn new(cfg: Config, start_view: TuiStartView, db: &Db) -> Result<Self, String> {
        let mut state = Self {
            cfg,
            view: ActiveView::from_start(start_view),
            focus: FocusPane::Tasks,
            input_mode: InputMode::Normal,
            scope_filter: None,
            horizon_filter: None,
            roadmap_filter: None,
            search_query: String::new(),
            roadmap_collapsed: true, // 指挥台默认把首屏让给本屏队列；z 展开路线图
            detail_collapsed: false,
            counts: DashboardCounts::default(),
            roadmaps: Vec::new(),
            all_tasks: Vec::new(),
            visible_tasks: Vec::new(),
            display_rows: Vec::new(),
            today_tasks: TodayTaskSummary::default(),
            today_git: GitTodayStats::default(),
            doc_newer_codes: HashSet::new(),
            git_touched_codes: Vec::new(),
            selected_detail: None,
            roadmap_idx: 0,
            roadmap_scroll: 0,
            task_idx: 0,
            task_scroll: 0,
            today_scroll: 0,
            last_data_version: -1,
            last_git_refresh: Instant::now() - Duration::from_secs(60),
            flash_message: None,
            last_layout: FrameLayout::default(),
            tab_hits: Vec::new(),
        };
        state.reload_db(db)?;
        state.refresh_git();
        Ok(state)
    }

    pub fn set_flash(&mut self, msg: impl Into<String>) {
        self.flash_message = Some((msg.into(), Instant::now()));
    }

    pub fn active_flash(&self) -> Option<&str> {
        if let Some((ref msg, at)) = self.flash_message
            && at.elapsed() < Duration::from_secs(5)
        {
            return Some(msg.as_str());
        }
        None
    }

    pub fn maybe_poll_updates(&mut self, db: &Db) {
        if let Ok(ver) = db.data_version()
            && ver != self.last_data_version
        {
            let _ = self.reload_db(db);
        }
        if self.last_git_refresh.elapsed() >= Duration::from_secs(15) {
            self.refresh_git();
        }
    }

    pub fn refresh_git(&mut self) {
        let d = today_date();
        self.today_git = collect_today_git_stats(&self.cfg.repo_path, &d);
        self.last_git_refresh = Instant::now();
        self.recompute_link_badges();
    }

    fn recompute_link_badges(&mut self) {
        self.doc_newer_codes.clear();
        let changed_set: HashSet<&str> = self
            .today_git
            .changed_paths
            .iter()
            .map(|s| s.as_str())
            .collect();
        let mut touched = Vec::new();
        for t in &self.all_tasks {
            let Some(ref rel) = t.source_path else {
                continue;
            };
            if !t.status.is_closed() && is_doc_newer_than_db(&self.cfg.repo_path, rel, &t.updated_at) {
                self.doc_newer_codes.insert(t.code.clone());
            }
            if changed_set.contains(rel.as_str()) {
                touched.push(t.code.clone());
            }
        }
        self.git_touched_codes = touched;
    }

    pub fn reload_db(&mut self, db: &Db) -> Result<(), String> {
        let selected_code = self.selected_task().map(|t| t.code.clone());
        let d = today_date();
        self.counts = db.dashboard_counts()?;
        self.roadmaps = db.list_roadmaps(None, None, false)?;
        self.all_tasks = db.list_tasks(&TaskFilter {
            exclude_closed: false,
            ..Default::default()
        })?;
        self.today_tasks = db.today_summary(&d)?;
        self.last_data_version = db.data_version().unwrap_or(self.last_data_version);

        // Clamp roadmap cursor (+1 for virtual "未归属独立任务" row)
        let rm_total = self.roadmap_row_count();
        if rm_total == 0 {
            self.roadmap_idx = 0;
        } else if self.roadmap_idx >= rm_total {
            self.roadmap_idx = rm_total - 1;
        }

        self.rebuild_visible_tasks(selected_code.as_deref());
        self.recompute_link_badges();
        self.reload_selected_detail(db);
        Ok(())
    }

    pub fn roadmap_row_count(&self) -> usize {
        if self.roadmaps.is_empty() && self.counts.unassigned_active == 0 {
            0
        } else {
            self.roadmaps.len() + 1 // last row is "(未归属) 独立短期任务"
        }
    }

    pub fn rebuild_visible_tasks(&mut self, keep_code: Option<&str>) {
        let q = self.search_query.trim().to_ascii_lowercase();
        let matches_filters = |t: &TaskRecord| -> bool {
            if let Some(sc) = self.scope_filter
                && t.scope != sc
            {
                return false;
            }
            if let Some(hz) = self.horizon_filter
                && t.horizon != hz
            {
                return false;
            }
            if let Some(ref rmf) = self.roadmap_filter {
                if rmf == "__UNASSIGNED__" {
                    if t.roadmap_id.is_some() {
                        return false;
                    }
                } else if t.roadmap_code.as_deref().map(|s| s.to_ascii_uppercase())
                    != Some(rmf.to_ascii_uppercase())
                {
                    return false;
                }
            }
            if !q.is_empty() {
                let hay = format!(
                    "{} {} {} {} {} {}",
                    t.code,
                    t.title,
                    t.next_action.as_deref().unwrap_or(""),
                    t.blocker.as_deref().unwrap_or(""),
                    t.domain.as_deref().unwrap_or(""),
                    t.source_path.as_deref().unwrap_or(""),
                )
                .to_ascii_lowercase();
                if !hay.contains(&q) {
                    return false;
                }
            }
            true
        };

        self.visible_tasks.clear();
        self.display_rows.clear();

        match self.view {
            ActiveView::Command => {
                let active: Vec<TaskRecord> = self
                    .all_tasks
                    .iter()
                    .filter(|t| !t.status.is_closed() && matches_filters(t))
                    .cloned()
                    .collect();
                let (now, next) = split_now_next(&active);

                if !now.is_empty() {
                    self.display_rows.push(DisplayRow::SectionHeader {
                        title: "▶ 本屏聚焦 · 进行中/置顶/高优阻塞".into(),
                        count: now.len(),
                        is_now: true,
                    });
                    for t in now {
                        let idx = self.visible_tasks.len();
                        self.visible_tasks.push(t);
                        self.display_rows.push(DisplayRow::Task(idx));
                    }
                }
                if !next.is_empty() {
                    self.display_rows.push(DisplayRow::SectionHeader {
                        title: "⏭ 本屏下一步 · 仅高优P0/P1，不是顶栏待验".into(),
                        count: next.len(),
                        is_now: false,
                    });
                    for t in next {
                        let idx = self.visible_tasks.len();
                        self.visible_tasks.push(t);
                        self.display_rows.push(DisplayRow::Task(idx));
                    }
                }
            }
            ActiveView::All => {
                for t in self
                    .all_tasks
                    .iter()
                    .filter(|t| !t.status.is_closed() && matches_filters(t))
                {
                    let idx = self.visible_tasks.len();
                    self.visible_tasks.push(t.clone());
                    self.display_rows.push(DisplayRow::Task(idx));
                }
            }
            ActiveView::Release => {
                for t in self.all_tasks.iter().filter(|t| {
                    matches!(
                        t.status,
                        TaskStatus::ReadyRelease | TaskStatus::Verifying | TaskStatus::Blocked
                    ) && matches_filters(t)
                }) {
                    let idx = self.visible_tasks.len();
                    self.visible_tasks.push(t.clone());
                    self.display_rows.push(DisplayRow::Task(idx));
                }
            }
            ActiveView::Inbox => {
                for t in self
                    .all_tasks
                    .iter()
                    .filter(|t| t.status == TaskStatus::Inbox && matches_filters(t))
                {
                    let idx = self.visible_tasks.len();
                    self.visible_tasks.push(t.clone());
                    self.display_rows.push(DisplayRow::Task(idx));
                }
            }
            ActiveView::Today => {}
        }

        if self.visible_tasks.is_empty() {
            self.task_idx = 0;
            self.task_scroll = 0;
        } else if let Some(code) = keep_code {
            if let Some(pos) = self.visible_tasks.iter().position(|t| t.code == code) {
                self.task_idx = pos;
            } else {
                self.task_idx = self.task_idx.min(self.visible_tasks.len() - 1);
            }
        } else {
            self.task_idx = self.task_idx.min(self.visible_tasks.len() - 1);
        }
    }

    pub fn reload_selected_detail(&mut self, db: &Db) {
        self.selected_detail = self
            .selected_task()
            .and_then(|t| db.get_task_detail(&t.code).ok());
    }

    pub fn selected_task(&self) -> Option<&TaskRecord> {
        self.visible_tasks.get(self.task_idx)
    }

    pub fn selected_roadmap(&self) -> Option<&RoadmapSummary> {
        self.roadmaps.get(self.roadmap_idx)
    }

    pub fn selected_doc_abs_path(&self) -> Option<PathBuf> {
        let task = self.selected_task()?;
        let rel = task.source_path.as_deref()?;
        Some(self.cfg.repo_path.join(rel))
    }

    pub fn switch_view(&mut self, view: ActiveView, db: &Db) {
        if self.view != view {
            self.view = view;
            self.task_idx = 0;
            self.task_scroll = 0;
            self.today_scroll = 0;
            if view != ActiveView::Command {
                self.focus = FocusPane::Tasks;
            }
            self.rebuild_visible_tasks(None);
            self.reload_selected_detail(db);
        }
    }

    pub fn move_down(&mut self, step: usize, db: &Db) {
        if self.view == ActiveView::Today {
            self.today_scroll = self.today_scroll.saturating_add(step);
            return;
        }
        match self.focus {
            FocusPane::Roadmap if self.view == ActiveView::Command && !self.roadmap_collapsed => {
                let total = self.roadmap_row_count();
                if total > 0 {
                    self.roadmap_idx = (self.roadmap_idx + step).min(total - 1);
                }
            }
            _ => {
                if !self.visible_tasks.is_empty() {
                    self.task_idx = (self.task_idx + step).min(self.visible_tasks.len() - 1);
                    self.reload_selected_detail(db);
                }
            }
        }
    }

    pub fn move_up(&mut self, step: usize, db: &Db) {
        if self.view == ActiveView::Today {
            self.today_scroll = self.today_scroll.saturating_sub(step);
            return;
        }
        match self.focus {
            FocusPane::Roadmap if self.view == ActiveView::Command && !self.roadmap_collapsed => {
                self.roadmap_idx = self.roadmap_idx.saturating_sub(step);
            }
            _ => {
                if !self.visible_tasks.is_empty() {
                    self.task_idx = self.task_idx.saturating_sub(step);
                    self.reload_selected_detail(db);
                }
            }
        }
    }

    pub fn toggle_roadmap_filter_on_selected(&mut self, db: &Db) {
        let target = if self.roadmap_idx < self.roadmaps.len() {
            Some(self.roadmaps[self.roadmap_idx].roadmap.code.clone())
        } else if self.roadmap_row_count() > 0 {
            Some("__UNASSIGNED__".to_owned())
        } else {
            None
        };
        if self.roadmap_filter == target {
            self.roadmap_filter = None;
            self.set_flash("已取消 Roadmap 过滤");
        } else {
            let label = target
                .as_deref()
                .map(|s| if s == "__UNASSIGNED__" { "独立短期任务" } else { s })
                .unwrap_or("");
            self.set_flash(format!("已按 Roadmap 过滤: {label}"));
            self.roadmap_filter = target;
        }
        self.rebuild_visible_tasks(None);
        self.reload_selected_detail(db);
    }

    pub fn cycle_scope(&mut self, db: &Db) {
        self.scope_filter = match self.scope_filter {
            None => Some(TaskScope::Core),
            Some(TaskScope::Core) => Some(TaskScope::Sofi),
            Some(TaskScope::Sofi) => Some(TaskScope::Pml),
            Some(TaskScope::Pml) => None,
        };
        self.rebuild_visible_tasks(None);
        self.reload_selected_detail(db);
    }

    pub fn cycle_horizon(&mut self, db: &Db) {
        self.horizon_filter = match self.horizon_filter {
            None => Some(Horizon::Short),
            Some(Horizon::Short) => Some(Horizon::Mid),
            Some(Horizon::Mid) => Some(Horizon::Long),
            Some(Horizon::Long) => None,
        };
        self.rebuild_visible_tasks(None);
        self.reload_selected_detail(db);
    }

    pub fn quick_set_status(&mut self, status: TaskStatus, db: &Db) {
        let Some(code) = self.selected_task().map(|t| t.code.clone()) else {
            return;
        };
        match db.set_task_status(&code, status, None, None, None) {
            Ok(updated) => {
                self.set_flash(format!(
                    "[{}] {} → {}",
                    updated.code,
                    updated.title,
                    updated.status.label_zh()
                ));
                let _ = self.reload_db(db);
            }
            Err(e) => self.set_flash(format!("更新失败: {e}")),
        }
    }

    pub fn quick_toggle_pin(&mut self, db: &Db) {
        let Some(code) = self.selected_task().map(|t| t.code.clone()) else {
            return;
        };
        match db.toggle_pin(&code) {
            Ok(updated) => {
                self.set_flash(format!(
                    "[{}] {}",
                    updated.code,
                    if updated.pinned { "已置顶短期焦点 ★" } else { "已取消置顶" }
                ));
                let _ = self.reload_db(db);
            }
            Err(e) => self.set_flash(format!("置顶切换失败: {e}")),
        }
    }

    pub fn trigger_scan(&mut self, db: &Db) {
        match scan_repo(db, &self.cfg.repo_path, false) {
            Ok(rep) => {
                self.set_flash(format!(
                    "扫描完成: 共 {} (新增 {} · 归档 {} · 缺失 {})",
                    rep.discovered,
                    rep.added.len(),
                    rep.archived.len(),
                    rep.missing.len()
                ));
                let _ = self.reload_db(db);
            }
            Err(e) => self.set_flash(format!("扫描失败: {e}")),
        }
    }
}
