use crate::db::{Db, NewTask};
use crate::model::{Horizon, SourceState, TaskKind, TaskScope, TaskStatus};
use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const SCAN_ROOTS: [(&str, TaskScope); 3] = [
    ("docs-okf/07-system-work/tasks", TaskScope::Core),
    ("products/pangmaolai/tasks", TaskScope::Pml),
    ("products/sofi/tasks", TaskScope::Sofi),
];

#[derive(Clone, Debug, Serialize)]
pub struct DiscoveredUnit {
    pub scope: TaskScope,
    pub rel_path: String,
    pub explicit_code: Option<String>,
    pub title: String,
    pub source_date: Option<String>,
    pub source_mtime: Option<i64>,
    pub kind: TaskKind,
    pub horizon: Horizon,
    pub domain: Option<String>,
    pub summary_hint: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ScanReport {
    pub repo_path: String,
    pub dry_run: bool,
    pub discovered: usize,
    pub core_discovered: usize,
    pub pml_discovered: usize,
    pub sofi_discovered: usize,
    pub added: Vec<String>,
    pub archived: Vec<String>,
    pub missing: Vec<String>,
    pub unchanged: usize,
}

pub fn scan_repo(db: &Db, repo_path: &Path, dry_run: bool) -> Result<ScanReport, String> {
    if !repo_path.is_dir() {
        return Err(format!("仓库目录不存在: {}", repo_path.display()));
    }

    let mut units = Vec::new();
    let mut core_discovered = 0;
    let mut pml_discovered = 0;
    let mut sofi_discovered = 0;

    for (rel_root, scope) in SCAN_ROOTS {
        let dir = repo_path.join(rel_root);
        if !dir.is_dir() {
            continue;
        }
        let found = discover_in_dir(repo_path, &dir, scope)?;
        match scope {
            TaskScope::Core => core_discovered += found.len(),
            TaskScope::Pml => pml_discovered += found.len(),
            TaskScope::Sofi => sofi_discovered += found.len(),
        }
        units.extend(found);
    }

    let mut seen_paths = HashSet::new();
    let mut added = Vec::new();
    let mut unchanged = 0;

    for unit in &units {
        seen_paths.insert(unit.rel_path.clone());
        match db.get_task_by_source_path(&unit.rel_path)? {
            Some(existing) => {
                if !dry_run
                    && (existing.source_state != SourceState::Linked
                        || existing.source_mtime != unit.source_mtime)
                {
                    let log = if existing.source_state != SourceState::Linked {
                        Some("源文件重新出现，恢复 linked 状态")
                    } else {
                        None
                    };
                    db.update_source_sync(existing.id, SourceState::Linked, unit.source_mtime, log)?;
                }
                unchanged += 1;
            }
            None => {
                let label = format!("[{}] {} ({})", unit.scope.as_str(), unit.title, unit.rel_path);
                if !dry_run {
                    // Only reuse explicit code (e.g. T427) if not already taken.
                    let explicit = match &unit.explicit_code {
                        Some(code) if db.get_task(code)?.is_none() => Some(code.clone()),
                        _ => None,
                    };
                    db.add_task(NewTask {
                        code: explicit,
                        title: unit.title.clone(),
                        scope: unit.scope,
                        affects: match unit.scope {
                            TaskScope::Core => "both".into(),
                            TaskScope::Sofi => "sofi".into(),
                            TaskScope::Pml => "pml".into(),
                        },
                        roadmap_code: None,
                        horizon: unit.horizon,
                        kind: unit.kind,
                        status: TaskStatus::Inbox,
                        priority: 2,
                        domain: unit.domain.clone(),
                        next_action: unit.summary_hint.clone(),
                        blocker: None,
                        source_path: Some(unit.rel_path.clone()),
                        source_state: SourceState::Linked,
                        source_date: unit.source_date.clone(),
                        source_mtime: unit.source_mtime,
                        due_date: None,
                        pinned: false,
                        notes: None,
                    })?;
                }
                added.push(label);
            }
        }
    }

    // Reconcile previously tracked source tasks that disappeared from active directories.
    let mut archived = Vec::new();
    let mut missing = Vec::new();
    for tracked in db.all_tracked_source_tasks()? {
        let Some(ref src) = tracked.source_path else {
            continue;
        };
        if seen_paths.contains(src) {
            continue;
        }
        let is_archived = exists_in_archive(repo_path, src);
        let target_state = if is_archived {
            SourceState::Archived
        } else {
            SourceState::Missing
        };
        if tracked.source_state != target_state {
            if !dry_run {
                let msg = if is_archived {
                    "源文件已移入 archive/（未自动改写任务状态，可确认后结案）"
                } else {
                    "源文件未在活动目录或 archive/ 中找到"
                };
                db.update_source_sync(tracked.id, target_state, None, Some(msg))?;
            }
            let label = format!("{} {} ({})", tracked.code, tracked.title, src);
            if is_archived {
                archived.push(label);
            } else {
                missing.push(label);
            }
        }
    }

    Ok(ScanReport {
        repo_path: repo_path.display().to_string(),
        dry_run,
        discovered: units.len(),
        core_discovered,
        pml_discovered,
        sofi_discovered,
        added,
        archived,
        missing,
        unchanged,
    })
}

fn discover_in_dir(
    repo_path: &Path,
    dir: &Path,
    scope: TaskScope,
) -> Result<Vec<DiscoveredUnit>, String> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| format!("读取目录失败 {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .collect();
    entries.sort();

    let mut out = Vec::new();
    for entry in entries {
        let Some(name) = entry.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.starts_with('.') || name.eq_ignore_ascii_case("archive") {
            continue;
        }
        if entry.is_file() {
            if !name.ends_with(".md") || name.eq_ignore_ascii_case("README.md") {
                continue;
            }
            out.push(build_unit(repo_path, &entry, name, false, scope));
        } else if entry.is_dir() {
            let target = pick_dir_entry_file(&entry);
            out.push(build_unit(repo_path, &target, name, true, scope));
        }
    }
    Ok(out)
}

fn pick_dir_entry_file(dir: &Path) -> PathBuf {
    let readme = dir.join("README.md");
    if readme.is_file() {
        return readme;
    }
    if let Ok(read) = fs::read_dir(dir) {
        let mut mds: Vec<PathBuf> = read
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "md"))
            .collect();
        mds.sort();
        if let Some(first) = mds.into_iter().next() {
            return first;
        }
    }
    dir.to_path_buf()
}

