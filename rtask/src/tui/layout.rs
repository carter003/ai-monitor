use crate::tui::state::ActiveView;
use ratatui::layout::{Constraint, Layout, Rect};

#[derive(Clone, Debug, Default)]
pub struct FrameLayout {
    pub header: Rect,
    pub today: Option<Rect>,
    pub roadmap: Option<Rect>,
    pub main: Rect,
    pub detail: Option<Rect>,
    pub footer: Rect,
}

pub fn compute_layout(
    area: Rect,
    view: ActiveView,
    roadmap_collapsed: bool,
    detail_collapsed: bool,
) -> FrameLayout {
    if area.width < 32 || area.height < 12 {
        return FrameLayout {
            main: area,
            ..Default::default()
        };
    }

    let outer = Layout::vertical([
        Constraint::Length(2), // 顶栏 KPI + 视图 Tabs
        Constraint::Min(8),    // 主内容区
        Constraint::Length(1), // 底栏快捷键/状态提示
    ])
    .split(area);

    let header = outer[0];
    let body = outer[1];
    let footer = outer[2];

    match view {
        ActiveView::Today => {
            // 今日战报视图：上半部任务完成与流转，下半部 Git 提交明细
            let parts = Layout::vertical([
                Constraint::Percentage(42),
                Constraint::Percentage(58),
            ])
            .split(body);
            FrameLayout {
                header,
                today: Some(parts[0]),
                roadmap: None,
                main: parts[1],
                detail: None,
                footer,
            }
        }
        ActiveView::Command => compute_command_layout(
            header,
            body,
            footer,
            roadmap_collapsed,
            detail_collapsed,
        ),
        ActiveView::All | ActiveView::Release | ActiveView::Inbox => {
            compute_list_layout(header, body, footer, detail_collapsed)
        }
    }
}

fn compute_command_layout(
    header: Rect,
    body: Rect,
    footer: Rect,
    roadmap_collapsed: bool,
    detail_collapsed: bool,
) -> FrameLayout {
    let h = body.height;

    if h >= 44 {
        // 指挥台首屏让给本屏队列。今日只留一行口径；路线图展开时也只给固定高度，
        // 不再按屏高涨到 15 行把下一步挤成截断列。
        let today_h = 3;
        let roadmap_h = if roadmap_collapsed { 0 } else { 7 };
        let detail_h = if detail_collapsed {
            0
        } else {
            (h * 22 / 100).clamp(9, 13)
        };

        let mut constraints = vec![Constraint::Length(today_h)];
        if roadmap_h > 0 {
            constraints.push(Constraint::Length(roadmap_h));
        }
        constraints.push(Constraint::Min(10));
        if detail_h > 0 {
            constraints.push(Constraint::Length(detail_h));
        }

        let chunks = Layout::vertical(constraints).split(body);
        let mut idx = 0;
        let today = Some(chunks[idx]);
        idx += 1;
        let roadmap = if roadmap_h > 0 {
            let r = chunks[idx];
            idx += 1;
            Some(r)
        } else {
            None
        };
        let main = chunks[idx];
        idx += 1;
        let detail = if detail_h > 0 {
            Some(chunks[idx])
        } else {
            None
        };

        FrameLayout {
            header,
            today,
            roadmap,
            main,
            detail,
            footer,
        }
    } else if h >= 26 {
        // Zellij 上下分屏中等高度：今日仍只一行，路线图展开时不超过 6 行
        let today_h = 3;
        let roadmap_h = if roadmap_collapsed { 0 } else { 6 };
        let detail_h = if detail_collapsed { 0 } else { 6 };

        let mut constraints = vec![Constraint::Length(today_h)];
        if roadmap_h > 0 {
            constraints.push(Constraint::Length(roadmap_h));
        }
        constraints.push(Constraint::Min(7));
        if detail_h > 0 {
            constraints.push(Constraint::Length(detail_h));
        }

        let chunks = Layout::vertical(constraints).split(body);
        let mut idx = 0;
        let today = Some(chunks[idx]);
        idx += 1;
        let roadmap = if roadmap_h > 0 {
            let r = chunks[idx];
            idx += 1;
            Some(r)
        } else {
            None
        };
        let main = chunks[idx];
        idx += 1;
        let detail = if detail_h > 0 {
            Some(chunks[idx])
        } else {
            None
        };

        FrameLayout {
            header,
            today,
            roadmap,
            main,
            detail,
            footer,
        }
    } else {
        // 矮小窗格：一行今日口径 + 当前/下一步主区
        let chunks = Layout::vertical([Constraint::Length(3), Constraint::Min(4)]).split(body);
        FrameLayout {
            header,
            today: Some(chunks[0]),
            roadmap: None,
            main: chunks[1],
            detail: None,
            footer,
        }
    }
}

fn compute_list_layout(
    header: Rect,
    body: Rect,
    footer: Rect,
    detail_collapsed: bool,
) -> FrameLayout {
    if detail_collapsed || body.height < 18 {
        return FrameLayout {
            header,
            today: None,
            roadmap: None,
            main: body,
            detail: None,
            footer,
        };
    }
    let detail_h = (body.height * 24 / 100).clamp(8, 13);
    let chunks = Layout::vertical([Constraint::Min(8), Constraint::Length(detail_h)]).split(body);
    FrameLayout {
        header,
        today: None,
        roadmap: None,
        main: chunks[0],
        detail: Some(chunks[1]),
        footer,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    #[test]
    fn command_home_keeps_the_queue_in_front() {
        let area = Rect::new(0, 0, 116, 90);
        let lay = compute_layout(area, ActiveView::Command, true, false);
        let today = lay.today.expect("today strip");
        assert_eq!(today.height, 3);
        assert!(lay.roadmap.is_none());
        let detail = lay.detail.expect("detail");
        assert!(lay.main.height > today.height + detail.height);
    }
}
