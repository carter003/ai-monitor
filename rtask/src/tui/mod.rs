pub mod layout;
pub mod render;
pub mod state;
pub mod theme;

use crate::cli::TuiStartView;
use crate::config::Config;
use crate::db::Db;
use crate::model::TaskStatus;
use crate::tui::state::{ActiveView, AppState, FocusPane, InputMode};
use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    },
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::{
    io::{self, IsTerminal, Write},
    path::Path,
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

const HANGUP_PROBE_INTERVAL: Duration = Duration::from_secs(1);
static SHUTDOWN: AtomicBool = AtomicBool::new(false);
static FINISHED: AtomicBool = AtomicBool::new(false);

fn install_signal_handlers() {
    extern "C" fn on_signal(_: libc::c_int) {
        SHUTDOWN.store(true, Ordering::Relaxed);
    }
    unsafe {
        libc::signal(libc::SIGTERM, on_signal as *const () as usize);
        libc::signal(libc::SIGHUP, on_signal as *const () as usize);
        libc::signal(libc::SIGINT, on_signal as *const () as usize);
    }
}

fn terminal_alive() -> bool {
    let fd = unsafe { libc::open(c"/dev/tty".as_ptr(), libc::O_RDONLY) };
    if fd < 0 {
        return false;
    }
    let mut winsize = libc::winsize {
        ws_row: 0,
        ws_col: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let ok = unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut winsize) } == 0;
    unsafe { libc::close(fd) };
    ok
}

fn watch_terminal() -> thread::JoinHandle<()> {
    thread::spawn(move || loop {
        if !terminal_alive() {
            let _ = terminal::disable_raw_mode();
            let _ = execute!(
                io::stdout(),
                LeaveAlternateScreen,
                DisableMouseCapture,
                crossterm::cursor::Show
            );
            std::process::exit(0);
        }
        if FINISHED.load(Ordering::Relaxed) {
            return;
        }
        thread::park_timeout(HANGUP_PROBE_INTERVAL);
    })
}

struct TerminalGuard;
impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            LeaveAlternateScreen,
            DisableMouseCapture,
            crossterm::cursor::Show
        );
    }
}

pub fn run_tui(cfg: Config, start_view: TuiStartView) -> Result<(), String> {
    if !io::stdout().is_terminal() {
        return Err("标准输出不是交互终端；在非交互环境下请使用 `rtask overview` / `rtask today` / `rtask list`".into());
    }

    install_signal_handlers();
    SHUTDOWN.store(false, Ordering::Relaxed);
    FINISHED.store(false, Ordering::Relaxed);

    let db = Db::open(&cfg.db_path)?;
    let mut state = AppState::new(cfg, start_view, &db)?;

    terminal::enable_raw_mode().map_err(|e| e.to_string())?;
    let _guard = TerminalGuard;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture).map_err(|e| e.to_string())?;

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend).map_err(|e| e.to_string())?;
    let watchdog = watch_terminal();

    let mut last_poll = Instant::now();
    loop {
        if SHUTDOWN.load(Ordering::Relaxed) {
            break;
        }
        terminal
            .draw(|frame| render::draw(frame, &mut state))
            .map_err(|e| e.to_string())?;

        if event::poll(Duration::from_millis(200)).map_err(|e| e.to_string())? {
            match event::read().map_err(|e| e.to_string())? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    match handle_key(key, &mut state, &db) {
                        LoopAction::Continue => {}
                        LoopAction::Quit => break,
                        LoopAction::OpenDoc(path) => {
                            open_in_editor(&mut terminal, &path, &mut state)?;
                        }
                    }
                }
                Event::Mouse(mouse) => handle_mouse(mouse, &mut state, &db),
                Event::Resize(_, _) => {}
                _ => {}
            }
        }

        if last_poll.elapsed() >= Duration::from_secs(1) {
            state.maybe_poll_updates(&db);
            last_poll = Instant::now();
        }
    }

    FINISHED.store(true, Ordering::Relaxed);
    watchdog.thread().unpark();
    let _ = watchdog.join();
    Ok(())
}

