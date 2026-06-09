use anyhow::{anyhow, Result};
use postflop_solver::*;

#[derive(Clone, Debug)]
pub enum UserAction {
    Bet,
    Check,
    Fold,
}

pub struct SolveResult {
    pub action_names: Vec<String>,
    pub action_evs: Vec<f64>,   // per-action EV in bb for hero's hand
    pub best_action_idx: usize,
    pub chosen_action_idx: usize,
    pub ev_loss: f64,           // bb
    pub gto_freqs: Vec<f64>,    // GTO strategy frequencies for hero's hand
    pub board: String,
    pub hero_hand: String,
}

// Hardcoded spot: BTN (IP, player 1) vs BB (OOP, player 0)
// SRP flop Th9d6c. BB has checked, BTN to act.
// Hero hand: Jc(36) Js(39)
//
// Card encoding: 4 * rank + suit
//   Rank: 2=0,3=1,4=2,5=3,6=4,7=5,8=6,9=7,T=8,J=9,Q=10,K=11,A=12
//   Suit: c=0,d=1,h=2,s=3
const HERO_CARDS: (u8, u8) = (36, 39); // (Jc, Js)
const UNITS_PER_BB: f64 = 10.0;        // 1bb = 10 solver units; pot = 50 = 5bb

pub fn solve_spot(user_action: UserAction) -> Result<SolveResult> {
    // BB calling range (OOP, player 0) — excludes premium 3bet hands
    let oop_range = "JJ-22,ATs-A2s,AJo-ATo,KTs+,KQo,QTs+,JTs,T9s,98s,87s,76s,65s,54s";
    // BTN opening range (IP, player 1)
    let ip_range = "QQ-22,AQs-A2s,ATo+,K5s+,KJo+,Q8s+,J8s+,T7s+,96s+,86s+,75s+,64s+,53s+";

    let card_config = CardConfig {
        range: [
            oop_range.parse().map_err(|e: String| anyhow!(e))?,
            ip_range.parse().map_err(|e: String| anyhow!(e))?,
        ],
        flop: flop_from_str("Th9d6c").map_err(|e| anyhow!(e))?,
        // Fixed turn 2s (blank — no spade/2 on flop). initial_state must
        // match: turn set → Turn; full flop→all-runouts would OOM.
        // Spec says "flop spot" but solver requires turn+river fixed for
        // bounded trees. This is a turn decision, documented in CLAUDE.md.
        turn: card_from_str("2s").map_err(|e| anyhow!(e))?,
        river: NOT_DEALT,
    };

    // 1bb = 10 units → pot 5bb = 50, stack 97.5bb = 975
    let starting_pot = 50i32;
    let effective_stack = 975i32;

    let bet_sizes = BetSizeOptions::try_from(("33%, 75%, 150%", "2.5x"))
        .map_err(|e: String| anyhow!(e))?;

    let tree_config = TreeConfig {
        initial_state: BoardState::Turn, // turn game; flop betting implicit
        starting_pot,
        effective_stack,
        rake_rate: 0.0,
        rake_cap: 0.0,
        flop_bet_sizes: [bet_sizes.clone(), bet_sizes.clone()],
        turn_bet_sizes: [bet_sizes.clone(), bet_sizes.clone()],
        river_bet_sizes: [bet_sizes.clone(), bet_sizes],
        turn_donk_sizes: None,
        river_donk_sizes: None,
        add_allin_threshold: 1.5,
        force_allin_threshold: 0.15,
        merging_threshold: 0.1,
    };

    let action_tree = ActionTree::new(tree_config).map_err(|e| anyhow!(e))?;
    let mut game = PostFlopGame::with_config(card_config, action_tree).map_err(|e| anyhow!(e))?;
    game.allocate_memory(false);

    // Solve: 300 iterations, 0.5% pot exploitability target
    let target = starting_pot as f32 * 0.005;
    solve(&mut game, 300, target, false);
    // solve() calls finalize() internally → state is now Solved

    // Navigate: find OOP's Check action at root and play it
    let root_actions = game.available_actions();
    let check_idx = root_actions
        .iter()
        .position(|a| matches!(a, Action::Check))
        .ok_or_else(|| anyhow!("No check action at root — unexpected tree structure"))?;
    game.play(check_idx);

    // Now at IP (BTN) decision node
    let hero_actions = game.available_actions();

    // Find hero's hand in IP private cards
    let private_cards = game.private_cards(1).to_vec();
    let hand_idx = private_cards
        .iter()
        .position(|&h| h == HERO_CARDS)
        .ok_or_else(|| anyhow!("Hero hand JcJs not in BTN range or blocked by board"))?;

    // Cache weights before reading EVs
    game.cache_normalized_weights();

    // expected_values_detail(1) gives [action0_hand0, action0_hand1, ..., action1_hand0, ...]
    // Layout: ev_detail[action_idx * num_hands + hand_idx]
    let ev_detail = game.expected_values_detail(1);
    let num_hands = private_cards.len();
    let num_actions = hero_actions.len();

    let strategy = game.strategy();
    let gto_freqs: Vec<f64> = (0..num_actions)
        .map(|a| strategy[a * num_hands + hand_idx] as f64)
        .collect();

    // Per-action EVs for hero's specific hand
    let action_evs_units: Vec<f64> = (0..num_actions)
        .map(|a| ev_detail[a * num_hands + hand_idx] as f64)
        .collect();

    let action_names: Vec<String> = hero_actions
        .iter()
        .map(|a| action_to_str(a, starting_pot))
        .collect();

    // Map user choice to action index
    let chosen_action_idx = match &user_action {
        UserAction::Check => hero_actions
            .iter()
            .position(|a| matches!(a, Action::Check))
            .ok_or_else(|| anyhow!("Check not available"))?,
        UserAction::Bet => hero_actions
            .iter()
            .position(|a| matches!(a, Action::Bet(_)))
            .ok_or_else(|| anyhow!("Bet not available"))?,
        UserAction::Fold => hero_actions
            .iter()
            .position(|a| matches!(a, Action::Fold))
            .ok_or_else(|| anyhow!("Fold not available — villain checked"))?,
    };

    let best_action_idx = action_evs_units
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(i, _)| i)
        .unwrap_or(0);

    let chosen_ev_units = action_evs_units[chosen_action_idx];
    let best_ev_units = action_evs_units[best_action_idx];
    let ev_loss = (best_ev_units - chosen_ev_units) / UNITS_PER_BB;
    let action_evs: Vec<f64> = action_evs_units
        .iter()
        .map(|&e| e / UNITS_PER_BB)
        .collect();

    Ok(SolveResult {
        action_names,
        action_evs,
        best_action_idx,
        chosen_action_idx,
        ev_loss,
        gto_freqs,
        board: "Th 9d 6c 2s".to_string(),
        hero_hand: "Js Jc".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solve_check_returns_valid_result() {
        let result = solve_spot(UserAction::Check).expect("solve should succeed");
        assert!(!result.action_names.is_empty(), "must have actions");
        assert_eq!(result.action_evs.len(), result.action_names.len());
        assert_eq!(result.gto_freqs.len(), result.action_names.len());
        let freq_sum: f64 = result.gto_freqs.iter().sum();
        assert!((freq_sum - 1.0).abs() < 0.01, "GTO freqs sum to ~1, got {}", freq_sum);
        assert!(result.ev_loss >= 0.0, "EV loss must be non-negative, got {}", result.ev_loss);
        eprintln!("Actions: {:?}", result.action_names);
        eprintln!("Action EVs: {:?}", result.action_evs);
        eprintln!("GTO freqs: {:?}", result.gto_freqs);
        eprintln!("EV loss (check): {:.4}bb", result.ev_loss);
    }

    #[test]
    fn solve_bet_returns_valid_result() {
        let result = solve_spot(UserAction::Bet).expect("solve should succeed");
        assert!(result.ev_loss >= 0.0, "EV loss must be non-negative, got {}", result.ev_loss);
        eprintln!("EV loss (bet 33%): {:.4}bb", result.ev_loss);
    }

    #[test]
    fn db_write_succeeds() {
        let db = crate::db::Db::new(":memory:").expect("DB open");
        let session_id = db.new_session("test-bot").expect("new session");
        let result = solve_spot(UserAction::Check).expect("solve");
        db.insert_decision(session_id, &result, &UserAction::Check)
            .expect("insert_decision");
    }
}

fn action_to_str(action: &Action, pot: i32) -> String {
    match action {
        Action::Fold => "Fold".to_string(),
        Action::Check => "Check".to_string(),
        Action::Call => "Call".to_string(),
        Action::Bet(n) => {
            let pct = (*n as f64 / pot as f64 * 100.0).round() as i32;
            format!("Bet {}% ({:.1}bb)", pct, *n as f64 / UNITS_PER_BB)
        }
        Action::Raise(n) => format!("Raise {:.1}bb", *n as f64 / UNITS_PER_BB),
        Action::AllIn(n) => format!("AllIn {:.1}bb", *n as f64 / UNITS_PER_BB),
        _ => "Other".to_string(),
    }
}