fn build_unit(
    repo_path: &Path,
    target_path: &Path,
    entry_name: &str,
    is_dir_pack: bool,
    scope: TaskScope,
) -> DiscoveredUnit {
    let rel_path = target_path
        .strip_prefix(repo_path)
        .unwrap_or(target_path)
        .to_string_lossy()
        .replace('\\', "/");

    let stem = entry_name.strip_suffix(".md").unwrap_or(entry_name);
    let explicit_code = extract_explicit_code(stem);
    let mut source_date = extract_date_prefix(stem);

    let source_mtime = fs::metadata(target_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);

    let parsed = if target_path.is_file() {
        fs::read_to_string(target_path)
            .ok()
            .map(|c| parse_markdown_head(&c))
            .unwrap_or_default()
    } else {
        ParsedMdHead::default()
    };

    if source_date.is_none() {
        source_date = parsed.timestamp_date;
    }

    let title = parsed
        .title
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| humanize_stem(stem));

    let kind = infer_kind(scope, stem, &title, &parsed.tags);
    let horizon = if is_dir_pack || matches!(kind, TaskKind::Refactor | TaskKind::Evergreen) {
        Horizon::Long
    } else {
        Horizon::Short
    };
    let domain = infer_domain(stem, &title);

    DiscoveredUnit {
        scope,
        rel_path,
        explicit_code,
        title,
        source_date,
        source_mtime,
        kind,
        horizon,
        domain,
        summary_hint: parsed.summary_hint,
    }
}

#[derive(Default)]
struct ParsedMdHead {
    title: Option<String>,
    timestamp_date: Option<String>,
    tags: Vec<String>,
    summary_hint: Option<String>,
}

fn parse_markdown_head(content: &str) -> ParsedMdHead {
    let mut res = ParsedMdHead::default();
    let lines: Vec<&str> = content.lines().take(60).collect();
    let mut idx = 0;

    // Optional YAML frontmatter
    if lines.first().map(|l| l.trim()) == Some("---") {
        idx = 1;
        while idx < lines.len() {
            let line = lines[idx].trim();
            idx += 1;
            if line == "---" {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim().trim_matches('"').trim_matches('\'').trim();
                if val.is_empty() {
                    continue;
                }
                match key.as_str() {
                    "title" => res.title = Some(val.to_owned()),
                    "description" => {
                        if res.summary_hint.is_none() {
                            res.summary_hint = Some(trim_chars(val, 100));
                        }
                    }
                    "timestamp" | "date" => {
                        if let Some(d) = extract_date_prefix(val) {
                            res.timestamp_date = Some(d);
                        }
                    }
                    "tags" => {
                        let cleaned = val.trim_start_matches('[').trim_end_matches(']');
                        res.tags = cleaned
                            .split(',')
                            .map(|s| s.trim().trim_matches('"').trim_matches('\'').to_ascii_lowercase())
                            .filter(|s| !s.is_empty())
                            .collect();
                    }
                    _ => {}
                }
            }
        }
    }

    // Scan first H1 and immediate status/summary paragraph
    let mut seen_h1 = false;
    for &raw in &lines[idx..] {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(h1) = line.strip_prefix("# ") {
            seen_h1 = true;
            if res.title.is_none() {
                res.title = Some(h1.trim().to_owned());
            }
            continue;
        }
        if line.starts_with("## ") || line.starts_with('|') || line.starts_with("```") {
            break;
        }
        if seen_h1 {
            let cleaned = clean_markdown_inline(line);
            if !cleaned.is_empty() {
                // Prefer explicit status line over frontmatter description
                if cleaned.contains("状态")
                    || cleaned.contains("已实施")
                    || cleaned.contains("未发布")
                    || cleaned.contains("待")
                    || res.summary_hint.is_none()
                {
                    res.summary_hint = Some(trim_chars(&cleaned, 100));
                }
                break;
            }
        }
    }

    res
}