enum LoopAction {
    Continue,
    Quit,
    OpenDoc(std::path::PathBuf),
}

fn handle_key(key: KeyEvent, state: &mut AppState, db: &Db) -> LoopAction {
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        return LoopAction::Quit;
    }

    match state.input_mode {
        InputMode::Search => {
            match key.code {
                KeyCode::Esc => {
                    state.search_query.clear();
                    state.input_mode = InputMode::Normal;
                    state.rebuild_visible_tasks(None);
                    state.reload_selected_detail(db);
                }
                KeyCode::Enter => {
                    state.input_mode = InputMode::Normal;
                }
                KeyCode::Backspace => {
                    state.search_query.pop();
                    state.rebuild_visible_tasks(None);
                    state.reload_selected_detail(db);
                }
                KeyCode::Char(ch) => {
                    state.search_query.push(ch);
                    state.rebuild_visible_tasks(None);
                    state.reload_selected_detail(db);
                }
                _ => {}
            }
            return LoopAction::Continue;
        }
        InputMode::StatusPicker => {
            state.input_mode = InputMode::Normal;
            if let KeyCode::Char(ch) = key.code {
                let target = match ch {
                    '1' => Some(TaskStatus::Inbox),
                    '2' => Some(TaskStatus::Planned),
                    '3' => Some(TaskStatus::Doing),
                    '4' => Some(TaskStatus::ReadyRelease),
                    '5' => Some(TaskStatus::Verifying),
                    '6' => Some(TaskStatus::Blocked),
                    '7' => Some(TaskStatus::Done),
                    '8' => Some(TaskStatus::Dropped),
                    _ => None,
                };
                if let Some(st) = target {
                    state.quick_set_status(st, db);
                }
            }
            return LoopAction::Continue;
        }
        InputMode::Normal => {}
    }

    match key.code {
        KeyCode::Char('q') => return LoopAction::Quit,
        KeyCode::Char('1') => state.switch_view(ActiveView::Command, db),
        KeyCode::Char('2') => state.switch_view(ActiveView::All, db),
        KeyCode::Char('3') => state.switch_view(ActiveView::Release, db),
        KeyCode::Char('4') => state.switch_view(ActiveView::Inbox, db),
        KeyCode::Char('5') => state.switch_view(ActiveView::Today, db),
        KeyCode::Tab => {
            if state.view == ActiveView::Command && !state.roadmap_collapsed {
                state.focus = match state.focus {
                    FocusPane::Roadmap => FocusPane::Tasks,
                    FocusPane::Tasks => FocusPane::Roadmap,
                };
            }
        }
        KeyCode::Down | KeyCode::Char('j') => state.move_down(1, db),
        KeyCode::Up | KeyCode::Char('k') => state.move_up(1, db),
        KeyCode::PageDown => state.move_down(10, db),
        KeyCode::PageUp => state.move_up(10, db),
        KeyCode::Enter => {
            if state.view == ActiveView::Command && state.focus == FocusPane::Roadmap {
                state.toggle_roadmap_filter_on_selected(db);
            }
        }
        KeyCode::Esc => {
            if state.roadmap_filter.is_some()
                || state.scope_filter.is_some()
                || state.horizon_filter.is_some()
                || !state.search_query.is_empty()
            {
                state.roadmap_filter = None;
                state.scope_filter = None;
                state.horizon_filter = None;
                state.search_query.clear();
                state.rebuild_visible_tasks(None);
                state.reload_selected_detail(db);
                state.set_flash("已清空全部筛选");
            }
        }
        KeyCode::Char('c') => state.cycle_scope(db),
        KeyCode::Char('h') => state.cycle_horizon(db),
        KeyCode::Char('/') => {
            state.input_mode = InputMode::Search;
        }
        KeyCode::Char('z') => {
            state.roadmap_collapsed = !state.roadmap_collapsed;
            if state.roadmap_collapsed {
                state.focus = FocusPane::Tasks;
            }
        }
        KeyCode::Char('d') => {
            state.detail_collapsed = !state.detail_collapsed;
        }
        KeyCode::Char(' ') => {
            if state.selected_task().is_some() && state.view != ActiveView::Today {
                state.input_mode = InputMode::StatusPicker;
            }
        }
        KeyCode::Char('x') => {
            if state.view != ActiveView::Today {
                state.quick_set_status(TaskStatus::Done, db);
            }
        }
        KeyCode::Char('p') => {
            if state.view != ActiveView::Today {
                state.quick_toggle_pin(db);
            }
        }
        KeyCode::Char('o') => {
            if let Some(path) = state.selected_doc_abs_path() {
                if path.exists() {
                    return LoopAction::OpenDoc(path);
                }
                state.set_flash(format!("文档不存在: {}", path.display()));
            } else {
                state.set_flash("当前任务未关联文档");
            }
        }
        KeyCode::Char('y') => {
            if let Some(path) = state.selected_doc_abs_path() {
                let s = path.display().to_string();
                copy_osc52(&s);
                state.set_flash(format!("已复制路径: {s}"));
            } else {
                state.set_flash("当前任务未关联文档");
            }
        }
        KeyCode::Char('s') => state.trigger_scan(db),
        KeyCode::Char('r') => {
            let _ = state.reload_db(db);
            state.refresh_git();
            state.set_flash("已刷新数据库与今日 Git 统计");
        }
        _ => {}
    }

    LoopAction::Continue
}

