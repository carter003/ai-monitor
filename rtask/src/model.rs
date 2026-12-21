use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum RoadmapScope {
    Core,
    Sofi,
    Pml,
    Cross,
}

impl RoadmapScope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Sofi => "sofi",
            Self::Pml => "pml",
            Self::Cross => "cross",
        }
    }

    pub const fn badge(self) -> &'static str {
        match self {
            Self::Core => "CORE",
            Self::Sofi => "SOFI",
            Self::Pml => "PML ",
            Self::Cross => "双产",
        }
    }
}

impl fmt::Display for RoadmapScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RoadmapScope {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "core" | "07" | "common" => Ok(Self::Core),
            "sofi" => Ok(Self::Sofi),
            "pml" | "pangmaolai" => Ok(Self::Pml),
            "cross" | "both" => Ok(Self::Cross),
            other => Err(format!("无效 RoadmapScope: {other}")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum TaskScope {
    Core,
    Sofi,
    Pml,
}

impl TaskScope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Sofi => "sofi",
            Self::Pml => "pml",
        }
    }

    pub const fn badge(self) -> &'static str {
        match self {
            Self::Core => "CORE",
            Self::Sofi => "SOFI",
            Self::Pml => "PML ",
        }
    }

    pub const fn code_prefix(self) -> &'static str {
        match self {
            Self::Core => "C",
            Self::Sofi => "S",
            Self::Pml => "P",
        }
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Core => "公共底座(07)",
            Self::Sofi => "首光(sofi)",
            Self::Pml => "胖猫来(pml)",
        }
    }
}

impl fmt::Display for TaskScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TaskScope {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "core" | "07" | "common" => Ok(Self::Core),
            "sofi" => Ok(Self::Sofi),
            "pml" | "pangmaolai" => Ok(Self::Pml),
            other => Err(format!("无效 TaskScope: {other}")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Horizon {
    Short,
    Mid,
    Long,
}

impl Horizon {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Short => "short",
            Self::Mid => "mid",
            Self::Long => "long",
        }
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Short => "短期",
            Self::Mid => "中期",
            Self::Long => "长期",
        }
    }
}

impl fmt::Display for Horizon {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Horizon {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "short" | "s" | "短期" => Ok(Self::Short),
            "mid" | "medium" | "m" | "中期" => Ok(Self::Mid),
            "long" | "l" | "长期" => Ok(Self::Long),
            other => Err(format!("无效 Horizon: {other}")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum RoadmapStatus {
    Active,
    Planned,
    Paused,
    Done,
    Archived,
}

impl RoadmapStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Planned => "planned",
            Self::Paused => "paused",
            Self::Done => "done",
            Self::Archived => "archived",
        }
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Active => "推进中",
            Self::Planned => "规划中",
            Self::Paused => "暂缓",
            Self::Done => "已完成",
            Self::Archived => "已归档",
        }
    }
}

impl fmt::Display for RoadmapStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RoadmapStatus {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "active" => Ok(Self::Active),
            "planned" => Ok(Self::Planned),
            "paused" => Ok(Self::Paused),
            "done" => Ok(Self::Done),
            "archived" => Ok(Self::Archived),
            other => Err(format!("无效 RoadmapStatus: {other}")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Feature,
    Bugfix,
    Refactor,
    Ops,
    Audit,
    Evergreen,
}

impl TaskKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Feature => "feature",
            Self::Bugfix => "bugfix",
            Self::Refactor => "refactor",
            Self::Ops => "ops",
            Self::Audit => "audit",
            Self::Evergreen => "evergreen",
        }
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Feature => "需求",
            Self::Bugfix => "修复",
            Self::Refactor => "重构",
            Self::Ops => "运维",
            Self::Audit => "审计",
            Self::Evergreen => "活页",
        }
    }
}

impl fmt::Display for TaskKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TaskKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "feature" => Ok(Self::Feature),
            "bugfix" | "fix" => Ok(Self::Bugfix),
            "refactor" => Ok(Self::Refactor),
            "ops" | "release" => Ok(Self::Ops),
            "audit" | "report" => Ok(Self::Audit),
            "evergreen" => Ok(Self::Evergreen),
            other => Err(format!("无效 TaskKind: {other}")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Inbox,
    Planned,
    Doing,
    ReadyRelease,
    Verifying,
    Blocked,
    Done,
    Dropped,
}

