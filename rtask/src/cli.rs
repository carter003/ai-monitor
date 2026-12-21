use crate::config::Config;
use crate::db::{Db, NewRoadmap, NewTask, TaskFilter, UpdateRoadmap, UpdateTask};
use crate::git_stats::{GitTodayStats, collect_today_git_stats};
use crate::model::{
    DashboardCounts, DepRelation, Horizon, RoadmapScope, RoadmapStatus, RoadmapSummary,
    SourceState, TaskKind, TaskRecord, TaskScope, TaskStatus, TodayTaskSummary, priority_label,
    today_date,
};
use crate::scanner::{detect_drifts, scan_repo};
use clap::{Args, Parser, Subcommand, ValueEnum};
use ratatui::text::Line;
use serde::Serialize;
use std::path::PathBuf;
use std::str::FromStr;

#[derive(Parser, Debug)]
#[command(
    name = "rtask",
    version,
    about = "ERP Roadmap 与任务管理系统 (SQLite + CLI + 1080x1920 竖屏 Zellij TUI)"
)]
pub struct Cli {
    /// 指定 SQLite 数据库路径（默认在 rtask/data/tasks.db，可用 RTASK_DB 覆盖）
    #[arg(long, global = true)]
    pub db: Option<PathBuf>,

    /// 指定 erp-1123 仓库路径（可用 RTASK_REPO 覆盖）
    #[arg(long, global = true)]
    pub repo: Option<PathBuf>,

    /// 以 JSON 格式输出结果（便于脚本与 Agent 消费）
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum TuiStartView {
    Command,
    All,
    Release,
    Inbox,
    Today,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// 启动 1080x1920 竖屏 Zellij TUI（无子命令时默认启动）
    Tui {
        #[arg(long, value_enum, default_value = "command")]
        view: TuiStartView,
    },
    /// 今日战报：今日完成任务、流转进展、erp-1123 Git 提交与代码行统计
    Today {
        /// 指定日期 (YYYY-MM-DD)，默认今天
        #[arg(long)]
        date: Option<String>,
    },
    /// 全局总览：今日统计 + Roadmap 大方向 + 当前进行中与下一步任务
    Overview,
    /// 当前进行中（NOW）与下一步（NEXT）队列
    Focus,
    /// Roadmap 大方向管理
    #[command(subcommand)]
    Roadmap(RoadmapCmd),
    /// 查询任务列表
    List(ListArgs),
    /// 查看单条任务完整详情、依赖上下游与日志
    Show { key: String },
    /// 新建任务
    Add(AddTaskArgs),
    /// 修改任务字段
    Update(UpdateTaskArgs),
    /// 更新任务状态（自动写入流转日志）
    Status {
        key: String,
        #[arg(value_enum)]
        status: TaskStatus,
        #[arg(long)]
        next: Option<String>,
        #[arg(long)]
        blocker: Option<String>,
        #[arg(long)]
        note: Option<String>,
    },
    /// 快捷开始任务（置为 doing）
    Start {
        key: String,
        #[arg(long)]
        next: Option<String>,
    },
    /// 快捷完成任务（置为 done）
    Done {
        key: String,
        #[arg(long)]
        note: Option<String>,
    },
    /// 给任务追加进展日志
    Log { key: String, summary: String },
    /// 删除任务
    Rm {
        key: String,
        #[arg(long)]
        yes: bool,
    },
    /// 任务跨层依赖管理（07 公共底座 <-> pml / sofi 分支）
    #[command(subcommand)]
    Dep(DepCmd),
    /// 单向只读扫描 erp-1123 三个任务目录并增量入库（不修改 Markdown）
    Scan {
        #[arg(long)]
        dry_run: bool,
    },
    /// 检查 erp-1123 文档与数据库的状态漂移（文档有新改动 / 已移入 archive / 文件缺失）
    Drift,
    /// 为任务或 Roadmap 生成结构化上下文（便于直接喂给 Codex / OMP / AGY 开工）
    Context { key: String },
    /// 热备 SQLite 数据库快照
    Backup {
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand, Debug)]
pub enum RoadmapCmd {
    /// 列出所有 Roadmap 大方向及任务进度
    List {
        #[arg(long, value_enum)]
        status: Option<RoadmapStatus>,
        #[arg(long, value_enum)]
        scope: Option<RoadmapScope>,
        #[arg(long)]
        all: bool,
    },
    /// 创建 Roadmap 大方向
    Add {
        code: String,
        title: String,
        #[arg(long, value_enum)]
        scope: RoadmapScope,
        #[arg(long, value_enum)]
        horizon: Horizon,
        #[arg(long, value_enum, default_value = "active")]
        status: RoadmapStatus,
        #[arg(long, default_value_t = 1)]
        priority: i64,
        #[arg(long)]
        window: Option<String>,
        #[arg(long)]
        goal: Option<String>,
        #[arg(long, default_value_t = 100)]
        order: i64,
    },
    /// 查看单个 Roadmap 详情及其支撑任务
    Show { code: String },
    /// 更新 Roadmap 字段
    Update {
        code: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, value_enum)]
        scope: Option<RoadmapScope>,
        #[arg(long, value_enum)]
        horizon: Option<Horizon>,
        #[arg(long, value_enum)]
        status: Option<RoadmapStatus>,
        #[arg(long)]
        priority: Option<i64>,
        #[arg(long)]
        window: Option<String>,
        #[arg(long)]
        goal: Option<String>,
        #[arg(long)]
        order: Option<i64>,
    },
}

