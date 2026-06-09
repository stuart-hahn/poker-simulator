use anyhow::Result;
use rusqlite::Connection;

use crate::solver::{SolveResult, UserAction};

pub struct Db {
    conn: Connection,
}

impl Db {
    pub fn new(path: &str) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn })
    }

    pub fn new_session(&self, archetype: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO sessions (started_at, archetype_used) VALUES (datetime('now'), ?1)",
            [archetype],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn insert_decision(
        &self,
        session_id: i64,
        result: &SolveResult,
        action: &UserAction,
    ) -> Result<()> {
        let action_str = match action {
            UserAction::Bet => "bet",
            UserAction::Check => "check",
            UserAction::Fold => "fold",
        };
        let gto_action = &result.action_names[result.best_action_idx];
        let gto_freqs_json = serde_json::to_string(&result.gto_freqs)?;

        self.conn.execute(
            r#"INSERT INTO decisions
               (session_id, timestamp, position_hero, position_villain,
                pot_type, street, board_texture_bucket, board_cards, hole_cards,
                action_taken, gto_action, ev_loss, gto_frequencies, stack_depth_bb)
               VALUES (?1, datetime('now'), ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"#,
            rusqlite::params![
                session_id,
                "BTN",
                "BB",
                "SRP",
                "flop",
                "two-tone-connected",
                &result.board,
                &result.hero_hand,
                action_str,
                gto_action,
                result.ev_loss,
                gto_freqs_json,
                97.5f64,
            ],
        )?;
        Ok(())
    }
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS sessions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    started_at TEXT NOT NULL,
    ended_at TEXT,
    archetype_used TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS decisions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id INTEGER NOT NULL REFERENCES sessions(id),
    timestamp TEXT NOT NULL,
    position_hero TEXT NOT NULL,
    position_villain TEXT NOT NULL,
    pot_type TEXT NOT NULL,
    street TEXT NOT NULL,
    board_texture_bucket TEXT NOT NULL,
    board_cards TEXT NOT NULL,
    hole_cards TEXT NOT NULL,
    action_taken TEXT NOT NULL,
    gto_action TEXT NOT NULL,
    ev_loss REAL NOT NULL,
    gto_frequencies TEXT NOT NULL,
    stack_depth_bb REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS spot_cache (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    spot_hash TEXT NOT NULL UNIQUE,
    bet_sizing_tier TEXT NOT NULL,
    solved_at TEXT NOT NULL,
    solution BLOB NOT NULL
);

CREATE TABLE IF NOT EXISTS range_configs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    position TEXT NOT NULL,
    pot_type TEXT NOT NULL,
    range_string TEXT NOT NULL
);
"#;
