use crate::model::{TaskScope, TaskStatus};
use ratatui::style::Color;

// 沿用 ai-monitor 的浅色终端高对比度调色板
pub const CYAN: Color = Color::Rgb(11, 93, 107);
pub const MUTED: Color = Color::Rgb(74, 84, 95);
pub const GREEN: Color = Color::Rgb(10, 92, 40);
pub const AMBER: Color = Color::Rgb(124, 67, 0);
pub const RED: Color = Color::Rgb(163, 22, 22);
pub const TRACK: Color = Color::Rgb(156, 167, 179);
pub const INK: Color = Color::Rgb(17, 24, 39);
pub const BLUE: Color = Color::Rgb(29, 78, 137);
pub const PURPLE: Color = Color::Rgb(107, 33, 168);

pub const SEL_BG: Color = Color::Rgb(220, 238, 242);
pub const SECTION_BG: Color = Color::Rgb(236, 244, 246);

pub fn status_color(status: TaskStatus) -> Color {
    match status {
        TaskStatus::Doing => CYAN,
        TaskStatus::ReadyRelease => AMBER,
        TaskStatus::Verifying => BLUE,
        TaskStatus::Blocked => RED,
        TaskStatus::Done => GREEN,
        TaskStatus::Planned => INK,
        TaskStatus::Inbox => PURPLE,
        TaskStatus::Dropped => MUTED,
    }
}

pub fn scope_color(scope: TaskScope) -> Color {
    match scope {
        TaskScope::Core => BLUE,
        TaskScope::Sofi => CYAN,
        TaskScope::Pml => PURPLE,
    }
}

pub fn priority_color(priority: i64) -> Color {
    match priority {
        0 => RED,
        1 => AMBER,
        2 => INK,
        _ => MUTED,
    }
}