impl TaskStatus {
    pub const ALL: [Self; 8] = [
        Self::Inbox,
        Self::Planned,
        Self::Doing,
        Self::ReadyRelease,
        Self::Verifying,
        Self::Blocked,
        Self::Done,
        Self::Dropped,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::Planned => "planned",
            Self::Doing => "doing",
            Self::ReadyRelease => "ready_release",
            Self::Verifying => "verifying",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Dropped => "dropped",
        }
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Inbox => "待分拣",
            Self::Planned => "待开工",
            Self::Doing => "进行中",
            Self::ReadyRelease => "待发布",
            Self::Verifying => "待验收",
            Self::Blocked => "已阻塞",
            Self::Done => "已完成",
            Self::Dropped => "已放弃",
        }
    }

    pub const fn short_zh(self) -> &'static str {
        match self {
            Self::Inbox => "分拣",
            Self::Planned => "计划",
            Self::Doing => "进行",
            Self::ReadyRelease => "待发",
            Self::Verifying => "待验",
            Self::Blocked => "阻塞",
            Self::Done => "完成",
            Self::Dropped => "放弃",
        }
    }

    pub const fn is_closed(self) -> bool {
        matches!(self, Self::Done | Self::Dropped)
    }

    pub const fn sort_rank(self) -> u8 {
        match self {
            Self::Doing => 0,
            Self::Blocked => 1,
            Self::ReadyRelease => 2,
            Self::Verifying => 3,
            Self::Planned => 4,
            Self::Inbox => 5,
            Self::Done => 6,
            Self::Dropped => 7,
        }
    }
}

impl fmt::Display for TaskStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TaskStatus {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "inbox" => Ok(Self::Inbox),
            "planned" | "todo" => Ok(Self::Planned),
            "doing" | "in_progress" | "active" => Ok(Self::Doing),
            "ready_release" | "ready-release" | "release" => Ok(Self::ReadyRelease),
            "verifying" | "verify" => Ok(Self::Verifying),
            "blocked" => Ok(Self::Blocked),
            "done" | "completed" => Ok(Self::Done),
            "dropped" | "cancel" | "cancelled" => Ok(Self::Dropped),
            other => Err(format!("无效 TaskStatus: {other}")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceState {
    Linked,
    Archived,
    Missing,
    Manual,
}

impl SourceState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Linked => "linked",
            Self::Archived => "archived",
            Self::Missing => "missing",
            Self::Manual => "manual",
        }
    }
}

impl FromStr for SourceState {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "linked" => Ok(Self::Linked),
            "archived" => Ok(Self::Archived),
            "missing" => Ok(Self::Missing),
            "manual" => Ok(Self::Manual),
            other => Err(format!("无效 SourceState: {other}")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum DepRelation {
    Blocks,
    Supports,
    Related,
}

impl DepRelation {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Blocks => "blocks",
            Self::Supports => "supports",
            Self::Related => "related",
        }
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Blocks => "前置阻塞",
            Self::Supports => "底座支撑",
            Self::Related => "关联",
        }
    }
}

impl fmt::Display for DepRelation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for DepRelation {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "blocks" => Ok(Self::Blocks),
            "supports" => Ok(Self::Supports),
            "related" => Ok(Self::Related),
            other => Err(format!("无效 DepRelation: {other}")),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RoadmapRecord {
    pub id: i64,
    pub code: String,
    pub title: String,
    pub scope: RoadmapScope,
    pub horizon: Horizon,
    pub status: RoadmapStatus,
    pub priority: i64,
    pub target_window: Option<String>,
    pub goal: Option<String>,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RoadmapSummary {
    #[serde(flatten)]
    pub roadmap: RoadmapRecord,
    pub total_tasks: usize,
    pub done_tasks: usize,
    pub doing_tasks: usize,
    pub ready_release_tasks: usize,
    pub verifying_tasks: usize,
    pub blocked_tasks: usize,
    pub core_tasks: usize,
    pub sofi_tasks: usize,
    pub pml_tasks: usize,
}

impl RoadmapSummary {
    pub fn progress_ratio(&self) -> f64 {
        if self.total_tasks == 0 {
            0.0
        } else {
            self.done_tasks as f64 / self.total_tasks as f64
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskRecord {
    pub id: i64,
    pub code: String,
    pub title: String,
    pub scope: TaskScope,
    pub affects: String,
    pub roadmap_id: Option<i64>,
    pub roadmap_code: Option<String>,
    pub roadmap_title: Option<String>,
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
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
    pub upstream_count: usize,
    pub downstream_count: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DepItem {
    pub task_id: i64,
    pub code: String,
    pub title: String,
    pub scope: TaskScope,
    pub status: TaskStatus,
    pub relation: DepRelation,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskLog {
    pub id: i64,
    pub task_id: i64,
    pub task_code: Option<String>,
    pub task_title: Option<String>,
    pub kind: String,
    pub summary: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskDetail {
    pub task: TaskRecord,
    pub upstream: Vec<DepItem>,
    pub downstream: Vec<DepItem>,
    pub logs: Vec<TaskLog>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DashboardCounts {
    pub total: usize,
    pub active_total: usize,
    pub core_active: usize,
    pub sofi_active: usize,
    pub pml_active: usize,
    pub doing: usize,
    pub pinned: usize,
    pub ready_release: usize,
    pub verifying: usize,
    pub blocked: usize,
    pub planned: usize,
    pub inbox: usize,
    pub done: usize,
    pub unassigned_active: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TodayTaskSummary {
    pub date: String,
    pub completed_tasks: Vec<TaskRecord>,
    pub progressed_logs: Vec<TaskLog>,
    pub touched_task_count: usize,
}

pub fn now_iso() -> String {
    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

pub fn today_date() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

pub fn priority_label(p: i64) -> &'static str {
    match p {
        0 => "P0",
        1 => "P1",
        2 => "P2",
        _ => "P3",
    }
}
