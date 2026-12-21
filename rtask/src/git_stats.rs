use serde::Serialize;
use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

#[derive(Clone, Debug, Serialize)]
pub struct GitCommitSummary {
    pub hash: String,
    pub time: String,
    pub subject: String,
    pub files: usize,
    pub added: usize,
    pub deleted: usize,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct GitTodayStats {
    pub repo_name: String,
    pub date: String,
    pub branch: String,
    pub commit_count: usize,
    pub files_changed: usize,
    pub lines_added: usize,
    pub lines_deleted: usize,
    pub dirty_files: usize,
    pub changed_paths: Vec<String>,
    pub commits: Vec<GitCommitSummary>,
    pub error: Option<String>,
}

impl GitTodayStats {
    pub fn net_lines(&self) -> isize {
        self.lines_added as isize - self.lines_deleted as isize
    }
}

pub fn collect_today_git_stats(repo_path: &Path, date: &str) -> GitTodayStats {
    let repo_name = repo_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("repo")
        .to_owned();

    if !repo_path.is_dir() {
        return GitTodayStats {
            repo_name,
            date: date.to_owned(),
            error: Some(format!("仓库目录不存在: {}", repo_path.display())),
            ..Default::default()
        };
    }

    let branch = run_git(repo_path, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|s| s.trim().to_owned())
        .unwrap_or_else(|_| "?".to_owned());

    let dirty_files = run_git(repo_path, &["status", "--porcelain"])
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0);

    let since = format!("{date} 00:00:00");
    let until = format!("{date} 23:59:59");
    let log_res = run_git(
        repo_path,
        &[
            "log",
            "--all",
            "--no-merges",
            "--since",
            &since,
            "--until",
            &until,
            "--date=format:%H:%M",
            "--format=COMMIT\x1f%h\x1f%ad\x1f%s",
            "--numstat",
        ],
    );

    match log_res {
        Ok(output) => {
            let mut stats = parse_git_numstat_log(&output);
            stats.repo_name = repo_name;
            stats.date = date.to_owned();
            stats.branch = branch;
            stats.dirty_files = dirty_files;
            stats
        }
        Err(err) => GitTodayStats {
            repo_name,
            date: date.to_owned(),
            branch,
            dirty_files,
            error: Some(err),
            ..Default::default()
        },
    }
}

fn run_git(repo_path: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(args)
        .output()
        .map_err(|e| format!("执行 git 失败: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("git 退出码 {:?}", output.status.code())
        } else {
            stderr
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn parse_git_numstat_log(output: &str) -> GitTodayStats {
    let mut commits: Vec<GitCommitSummary> = Vec::new();
    let mut unique_files: HashSet<String> = HashSet::new();
    let mut total_added: usize = 0;
    let mut total_deleted: usize = 0;

    for raw in output.lines() {
        if let Some(rest) = raw.strip_prefix("COMMIT\x1f") {
            let mut parts = rest.splitn(3, '\x1f');
            let hash = parts.next().unwrap_or("").to_owned();
            let time = parts.next().unwrap_or("").to_owned();
            let subject = parts.next().unwrap_or("").to_owned();
            commits.push(GitCommitSummary {
                hash,
                time,
                subject,
                files: 0,
                added: 0,
                deleted: 0,
            });
            continue;
        }
        if raw.trim().is_empty() {
            continue;
        }
        let mut cols = raw.splitn(3, '\t');
        let Some(add_s) = cols.next() else {
            continue;
        };
        let Some(del_s) = cols.next() else {
            continue;
        };
        let Some(file_s) = cols.next() else {
            continue;
        };
        let add = add_s.parse::<usize>().unwrap_or(0);
        let del = del_s.parse::<usize>().unwrap_or(0);
        total_added += add;
        total_deleted += del;
        unique_files.insert(file_s.to_owned());
        if let Some(curr) = commits.last_mut() {
            curr.files += 1;
            curr.added += add;
            curr.deleted += del;
        }
    }

    let mut changed_paths: Vec<String> = unique_files.into_iter().collect();
    changed_paths.sort();

    GitTodayStats {
        commit_count: commits.len(),
        files_changed: changed_paths.len(),
        lines_added: total_added,
        lines_deleted: total_deleted,
        changed_paths,
        commits,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commits_and_numstat_with_binary_files() {
        let sample = "\
COMMIT\x1fabc1234\x1f16:21\x1fdocs(release): record release\n\
\n\
3\t1\t.agents/skills/release/SKILL.md\n\
10\t2\tdocs-okf/README.md\n\
-\t-\tassets/logo.png\n\
COMMIT\x1fdef5678\x1f15:58\x1ffix(erp): adjust surplus\n\
\n\
25\t5\tdocs-okf/README.md\n";
        let stats = parse_git_numstat_log(sample);
        assert_eq!(stats.commit_count, 2);
        assert_eq!(stats.files_changed, 3); // README.md deduplicated
        assert_eq!(stats.lines_added, 38);
        assert_eq!(stats.lines_deleted, 8);
        assert_eq!(stats.net_lines(), 30);
        assert_eq!(stats.commits[0].files, 3);
        assert_eq!(stats.commits[0].added, 13);
    }
}
