use std::io;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyCode},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
    Terminal,
};

mod db;
mod solver;

use solver::{SolveResult, UserAction};

enum AppState {
    WaitingForAction,
    Solving(UserAction),
    ShowResult {
        action: UserAction,
        result: SolveResult,
    },
    ShowError(String),
}

struct App {
    state: AppState,
    result_rx: Option<mpsc::Receiver<std::result::Result<SolveResult, String>>>,
    session_id: i64,
    db: db::Db,
    decision_count: u32,
}

impl App {
    fn new(db: db::Db, session_id: i64) -> Self {
        Self {
            state: AppState::WaitingForAction,
            result_rx: None,
            session_id,
            db,
            decision_count: 0,
        }
    }

    fn start_solve(&mut self, action: UserAction) {
        let (tx, rx) = mpsc::channel();
        let action_clone = action.clone();
        thread::spawn(move || {
            let result = solver::solve_spot(action_clone);
            tx.send(result.map_err(|e| e.to_string())).ok();
        });
        self.result_rx = Some(rx);
        self.state = AppState::Solving(action);
    }

    fn poll_solve_result(&mut self) {
        if !matches!(self.state, AppState::Solving(_)) {
            return;
        }
        let ready = self
            .result_rx
            .as_ref()
            .and_then(|rx| rx.try_recv().ok());

        if let Some(outcome) = ready {
            self.result_rx = None;
            let action = match &self.state {
                AppState::Solving(a) => a.clone(),
                _ => unreachable!(),
            };
            match outcome {
                Ok(result) => {
                    if let Err(e) = self.db.insert_decision(self.session_id, &result, &action) {
                        self.state = AppState::ShowError(e.to_string());
                        return;
                    }
                    self.decision_count += 1;
                    self.state = AppState::ShowResult { action, result };
                }
                Err(e) => self.state = AppState::ShowError(e),
            }
        }
    }
}

fn main() -> Result<()> {
    let db = db::Db::new("poker.db")?;
    let session_id = db.new_session("GTO-bot")?;

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new(db, session_id);

    loop {
        app.poll_solve_result();
        terminal.draw(|f| ui(f, &app))?;

        if event::poll(Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                match &app.state {
                    AppState::WaitingForAction => match key.code {
                        KeyCode::Char('b') => app.start_solve(UserAction::Bet),
                        KeyCode::Char('c') => app.start_solve(UserAction::Check),
                        KeyCode::Char('f') => {
                            app.state = AppState::ShowError(
                                "Fold not valid — villain checked".to_string(),
                            );
                        }
                        KeyCode::Char('q') => break,
                        _ => {}
                    },
                    AppState::Solving(_) => {
                        if key.code == KeyCode::Char('q') {
                            break;
                        }
                    }
                    AppState::ShowResult { .. } => match key.code {
                        KeyCode::Char('n') | KeyCode::Enter => {
                            app.state = AppState::WaitingForAction;
                        }
                        KeyCode::Char('q') => break,
                        _ => {}
                    },
                    AppState::ShowError(_) => match key.code {
                        KeyCode::Char('n') | KeyCode::Esc | KeyCode::Enter => {
                            app.state = AppState::WaitingForAction;
                        }
                        KeyCode::Char('q') => break,
                        _ => {}
                    },
                }
            }
        }
    }

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    Ok(())
}