#[derive(Args, Debug)]
pub struct ListArgs {
    #[arg(long, value_enum)]
    pub scope: Option<TaskScope>,
    #[arg(long)]
    pub roadmap: Option<String>,
    #[arg(long)]
    pub unassigned: bool,
    #[arg(long, value_enum)]
    pub horizon: Option<Horizon>,
    /// 状态筛选（逗号分隔，如 doing,ready_release,blocked）
    #[arg(long)]
    pub status: Option<String>,
    #[arg(long, value_enum)]
    pub kind: Option<TaskKind>,
    #[arg(long)]
    pub domain: Option<String>,
    #[arg(long)]
    pub pinned: bool,
    /// 包含已完成和已放弃的任务
    #[arg(long)]
    pub all: bool,
    #[arg(short = 'q', long)]
    pub query: Option<String>,
}

#[derive(Args, Debug)]
pub struct AddTaskArgs {
    pub title: String,
    #[arg(long, value_enum)]
    pub scope: TaskScope,
    #[arg(long)]
    pub code: Option<String>,
    #[arg(long, default_value = "")]
    pub affects: String,
    #[arg(long)]
    pub roadmap: Option<String>,
    #[arg(long, value_enum, default_value = "short")]
    pub horizon: Horizon,
    #[arg(long, value_enum, default_value = "feature")]
    pub kind: TaskKind,
    #[arg(long, value_enum, default_value = "planned")]
    pub status: TaskStatus,
    #[arg(long, default_value_t = 2)]
    pub priority: i64,
    #[arg(long)]
    pub domain: Option<String>,
    #[arg(long)]
    pub next: Option<String>,
    #[arg(long)]
    pub blocker: Option<String>,
    #[arg(long)]
    pub path: Option<String>,
    #[arg(long)]
    pub due: Option<String>,
    #[arg(long)]
    pub pin: bool,
    #[arg(long)]
    pub notes: Option<String>,
}