fn clean_markdown_inline(s: &str) -> String {
    let mut out = s.replace("**", "").replace('`', "");
    // Strip simple markdown links `[text](url)` -> `text`
    while let Some(open_b) = out.find('[') {
        let Some(close_b_rel) = out[open_b + 1..].find("](") else {
            break;
        };
        let close_b = open_b + 1 + close_b_rel;
        let Some(close_p_rel) = out[close_b + 2..].find(')') else {
            break;
        };
        let close_p = close_b + 2 + close_p_rel;
        let label = out[open_b + 1..close_b].to_owned();
        out.replace_range(open_b..=close_p, &label);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn trim_chars(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

fn extract_explicit_code(stem: &str) -> Option<String> {
    let bytes = stem.as_bytes();
    if bytes.len() >= 2
        && (bytes[0] == b'T' || bytes[0] == b't')
        && bytes[1..].iter().all(|b| b.is_ascii_digit())
    {
        return Some(stem.to_ascii_uppercase());
    }
    None
}

fn extract_date_prefix(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    if bytes.len() >= 10
        && bytes[0..4].iter().all(|b| b.is_ascii_digit())
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(|b| b.is_ascii_digit())
    {
        return Some(s[0..10].to_owned());
    }
    None
}

fn humanize_stem(stem: &str) -> String {
    let without_date = if extract_date_prefix(stem).is_some() && stem.len() > 11 {
        &stem[11..]
    } else {
        stem
    };
    without_date.replace('-', " ")
}

fn infer_kind(scope: TaskScope, stem: &str, title: &str, tags: &[String]) -> TaskKind {
    let lower_stem = stem.to_ascii_lowercase();
    if scope == TaskScope::Pml
        && lower_stem.starts_with("factory-")
        && extract_date_prefix(stem).is_none()
    {
        return TaskKind::Evergreen;
    }
    if tags.iter().any(|t| t.contains("refactor") || t.contains("architecture"))
        || lower_stem.contains("refactor")
        || title.contains("重构")
    {
        return TaskKind::Refactor;
    }
    if lower_stem.contains("audit")
        || lower_stem.contains("review")
        || lower_stem.contains("findings")
        || title.contains("审计")
        || title.contains("巡检")
    {
        return TaskKind::Audit;
    }
    if lower_stem.contains("fix")
        || lower_stem.contains("bug")
        || lower_stem.contains("remediation")
        || title.contains("修复")
        || title.contains("未抵扣")
    {
        return TaskKind::Bugfix;
    }
    if lower_stem.contains("release")
        || lower_stem.contains("backup")
        || lower_stem.contains("monitor")
        || lower_stem.contains("credential")
        || title.contains("发布")
        || title.contains("备份")
    {
        return TaskKind::Ops;
    }
    TaskKind::Feature
}

fn infer_domain(stem: &str, title: &str) -> Option<String> {
    let text = format!("{} {}", stem.to_ascii_lowercase(), title);
    let rules: [(&[&str], &str); 9] = [
        (&["procurement", "purchase", "supplier", "po-", "采购", "供应"], "procurement"),
        (&["sales", "shipment", "销售", "发货"], "sales"),
        (&["finance", "payment", "invoice", "acceptance", "forex", "财务", "付款", "发票", "承兑", "对账"], "finance"),
        (&["portal", "门户"], "portal"),
        (&["inventory", "stock", "warehouse", "库存", "盘点", "仓"], "inventory"),
        (&["approval", "审批"], "approval"),
        (&["hangke", "杭科"], "hangke"),
        (&["factory", "bom", "production", "piecework", "mrp", "生产", "计件", "料况"], "production"),
        (&["tencent", "backup", "monitor", "guardrail", "assembly", "lsp", "release", "腾讯", "备份", "装配"], "infra"),
    ];
    for (keywords, domain) in rules {
        if keywords.iter().any(|kw| text.contains(kw)) {
            return Some(domain.to_owned());
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DriftKind {
    DocNewerThanDb,
    ArchivedInRepo,
    MissingInRepo,
}

impl DriftKind {
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::DocNewerThanDb => "文档有新改动",
            Self::ArchivedInRepo => "已移入archive",
            Self::MissingInRepo => "源文件缺失",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct DriftItem {
    pub code: String,
    pub title: String,
    pub scope: TaskScope,
    pub status: TaskStatus,
    pub source_path: String,
    pub kind: DriftKind,
}

pub fn is_doc_newer_than_db(repo_path: &Path, source_path: &str, updated_at: &str) -> bool {
    let abs = repo_path.join(source_path);
    let Ok(meta) = fs::metadata(&abs) else {
        return false;
    };
    let Ok(mtime) = meta
        .modified()
        .and_then(|t| t.duration_since(UNIX_EPOCH).map_err(std::io::Error::other))
    else {
        return false;
    };
    let Ok(naive) = chrono::NaiveDateTime::parse_from_str(updated_at, "%Y-%m-%dT%H:%M:%S") else {
        return false;
    };
    let Some(local_dt) = naive.and_local_timezone(chrono::Local).earliest() else {
        return false;
    };
    let db_ts = local_dt.timestamp();
    // 60 秒宽限，避免同分钟内更新误报
    (mtime.as_secs() as i64) > db_ts + 60
}

pub fn detect_drifts(db: &Db, repo_path: &Path) -> Result<Vec<DriftItem>, String> {
    let mut out = Vec::new();
    for t in db.all_tracked_source_tasks()? {
        if t.status.is_closed() || t.kind == TaskKind::Evergreen {
            continue;
        }
        let Some(ref rel) = t.source_path else {
            continue;
        };
        let abs = repo_path.join(rel);
        let kind = if abs.exists() {
            if is_doc_newer_than_db(repo_path, rel, &t.updated_at) {
                Some(DriftKind::DocNewerThanDb)
            } else {
                None
            }
        } else if exists_in_archive(repo_path, rel) {
            Some(DriftKind::ArchivedInRepo)
        } else {
            Some(DriftKind::MissingInRepo)
        };
        if let Some(k) = kind {
            out.push(DriftItem {
                code: t.code,
                title: t.title,
                scope: t.scope,
                status: t.status,
                source_path: rel.clone(),
                kind: k,
            });
        }
    }
    Ok(out)
}

fn exists_in_archive(repo_path: &Path, source_path: &str) -> bool {
    for (rel_root, _) in SCAN_ROOTS {
        let prefix = format!("{rel_root}/");
        if let Some(rest) = source_path.strip_prefix(&prefix) {
            let top_name = rest.split('/').next().unwrap_or(rest);
            let archive_candidate = repo_path.join(rel_root).join("archive").join(top_name);
            if archive_candidate.exists() {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn scans_files_dir_packs_and_detects_archive() {
        let repo = tempdir().unwrap();
        let core_dir = repo.path().join("docs-okf/07-system-work/tasks");
        let pml_dir = repo.path().join("products/pangmaolai/tasks");
        let sofi_dir = repo.path().join("products/sofi/tasks");
        fs::create_dir_all(core_dir.join("T427")).unwrap();
        fs::create_dir_all(core_dir.join("archive")).unwrap();
        fs::create_dir_all(&pml_dir).unwrap();
        fs::create_dir_all(&sofi_dir).unwrap();

        fs::write(core_dir.join("README.md"), "# 索引页\n").unwrap();
        fs::write(
            core_dir.join("2026-12-19-sales-cancel.md"),
            "# 销售整单取消\n\n**状态：已终审，未开发。**\n",
        )
        .unwrap();
        fs::write(
            core_dir.join("T427/README.md"),
            "---\ntitle: 员工工资公式指派\ntimestamp: 2026-09-01T00:00:00+08:00\n---\n# T427\n",
        )
        .unwrap();
        fs::write(core_dir.join("T427/design.md"), "# 设计细节\n").unwrap();
        fs::write(pml_dir.join("factory-materials.md"), "# 备料和实际 BOM\n").unwrap();

        let db_dir = tempdir().unwrap();
        let db = Db::open(&db_dir.path().join("tasks.db")).unwrap();

        let rep = scan_repo(&db, repo.path(), false).unwrap();
        assert_eq!(rep.discovered, 3);
        assert_eq!(rep.added.len(), 3);

        let t427 = db.get_task("T427").unwrap().unwrap();
        assert_eq!(t427.title, "员工工资公式指派");
        assert_eq!(t427.horizon, Horizon::Long);

        // Move one file to archive and re-scan
        fs::rename(
            core_dir.join("2026-12-19-sales-cancel.md"),
            core_dir.join("archive/2026-12-19-sales-cancel.md"),
        )
        .unwrap();
        let rep2 = scan_repo(&db, repo.path(), false).unwrap();
        assert_eq!(rep2.archived.len(), 1);
        assert_eq!(rep2.missing.len(), 0);
    }
}