fn ui(f: &mut ratatui::Frame, app: &App) {
    let area = f.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(7),
            Constraint::Min(8),
            Constraint::Length(2),
        ])
        .split(area);

    // Title bar
    let title = Paragraph::new(format!(
        " POKER DRILL TOOL v0.1 — Slice 1  |  Decisions: {}",
        app.decision_count
    ))
    .block(Block::default().borders(Borders::ALL))
    .style(Style::default().fg(Color::Cyan));
    f.render_widget(title, chunks[0]);

    // Spot info
    let spot_lines = vec![
        Line::from(vec![
            Span::raw("  Hero:    "),
            Span::styled(
                "Js Jc",
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Position: BTN (IP)"),
        ]),
        Line::from(vec![Span::raw("  Villain: BB (OOP)")]),
        Line::from(vec![
            Span::raw("  Board:   "),
            Span::styled(
                "Th 9d 6c 2s",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  (turn — blank 2s)"),
        ]),
        Line::from(vec![Span::raw(
            "  Pot: 5.0bb   Stack: 97.5bb   SRP (BTN open vs BB call)",
        )]),
        Line::from(vec![Span::styled(
            "  Villain checks turn.",
            Style::default().fg(Color::Green),
        )]),
    ];
    let spot = Paragraph::new(spot_lines)
        .block(Block::default().borders(Borders::ALL).title(" Spot "));
    f.render_widget(spot, chunks[1]);

    // Action / result area
    match &app.state {
        AppState::WaitingForAction => {
            let lines = vec![
                Line::from(""),
                Line::from("  Your action:"),
                Line::from(""),
                Line::from(vec![
                    Span::raw("  "),
                    Span::styled(
                        "[b]",
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(" Bet 33%    "),
                    Span::styled(
                        "[c]",
                        Style::default()
                            .fg(Color::Green)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(" Check    "),
                    Span::styled("[f]", Style::default().fg(Color::DarkGray)),
                    Span::styled(" Fold (N/A)", Style::default().fg(Color::DarkGray)),
                ]),
            ];
            let widget = Paragraph::new(lines)
                .block(Block::default().borders(Borders::ALL).title(" Action "));
            f.render_widget(widget, chunks[2]);
        }

        AppState::Solving(action) => {
            let action_str = match action {
                UserAction::Bet => "Bet 33%",
                UserAction::Check => "Check",
                UserAction::Fold => "Fold",
            };
            let lines = vec![
                Line::from(""),
                Line::from(format!("  You chose: {}", action_str)),
                Line::from(""),
                Line::from(vec![Span::styled(
                    "  Solving... (Discounted CFR, 300 iterations)",
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                )]),
                Line::from(""),
                Line::from(Span::styled(
                    "  This takes a few seconds.",
                    Style::default().fg(Color::DarkGray),
                )),
            ];
            let widget = Paragraph::new(lines)
                .block(Block::default().borders(Borders::ALL).title(" Solving "));
            f.render_widget(widget, chunks[2]);
        }

        AppState::ShowResult { action, result } => {
            let action_str = match action {
                UserAction::Bet => "Bet 33%",
                UserAction::Check => "Check",
                UserAction::Fold => "Fold",
            };
            let ev_color = if result.ev_loss < 0.05 {
                Color::Green
            } else if result.ev_loss < 0.3 {
                Color::Yellow
            } else {
                Color::Red
            };

            let mut lines = vec![
                Line::from(""),
                Line::from(vec![
                    Span::raw("  You chose:  "),
                    Span::styled(action_str, Style::default().add_modifier(Modifier::BOLD)),
                ]),
                Line::from(vec![
                    Span::raw("  EV loss:    "),
                    Span::styled(
                        format!("{:.3}bb", result.ev_loss),
                        Style::default().fg(ev_color).add_modifier(Modifier::BOLD),
                    ),
                ]),
                Line::from(vec![
                    Span::raw("  GTO best:   "),
                    Span::styled(
                        result.action_names[result.best_action_idx].clone(),
                        Style::default().fg(Color::Cyan),
                    ),
                ]),
                Line::from(""),
                Line::from(Span::styled(
                    "  Action EVs (for JsJc):",
                    Style::default().fg(Color::DarkGray),
                )),
            ];

            for (i, (name, ev)) in result
                .action_names
                .iter()
                .zip(result.action_evs.iter())
                .enumerate()
            {
                let freq = result.gto_freqs.get(i).copied().unwrap_or(0.0);
                let best_mark = if i == result.best_action_idx { "*" } else { " " };
                let chosen_mark = if i == result.chosen_action_idx { " ← you" } else { "" };
                lines.push(Line::from(format!(
                    "  {}  {:<22} EV: {:+.3}bb   GTO: {:.0}%{}",
                    best_mark,
                    name,
                    ev,
                    freq * 100.0,
                    chosen_mark
                )));
            }

            lines.push(Line::from(""));
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled("[n]", Style::default().fg(Color::Green)),
                Span::raw(" / "),
                Span::styled("[Enter]", Style::default().fg(Color::Green)),
                Span::raw(" next hand    "),
                Span::styled("[q]", Style::default().fg(Color::Red)),
                Span::raw(" quit"),
            ]));

            let widget = Paragraph::new(lines)
                .block(Block::default().borders(Borders::ALL).title(" Result "));
            f.render_widget(widget, chunks[2]);
        }

        AppState::ShowError(e) => {
            let lines = vec![
                Line::from(""),
                Line::from(vec![Span::styled(
                    format!("  Error: {}", e),
                    Style::default().fg(Color::Red),
                )]),
                Line::from(""),
                Line::from(vec![
                    Span::raw("  "),
                    Span::styled("[n]", Style::default().fg(Color::Green)),
                    Span::raw(" / "),
                    Span::styled("[Esc]", Style::default().fg(Color::Green)),
                    Span::raw(" back    "),
                    Span::styled("[q]", Style::default().fg(Color::Red)),
                    Span::raw(" quit"),
                ]),
            ];
            let widget = Paragraph::new(lines)
                .block(Block::default().borders(Borders::ALL).title(" Error "));
            f.render_widget(widget, chunks[2]);
        }
    }

    // Status bar
    let status_text = match &app.state {
        AppState::WaitingForAction => "PLAY  │  [b]et  [c]heck  [f]old  │  [q]uit",
        AppState::Solving(_) => "PLAY  │  solving...  │  [q]uit",
        AppState::ShowResult { .. } => "PLAY  │  [n]ext  [Enter]  │  [q]uit",
        AppState::ShowError(_) => "PLAY  │  [n]/[Esc] back  │  [q]uit",
    };
    let status =
        Paragraph::new(status_text).style(Style::default().fg(Color::DarkGray));
    f.render_widget(status, chunks[3]);
}