#[derive(Args, Debug)]
pub struct UpdateTaskArgs {
    pub key: String,
    #[arg(long)]
    pub title: Option<String>,
    #[arg(long, value_enum)]
    pub scope: Option<TaskScope>,
    #[arg(long)]
    pub affects: Option<String>,
    /// 传入 "none" 可移出 Roadmap
    #[arg(long)]
    pub roadmap: Option<String>,
    #[arg(long, value_enum)]
    pub horizon: Option<Horizon>,
    #[arg(long, value_enum)]
    pub kind: Option<TaskKind>,
    #[arg(long)]
    pub priority: Option<i64>,
    #[arg(long)]
    pub domain: Option<String>,
    #[arg(long)]
    pub next: Option<String>,
    #[arg(long)]
    pub blocker: Option<String>,
    #[arg(long)]
    pub due: Option<String>,
    #[arg(long)]
    pub pin: bool,
    #[arg(long)]
    pub unpin: bool,
    #[arg(long)]
    pub notes: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum DepCmd {
    /// 添加依赖：task 依赖 upstream
    Add {
        task: String,
        #[arg(long = "on")]
        upstream: String,
        #[arg(long, value_enum, default_value = "blocks")]
        rel: DepRelation,
    },
    /// 移除依赖
    Rm {
        task: String,
        #[arg(long = "on")]
        upstream: String,
    },
    /// 查看任务的上下游依赖关系
    Tree { key: String },
}

#[derive(Serialize)]
struct TodayPayload {
    tasks: TodayTaskSummary,
    git: GitTodayStats,
}

#[derive(Serialize)]
struct FocusPayload {
    now: Vec<TaskRecord>,
    next: Vec<TaskRecord>,
}

#[derive(Serialize)]
struct OverviewPayload {
    counts: DashboardCounts,
    today_tasks: TodayTaskSummary,
    today_git: GitTodayStats,
    roadmaps: Vec<RoadmapSummary>,
    now: Vec<TaskRecord>,
    next: Vec<TaskRecord>,
}

pub fn split_now_next(tasks: &[TaskRecord]) -> (Vec<TaskRecord>, Vec<TaskRecord>) {
    let mut now = Vec::new();
    let mut next_high = Vec::new();
    let mut next_fallback = Vec::new();

    for t in tasks {
        if t.status.is_closed() || t.kind == TaskKind::Evergreen {
            continue;
        }
        if t.status == TaskStatus::Doing
            || t.pinned
            || (t.status == TaskStatus::Blocked && t.priority <= 1)
        {
            now.push(t.clone());
        } else if t.priority <= 1
            && matches!(
                t.status,
                TaskStatus::ReadyRelease | TaskStatus::Verifying | TaskStatus::Planned
            )
        {
            next_high.push(t.clone());
        } else if matches!(
            t.status,
            TaskStatus::ReadyRelease | TaskStatus::Verifying | TaskStatus::Blocked
        ) {
            next_fallback.push(t.clone());
        }
    }

    now.sort_by_key(|t| (!t.pinned, t.status.sort_rank(), t.priority, t.id));
    next_high.sort_by_key(|t| (t.priority, t.status.sort_rank(), t.id));
    next_fallback.sort_by_key(|t| (t.status.sort_rank(), t.priority, t.id));

    // 首页克制展示：已有 P0/P1 高优下一步时仅聚焦高优；若尚未定级，则最多展示前 10 条待发/待验/阻塞
    let next = if !next_high.is_empty() {
        next_high
    } else {
        next_fallback.into_iter().take(10).collect()
    };
    (now, next)
}

pub fn run_cli(cli: Cli, cfg: &Config) -> Result<(), String> {
    let db = Db::open(&cfg.db_path)?;
    let cmd = match cli.command {
        Some(c) => c,
        None => return Ok(()),
    };

    match cmd {
        Commands::Tui { .. } => unreachable!("TUI handled in main"),

        Commands::Today { date } => {
            let d = date.unwrap_or_else(today_date);
            let tasks = db.today_summary(&d)?;
            let git = collect_today_git_stats(&cfg.repo_path, &d);
            if cli.json {
                print_json(&TodayPayload { tasks, git })?;
            } else {
                print_today_human(&tasks, &git);
            }
        }

        Commands::Focus => {
            let active = db.list_tasks(&TaskFilter {
                exclude_closed: true,
                ..Default::default()
            })?;
            let (now, next) = split_now_next(&active);
            if cli.json {
                print_json(&FocusPayload { now, next })?;
            } else {
                println!("=== ▶ 当前聚焦 (NOW: {}) ===", now.len());
                print_task_table(&now);
                println!("\n=== ⏭ 下一步队列 (NEXT: {}) ===", next.len());
                print_task_table(&next);
            }
        }

        Commands::Overview => {
            let d = today_date();
            let counts = db.dashboard_counts()?;
            let today_tasks = db.today_summary(&d)?;
            let today_git = collect_today_git_stats(&cfg.repo_path, &d);
            let roadmaps = db.list_roadmaps(None, None, false)?;
            let active = db.list_tasks(&TaskFilter {
                exclude_closed: true,
                ..Default::default()
            })?;
            let (now, next) = split_now_next(&active);
            if cli.json {
                print_json(&OverviewPayload {
                    counts,
                    today_tasks,
                    today_git,
                    roadmaps,
                    now,
                    next,
                })?;
            } else {
                println!(
                    "ERP 任务总览 · 活跃:{} (core:{} sofi:{} pml:{}) · 进行:{} 焦点:{} 待发:{} 待验:{} 阻塞:{} Inbox:{}",
                    counts.active_total,
                    counts.core_active,
                    counts.sofi_active,
                    counts.pml_active,
                    counts.doing,
                    counts.pinned,
                    counts.ready_release,
                    counts.verifying,
                    counts.blocked,
                    counts.inbox,
                );
                println!();
                print_today_human(&today_tasks, &today_git);
                println!("\n=== ROADMAP 大方向 ({}) ===", roadmaps.len());
                print_roadmap_table(&roadmaps);
                println!("\n=== ▶ 当前聚焦 (NOW: {}) ===", now.len());
                print_task_table(&now);
                println!("\n=== ⏭ 下一步队列 (NEXT: {}) ===", next.len());
                print_task_table(&next.into_iter().take(15).collect::<Vec<_>>());
            }
        }

        Commands::Roadmap(rcmd) => match rcmd {
            RoadmapCmd::List { status, scope, all } => {
                let items = db.list_roadmaps(status, scope, all)?;
                if cli.json {
                    print_json(&items)?;
                } else {
                    print_roadmap_table(&items);
                }
            }
            RoadmapCmd::Add {
                code,
                title,
                scope,
                horizon,
                status,
                priority,
                window,
                goal,
                order,
            } => {
                let created = db.add_roadmap(NewRoadmap {
                    code,
                    title,
                    scope,
                    horizon,
                    status,
                    priority,
                    target_window: window,
                    goal,
                    sort_order: order,
                })?;
                if cli.json {
                    print_json(&created)?;
                } else {
                    println!(
                        "已创建 Roadmap [{}] {} ({} · {})",
                        created.code,
                        created.title,
                        created.scope,
                        created.horizon.label_zh()
                    );
                }
            }
            RoadmapCmd::Show { code } => {
                let all = db.list_roadmaps(None, None, true)?;
                let rm = all
                    .into_iter()
                    .find(|r| {
                        r.roadmap.code.eq_ignore_ascii_case(code.trim())
                            || r.roadmap.id.to_string() == code.trim().trim_start_matches('#')
                    })
                    .ok_or_else(|| format!("未找到 Roadmap: {code}"))?;
                let tasks = db.list_tasks(&TaskFilter {
                    roadmap_code: Some(rm.roadmap.code.clone()),
                    ..Default::default()
                })?;
                if cli.json {
                    #[derive(Serialize)]
                    struct RmDetail {
                        roadmap: RoadmapSummary,
                        tasks: Vec<TaskRecord>,
                    }
                    print_json(&RmDetail { roadmap: rm, tasks })?;
                } else {
                    println!(
                        "[{}] {}  [{} · {} · {} · {}]",
                        rm.roadmap.code,
                        rm.roadmap.title,
                        rm.roadmap.scope.badge().trim(),
                        rm.roadmap.horizon.label_zh(),
                        rm.roadmap.status.label_zh(),
                        priority_label(rm.roadmap.priority),
                    );
                    if let Some(ref w) = rm.roadmap.target_window {
                        println!("目标窗口: {w}");
                    }
                    if let Some(ref g) = rm.roadmap.goal {
                        println!("成功标准: {g}");
                    }
                    println!(
                        "进度: {}/{} (core:{} sofi:{} pml:{} · 进行:{} 待发:{} 待验:{} 阻塞:{})\n",
                        rm.done_tasks,
                        rm.total_tasks,
                        rm.core_tasks,
                        rm.sofi_tasks,
                        rm.pml_tasks,
                        rm.doing_tasks,
                        rm.ready_release_tasks,
                        rm.verifying_tasks,
                        rm.blocked_tasks,
                    );
                    print_task_table(&tasks);
                }
            }
            RoadmapCmd::Update {
                code,
                title,
                scope,
                horizon,
                status,
                priority,
                window,
                goal,
                order,
            } => {
                let updated = db.update_roadmap(
                    &code,
                    UpdateRoadmap {
                        title,
                        scope,
                        horizon,
                        status,
                        priority,
                        target_window: window.map(opt_clearable),
                        goal: goal.map(opt_clearable),
                        sort_order: order,
                    },
                )?;
                if cli.json {
                    print_json(&updated)?;
                } else {
                    println!("已更新 Roadmap [{}] {}", updated.code, updated.title);
                }
            }
        },

        Commands::List(args) => {
            let mut statuses = Vec::new();
            if let Some(ref st_csv) = args.status {
                for part in st_csv.split(',') {
                    let s = part.trim();
                    if !s.is_empty() {
                        statuses.push(<TaskStatus as FromStr>::from_str(s)?);
                    }
                }
            }
            let filter = TaskFilter {
                scope: args.scope,
                roadmap_code: args.roadmap,
                unassigned_only: args.unassigned,
                horizon: args.horizon,
                statuses,
                exclude_closed: !args.all,
                kind: args.kind,
                domain: args.domain,
                pinned_only: args.pinned,
                query: args.query,
            };
            let tasks = db.list_tasks(&filter)?;
            if cli.json {
                print_json(&tasks)?;
            } else {
                print_task_table(&tasks);
                println!("共 {} 条任务", tasks.len());
            }
        }

        Commands::Show { key } => {
            let detail = db.get_task_detail(&key)?;
            if cli.json {
                print_json(&detail)?;
            } else {
                let t = &detail.task;
                println!(
                    "[{}] {}  [{} · {} · {} · {} · {}]{}",
                    t.code,
                    t.title,
                    t.scope.badge().trim(),
                    t.horizon.label_zh(),
                    t.kind.label_zh(),
                    priority_label(t.priority),
                    t.status.label_zh(),
                    if t.pinned { " ★焦点" } else { "" },
                );
                if let Some(ref rm) = t.roadmap_code {
                    println!(
                        "Roadmap : {} ({})",
                        rm,
                        t.roadmap_title.as_deref().unwrap_or("")
                    );
                }
                if !t.affects.is_empty() {
                    println!("影响范围: {}", t.affects);
                }
                if let Some(ref d) = t.domain {
                    println!("业务域  : {d}");
                }
                if let Some(ref next) = t.next_action {
                    println!("下一步  : {next}");
                }
                if let Some(ref blk) = t.blocker {
                    println!("阻塞原因: {blk}");
                }
                if let Some(ref p) = t.source_path {
                    println!("关联文档: {p} ({})", t.source_state.as_str());
                }
                if let Some(ref notes) = t.notes {
                    println!("备注    : {notes}");
                }
                if !detail.upstream.is_empty() {
                    println!("前置依赖:");
                    for dep in &detail.upstream {
                        println!(
                            "  ↑ [{}] {} ({} · {}) {}",
                            dep.status.short_zh(),
                            dep.code,
                            dep.scope.as_str(),
                            dep.relation.label_zh(),
                            dep.title
                        );
                    }
                }
                if !detail.downstream.is_empty() {
                    println!("下游解锁:");
                    for dep in &detail.downstream {
                        println!(
                            "  ↓ [{}] {} ({} · {}) {}",
                            dep.status.short_zh(),
                            dep.code,
                            dep.scope.as_str(),
                            dep.relation.label_zh(),
                            dep.title
                        );
                    }
                }
                if !detail.logs.is_empty() {
                    println!("最近记录:");
                    for l in &detail.logs {
                        println!("  {} [{}] {}", &l.created_at[..16.min(l.created_at.len())], l.kind, l.summary);
                    }
                }
            }
        }

        Commands::Add(args) => {
            let affects = if args.affects.trim().is_empty() {
                match args.scope {
                    TaskScope::Core => "both".into(),
                    TaskScope::Sofi => "sofi".into(),
                    TaskScope::Pml => "pml".into(),
                }
            } else {
                args.affects
            };
            let source_state = if args.path.is_some() {
                SourceState::Linked
            } else {
                SourceState::Manual
            };
            let created = db.add_task(NewTask {
                code: args.code,
                title: args.title,
                scope: args.scope,
                affects,
                roadmap_code: args.roadmap,
                horizon: args.horizon,
                kind: args.kind,
                status: args.status,
                priority: args.priority,
                domain: args.domain,
                next_action: args.next,
                blocker: args.blocker,
                source_path: args.path,
                source_state,
                source_date: Some(today_date()),
                source_mtime: None,
                due_date: args.due,
                pinned: args.pin,
                notes: args.notes,
            })?;
            if cli.json {
                print_json(&created)?;
            } else {
                println!(
                    "已创建任务 [{}] {} ({} · {} · {})",
                    created.code,
                    created.title,
                    created.scope.as_str(),
                    created.horizon.label_zh(),
                    created.status.label_zh()
                );
            }
        }

        Commands::Update(args) => {
            let pinned = if args.pin {
                Some(true)
            } else if args.unpin {
                Some(false)
            } else {
                None
            };
            let updated = db.update_task(
                &args.key,
                UpdateTask {
                    title: args.title,
                    scope: args.scope,
                    affects: args.affects,
                    roadmap: args.roadmap.map(opt_clearable),
                    horizon: args.horizon,
                    kind: args.kind,
                    priority: args.priority,
                    domain: args.domain.map(opt_clearable),
                    next_action: args.next.map(opt_clearable),
                    blocker: args.blocker.map(opt_clearable),
                    due_date: args.due.map(opt_clearable),
                    pinned,
                    notes: args.notes.map(opt_clearable),
                },
            )?;
            if cli.json {
                print_json(&updated)?;
            } else {
                println!("已更新任务 [{}] {}", updated.code, updated.title);
            }
        }

        Commands::Status {
            key,
            status,
            next,
            blocker,
            note,
        } => {
            let updated = db.set_task_status(&key, status, next, blocker, note)?;
            if cli.json {
                print_json(&updated)?;
            } else {
                println!(
                    "[{}] {} → {}",
                    updated.code,
                    updated.title,
                    updated.status.label_zh()
                );
            }
        }

        Commands::Start { key, next } => {
            let updated = db.set_task_status(&key, TaskStatus::Doing, next, None, None)?;
            if cli.json {
                print_json(&updated)?;
            } else {
                println!("[{}] {} → 进行中", updated.code, updated.title);
            }
        }

        Commands::Done { key, note } => {
            let updated = db.set_task_status(&key, TaskStatus::Done, None, None, note)?;
            if cli.json {
                print_json(&updated)?;
            } else {
                println!("✓ [{}] {} → 已完成", updated.code, updated.title);
            }
        }

        Commands::Log { key, summary } => {
            let updated = db.add_task_log(&key, &summary)?;
            if cli.json {
                print_json(&updated)?;
            } else {
                println!("已记录日志 [{}]: {summary}", updated.code);
            }
        }

        Commands::Rm { key, yes } => {
            if !yes {
                return Err("删除任务需要加 --yes 确认（或使用 status dropped 放弃）".into());
            }
            let removed = db.delete_task(&key)?;
            if cli.json {
                print_json(&removed)?;
            } else {
                println!("已删除任务 [{}] {}", removed.code, removed.title);
            }
        }

        Commands::Dep(dcmd) => match dcmd {
            DepCmd::Add {
                task,
                upstream,
                rel,
            } => {
                let (t, u) = db.add_dep(&task, &upstream, rel)?;
                if cli.json {
                    print_json(&serde_json::json!({
                        "task": t.code,
                        "depends_on": u.code,
                        "relation": rel.as_str(),
                    }))?;
                } else {
                    println!("已关联依赖: {} --({})--> {}", t.code, rel.label_zh(), u.code);
                }
            }
            DepCmd::Rm { task, upstream } => {
                let n = db.remove_dep(&task, &upstream)?;
                if cli.json {
                    print_json(&serde_json::json!({ "removed": n }))?;
                } else {
                    println!("已移除 {n} 条依赖");
                }
            }
            DepCmd::Tree { key } => {
                let detail = db.get_task_detail(&key)?;
                if cli.json {
                    print_json(&detail)?;
                } else {
                    println!(
                        "[{}] {} ({} · {})",
                        detail.task.code,
                        detail.task.title,
                        detail.task.scope.as_str(),
                        detail.task.status.label_zh()
                    );
                    println!("↑ 前置依赖 ({}):", detail.upstream.len());
                    for d in &detail.upstream {
                        println!(
                            "  - {} [{}] ({}) {}",
                            d.code,
                            d.status.short_zh(),
                            d.scope.as_str(),
                            d.title
                        );
                    }
                    println!("↓ 下游解锁 ({}):", detail.downstream.len());
                    for d in &detail.downstream {
                        println!(
                            "  - {} [{}] ({}) {}",
                            d.code,
                            d.status.short_zh(),
                            d.scope.as_str(),
                            d.title
                        );
                    }
                }
            }
        },

        Commands::Scan { dry_run } => {
            let report = scan_repo(&db, &cfg.repo_path, dry_run)?;
            if cli.json {
                print_json(&report)?;
            } else {
                println!(
                    "扫描仓库: {} {}",
                    report.repo_path,
                    if report.dry_run { "(dry-run 未写入)" } else { "" }
                );
                println!(
                    "发现单元: {} (core:{} · pml:{} · sofi:{}) | 新增:{} | 归档感知:{} | 缺失:{} | 未变:{}",
                    report.discovered,
                    report.core_discovered,
                    report.pml_discovered,
                    report.sofi_discovered,
                    report.added.len(),
                    report.archived.len(),
                    report.missing.len(),
                    report.unchanged,
                );
                for item in report.added.iter().take(15) {
                    println!("  + {item}");
                }
                if report.added.len() > 15 {
                    println!("  ... 另有 {} 条新增", report.added.len() - 15);
                }
                for item in &report.archived {
                    println!("  [已归档] {item}");
                }
                for item in &report.missing {
                    println!("  [缺失]   {item}");
                }
            }
        }

        Commands::Drift => {
            let items = detect_drifts(&db, &cfg.repo_path)?;
            if cli.json {
                print_json(&items)?;
            } else if items.is_empty() {
                println!("无漂移：所有关联任务文档与数据库状态一致。");
            } else {
                println!("发现 {} 项文档/状态漂移：", items.len());
                for item in &items {
                    println!(
                        "  {} [{}] ({}·{}) {}  → {}",
                        pad_cols(&item.code, 7),
                        item.kind.label_zh(),
                        item.scope.as_str(),
                        item.status.short_zh(),
                        truncate_cols(&item.title, 30),
                        item.source_path,
                    );
                }
            }
        }

        Commands::Context { key } => {
            if let Some(rm) = db.get_roadmap(&key)? {
                let tasks = db.list_tasks(&TaskFilter {
                    roadmap_code: Some(rm.code.clone()),
                    exclude_closed: true,
                    ..Default::default()
                })?;
                if cli.json {
                    print_json(&serde_json::json!({
                        "type": "roadmap",
                        "roadmap": rm,
                        "active_tasks": tasks,
                        "repo_path": cfg.repo_path,
                    }))?;
                } else {
                    println!(
                        "# Roadmap [{}] {} ({} · {} · {})",
                        rm.code,
                        rm.title,
                        rm.scope.as_str(),
                        rm.horizon.label_zh(),
                        priority_label(rm.priority)
                    );
                    if let Some(ref w) = rm.target_window {
                        println!("- 目标窗口: {w}");
                    }
                    if let Some(ref g) = rm.goal {
                        println!("- 成功标准: {g}");
                    }
                    println!("- 仓库路径: {}", cfg.repo_path.display());
                    println!("\n## 关联活跃任务 ({})", tasks.len());
                    for t in &tasks {
                        let next = t.next_action.as_deref().unwrap_or("-");
                        let doc = t.source_path.as_deref().unwrap_or("-");
                        println!(
                            "- [{}] ({} · {} · {}) {} | 下一步: {} | 文档: {}",
                            t.code,
                            t.scope.as_str(),
                            t.status.label_zh(),
                            priority_label(t.priority),
                            t.title,
                            next,
                            doc
                        );
                    }
                }
            } else {
                let detail = db.get_task_detail(&key)?;
                let t = &detail.task;
                if cli.json {
                    print_json(&serde_json::json!({
                        "type": "task",
                        "detail": detail,
                        "repo_path": cfg.repo_path,
                    }))?;
                } else {
                    println!(
                        "# 任务 [{}] {} ({} · {} · {} · {})",
                        t.code,
                        t.title,
                        t.scope.as_str(),
                        t.horizon.label_zh(),
                        priority_label(t.priority),
                        t.status.label_zh()
                    );
                    if let Some(ref rm) = t.roadmap_code {
                        println!(
                            "- 所属 Roadmap: {} ({})",
                            rm,
                            t.roadmap_title.as_deref().unwrap_or("")
                        );
                    }
                    if let Some(ref p) = t.source_path {
                        println!("- 任务文档: {}/{}", cfg.repo_path.display(), p);
                    }
                    if let Some(ref next) = t.next_action {
                        println!("- 当前下一步: {next}");
                    }
                    if let Some(ref blk) = t.blocker {
                        println!("- 当前阻塞: {blk}");
                    }
                    if !detail.upstream.is_empty() {
                        println!("- 前置依赖:");
                        for d in &detail.upstream {
                            println!(
                                "  - ↑ [{}] {} ({} · {}) {}",
                                d.code,
                                d.title,
                                d.scope.as_str(),
                                d.status.label_zh(),
                                d.relation.label_zh()
                            );
                        }
                    }
                    if !detail.downstream.is_empty() {
                        println!("- 解锁下游:");
                        for d in &detail.downstream {
                            println!(
                                "  - ↓ [{}] {} ({} · {})",
                                d.code,
                                d.title,
                                d.scope.as_str(),
                                d.status.label_zh()
                            );
                        }
                    }
                    println!(
                        "\n完成后回填命令示例: `rtask status {} <ready_release|verifying|done> --next \"<下一步>\" --note \"<结论>\"`",
                        t.code
                    );
                }
            }
        }

        Commands::Backup { out } => {
            let dest = out.unwrap_or_else(|| {
                let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
                cfg.db_path
                    .parent()
                    .unwrap_or_else(|| std::path::Path::new("."))
                    .join(format!("tasks-{stamp}.bak"))
            });
            db.backup_to(&dest)?;
            if cli.json {
                print_json(&serde_json::json!({ "backup": dest }))?;
            } else {
                println!("已完成 SQLite 热备: {}", dest.display());
            }
        }
    }

    Ok(())
}

fn opt_clearable(val: String) -> Option<String> {
    let t = val.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("none") || t == "-" {
        None
    } else {
        Some(t.to_owned())
    }
}

fn print_json<T: Serialize>(v: &T) -> Result<(), String> {
    let s = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    println!("{s}");
    Ok(())
}

fn print_today_human(tasks: &TodayTaskSummary, git: &GitTodayStats) {
    println!("=== 今日统计 ({}) ===", tasks.date);
    if let Some(ref err) = git.error {
        println!("Git ({}) : 读取失败 ({err})", git.repo_name);
    } else {
        let net = git.net_lines();
        let net_s = if net >= 0 {
            format!("+{net}")
        } else {
            format!("{net}")
        };
        println!(
            "Git ({} @ {}) : 提交 {} 次 · 改 {} 文件 · +{} / -{} 行 (净 {}) · 未提交 {}",
            git.repo_name,
            git.branch,
            git.commit_count,
            git.files_changed,
            git.lines_added,
            git.lines_deleted,
            net_s,
            git.dirty_files,
        );
        for c in git.commits.iter().take(6) {
            println!(
                "  {} {} (+{}/-{} · {}f) {}",
                c.time,
                c.hash,
                c.added,
                c.deleted,
                c.files,
                truncate_cols(&c.subject, 62)
            );
        }
    }
    println!(
        "任务完成 : {} 项完成 · {} 项有推进",
        tasks.completed_tasks.len(),
        tasks.touched_task_count
    );
    for t in &tasks.completed_tasks {
        println!("  ✓ [{}] ({}) {}", t.code, t.scope.as_str(), t.title);
    }
}

fn print_roadmap_table(items: &[RoadmapSummary]) {
    if items.is_empty() {
        println!("(暂无 Roadmap，可用 `rtask roadmap add RM-ARCH \"标题\" --scope core --horizon long` 创建)");
        return;
    }
    for r in items {
        let bar = progress_bar(r.progress_ratio(), 10);
        println!(
            "{} [{}|{}] {} [{}] {}/{} (core:{} sofi:{} pml:{} 待发:{} 阻:{})",
            pad_cols(&r.roadmap.code, 10),
            r.roadmap.horizon.label_zh(),
            r.roadmap.scope.badge(),
            pad_cols(&truncate_cols(&r.roadmap.title, 28), 28),
            bar,
            r.done_tasks,
            r.total_tasks,
            r.core_tasks,
            r.sofi_tasks,
            r.pml_tasks,
            r.ready_release_tasks,
            r.blocked_tasks,
        );
    }
}

fn print_task_table(tasks: &[TaskRecord]) {
    if tasks.is_empty() {
        println!("(无匹配任务)");
        return;
    }
    println!(
        "{} {} {} {} {} {} 下一步 / 阻塞",
        pad_cols("CODE", 8),
        pad_cols("SCOPE", 5),
        pad_cols("周期", 4),
        pad_cols("状态", 4),
        pad_cols("PRI", 3),
        pad_cols("标题", 32),
    );
    for t in tasks {
        let pin = if t.pinned { "★" } else { " " };
        let code = format!("{pin}{}", t.code);
        let hint = if t.status == TaskStatus::Blocked {
            t.blocker
                .as_deref()
                .map(|b| format!("!{b}"))
                .or_else(|| t.next_action.clone())
                .unwrap_or_default()
        } else {
            t.next_action.clone().unwrap_or_default()
        };
        println!(
            "{} {} {} {} {} {} {}",
            pad_cols(&code, 8),
            pad_cols(t.scope.badge().trim(), 5),
            pad_cols(t.horizon.label_zh(), 4),
            pad_cols(t.status.short_zh(), 4),
            pad_cols(priority_label(t.priority), 3),
            pad_cols(&truncate_cols(&t.title, 32), 32),
            truncate_cols(&hint, 36),
        );
    }
}

pub fn progress_bar(ratio: f64, width: usize) -> String {
    let clamped = ratio.clamp(0.0, 1.0);
    let filled = ((clamped * width as f64).round() as usize).min(width);
    let empty = width.saturating_sub(filled);
    format!("{}{}", "█".repeat(filled), "░".repeat(empty))
}

pub fn cols(text: &str) -> usize {
    Line::raw(text).width()
}

pub fn truncate_cols(text: &str, max_width: usize) -> String {
    if cols(text) <= max_width {
        return text.to_owned();
    }
    if max_width == 0 {
        return String::new();
    }
    let target = max_width.saturating_sub(1);
    let mut out = String::new();
    for ch in text.chars() {
        let prev = out.len();
        out.push(ch);
        if cols(&out) > target {
            out.truncate(prev);
            break;
        }
    }
    out.push('…');
    out
}

/// Split `text` on display columns without dropping characters.
pub fn wrap_cols(text: &str, width: usize) -> Vec<String> {
    if text.is_empty() || width == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0usize;
    for ch in text.chars() {
        let cw = cols(&ch.to_string()).max(1);
        if cw > width {
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
                cur_w = 0;
            }
            lines.push(ch.to_string());
            continue;
        }
        if cur_w + cw > width {
            lines.push(std::mem::take(&mut cur));
            cur_w = 0;
        }
        cur.push(ch);
        cur_w += cw;
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::{cols, wrap_cols};

    #[test]
    fn wrap_cols_preserves_cjk_and_ascii() {
        let text = "待核查 backup:lan list 确认结案";
        let lines = wrap_cols(text, 8);
        assert!(lines.len() > 1);
        assert_eq!(lines.join(""), text);
        for line in &lines {
            assert!(cols(line) <= 8, "{line}");
        }
    }
}

pub fn pad_cols(text: &str, width: usize) -> String {
    let w = cols(text);
    if w >= width {
        text.to_owned()
    } else {
        format!("{text}{}", " ".repeat(width - w))
    }
}
