# Poker Drill Tool — CLAUDE.md

Read this before touching any code. Update after each slice with new discoveries only.

---

## Stack

- Rust 1.96, edition 2021
- `ratatui 0.29` + `crossterm 0.28` for TUI
- `postflop-solver` (git dep, AGPL) for CFR solving
- `rusqlite 0.32` (bundled) for SQLite
- `serde_json 1` for JSON in decisions table

## Critical Cargo note

`postflop-solver` depends on `bincode = "2.0.0-rc.3"`. Latest bincode (2.0.1+) breaks it — API changed from RC to stable. Pin exactly in Cargo.toml:

```toml
postflop-solver = { git = "https://github.com/b-inary/postflop-solver", default-features = false, features = ["rayon"] }
bincode = "=2.0.0-rc.3"
```

## postflop-solver API (verified against source)

- `Card = u8`. Encoding: `4 * rank + suit`. Rank: 2→0 … A→12. Suit: c=0 d=1 h=2 s=3.
- `NOT_DEALT: Card = 255`
- `PostFlopGame::play(action_idx: usize)` — 0-indexed into `available_actions()`
- `PostFlopGame::history() -> &[usize]` — action indices taken so far
- `PostFlopGame::strategy() -> Vec<f32>` — layout: `strategy[action_idx * num_hands + hand_idx]`
- `PostFlopGame::expected_values_detail(player) -> Vec<f32>` — at non-terminal node where `current_player() == player`: layout is `ev[action_idx * num_hands + hand_idx]`. This gives per-action EVs without navigating to child nodes.
- `PostFlopGame::expected_values(player) -> Vec<f32>` — GTO mixed-strategy EV per hand (len = num_hands)
- `PostFlopGame::private_cards(player) -> &[(Card, Card)]` — sorted tuples (lower_card, higher_card)
- `solve()` calls `finalize()` internally → state is `Solved` after `solve()` returns
- **Must call `cache_normalized_weights()` after any navigation before reading EVs or equity**
- `expected_values()` panics if state != Solved (need to call `solve()` first)

## Solver tree constraints (IMPORTANT)

`initial_state` must match which cards are dealt:
- `turn = NOT_DEALT, river = NOT_DEALT` → `initial_state = Flop`
- `turn = X, river = NOT_DEALT` → `initial_state = Turn`
- `turn = X, river = Y` → `initial_state = River`

**The full flop game (`initial_state = Flop`, both turn/river as NOT_DEALT) OOMs** on a typical system (~5GB+). All future flop spots must either:
1. Fix a blank turn card and use `initial_state = Turn` (current approach)
2. Use cached solutions (Slice 6) which can load from SQLite without re-solving

Slice 1 implements a **turn spot** (Th9d6c2s) where `initial_state = Turn`, turn fixed to 2s (blank). Spec said "flop spot" but solver's memory model requires this constraint. Document as "flop + blank turn, BTN decision on turn" to user.

## Architecture (Slice 1)

```
src/
  main.rs   — TUI loop, AppState machine, event handling
  solver.rs — postflop-solver wrapper, SolveResult type, solve_spot()
  db.rs     — SQLite schema + insert operations
```

### AppState machine
`WaitingForAction → Solving(UserAction) → ShowResult { action, result } → WaitingForAction`
+ `ShowError(String)` for error display.

Solve runs on background thread via `std::thread::spawn` + `mpsc::channel`. Main loop polls with `try_recv()` every 100ms.

### EV calculation
- Navigate to hero's decision node via `game.play(check_idx)` (OOP checks at root)
- Call `expected_values_detail(1)` at IP's node → per-action EVs for all hands
- `ev_loss = (best_action_ev - chosen_action_ev) / UNITS_PER_BB`
- `UNITS_PER_BB = 10` (1bb = 10 solver units; pot = 50 = 5bb)

## SQLite schema

`sessions`, `decisions`, `spot_cache`, `range_configs` — all created by `db::Db::new()`.
`decisions` uses `gto_frequencies` as JSON text (serde_json serialized `Vec<f64>`).

## Verified spot (Slice 1)

BTN (IP, JsJc) vs BB (OOP) on Th9d6c2s, turn, pot 5bb, stack 97.5bb, BB checks.
- GTO: Bet 76% at 87%, Bet 34% at 12%, Bet 150% at 2%, Check at 0%
- Check EV loss ≈ 0.096bb, Bet 34% EV loss ≈ 0.015bb

## Build and test

```bash
source ~/.cargo/env
cargo build            # dev build
cargo build --release  # release (needed for solver speed — debug is >10x slower)
cargo test --release -- --test-threads=1 --nocapture
```

## Git practices

One branch per slice: `slice/N-name`. Tag each merged slice: `v0.1` through `v0.6`.