fn handle_mouse(mouse: MouseEvent, state: &mut AppState, db: &Db) {
    match mouse.kind {
        MouseEventKind::ScrollDown => state.move_down(3, db),
        MouseEventKind::ScrollUp => state.move_up(3, db),
        MouseEventKind::Down(MouseButton::Left) => {
            let col = mouse.column;
            let row = mouse.row;

            // Header tab row
            if row == state.last_layout.header.y + 1 {
                for &(x0, x1, view) in &state.tab_hits.clone() {
                    if col >= x0 && col < x1 {
                        state.switch_view(view, db);
                        return;
                    }
                }
            }

            // Clicking inside Roadmap panel focuses it & selects row
            if let Some(rm_rect) = state.last_layout.roadmap
                && col >= rm_rect.x
                && col < rm_rect.x + rm_rect.width
                && row > rm_rect.y
                && row < rm_rect.y + rm_rect.height.saturating_sub(1)
            {
                state.focus = FocusPane::Roadmap;
                let clicked = state.roadmap_scroll + (row - rm_rect.y - 1) as usize;
                if clicked < state.roadmap_row_count() {
                    state.roadmap_idx = clicked;
                }
                return;
            }

            // Clicking inside Main panel focuses it
            let main = state.last_layout.main;
            if col >= main.x
                && col < main.x + main.width
                && row > main.y
                && row < main.y + main.height.saturating_sub(1)
            {
                state.focus = FocusPane::Tasks;
            }
        }
        _ => {}
    }
}

fn open_in_editor(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    path: &Path,
    state: &mut AppState,
) -> Result<(), String> {
    let editor = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .unwrap_or_else(|_| "vi".to_owned());

    let _ = terminal::disable_raw_mode();
    let _ = execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture,
        crossterm::cursor::Show
    );

    let status = Command::new(&editor).arg(path).status();

    let _ = terminal::enable_raw_mode();
    let _ = execute!(
        terminal.backend_mut(),
        EnterAlternateScreen,
        EnableMouseCapture
    );
    let _ = terminal.clear();

    match status {
        Ok(st) if st.success() => state.set_flash(format!("已关闭文档: {}", path.display())),
        Ok(st) => state.set_flash(format!("编辑器退出码 {:?}", st.code())),
        Err(e) => state.set_flash(format!("无法启动编辑器 {editor}: {e}")),
    }
    Ok(())
}

fn copy_osc52(text: &str) {
    let encoded = base64_encode(text.as_bytes());
    let mut out = io::stdout();
    let _ = write!(out, "\x1b]52;c;{encoded}\x07");
    let _ = out.flush();
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}
