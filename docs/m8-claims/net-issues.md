# Network audit issues: ledger

The lead's audit of the network code (`crates/net`, `crates/relay`, `crates/rtc`, `crates/netlab`, the client's network side in `crates/app/src/game`, `crates/platform-web`, `crates/headless-web` and the soak tools in `crates/tools`), filed as GitHub issues #484 to #520 on 2026-12-02. Each batch has its own section, with one row per issue: fixed (with its tests), partly done, not reproduced or won't fix. Network rules here are our own netcode (M9 plan, *Decisions*); no row changes what the simulation computes, and no sim or AI golden moves. A batch that changes the wire format says so and bumps the wire version.

## Batch N2: the client's network screens, soft-locks and input

The client side of network play in `crates/app/src/game`, `crates/ui/src/setup.rs` and `crates/ui/src/netmenu.rs`. Nothing that crosses the wire changed: the wire stays at 13. Save (228) and AI game (212) versions and every golden stay as they were. The tests are in `crates/app/src/game/client_net_script_tests.rs` (the scripted relay link) unless the row says otherwise.

| Issue | Area | Status | What changed | Tests |
|---|---|---|---|---|
| 506 | app | Fixed | A rejoin whose game, sent while the map loaded, does not load no longer leaves the client on the loading screen with no game; it goes back to the Multiplayer screen with the reason. | `a_rejoin_whose_game_sent_does_not_load_goes_back_to_the_multiplayer_screen` |
| 509 | app | Fixed | While the lockstep cannot carry an order (its handshake), the network options menu offers the plain leave only, which leaves at once; a game put in place by a rejoin starts with no surrender of the replaced game pending. | `the_options_menu_offers_the_plain_leave_while_the_lockstep_cannot_carry_orders`, `a_game_put_in_place_has_no_surrender_pending` |
| 510 | app | Fixed | A rejoin paces its lockstep at the speed of the game it was sent, not the menu's; a game put in place that had already ended is over at once, with its results. | `a_rejoin_paces_its_lockstep_at_the_speed_of_the_game_sent`, `a_game_put_in_place_that_has_ended_is_over` |
| 512 | app | Fixed | A link lost while the map loads leaves a working Multiplayer screen (no stale busy veil, the rejoin entry kept). | `a_link_lost_while_the_map_loads_leaves_a_working_multiplayer_screen` |
| 511 | app | Fixed | A rejoin's catch-up stops at the tick that readmits it and then paces at the game's speed. | `a_rejoin_s_catch_up_stops_at_the_tick_that_readmits_it` |
| 507 | app | Fixed | Lockstep messages that arrive behind the Begin (or Rejoined) in one batch are kept for the lockstep, not dropped. | `a_lockstep_message_behind_the_start_in_one_batch_counts` |
| 514 | app | Fixed | A host without the room's map cannot start it: Start is disabled and never sent. | `a_host_without_the_room_s_map_cannot_start_it` |
| 513 | app | Fixed | The battlefield does not scroll behind the network options menu; an untouched speed control no longer sends a speed change that undoes another player's. | `the_battlefield_does_not_scroll_behind_the_network_options_menu`, `an_untouched_speed_control_does_not_undo_another_player_s_change` |
| 515 | app | Fixed | The game's chat line takes every key but the arrows; the options menu opened by a click closes it; Enter opens no chat line while the map loads. | `the_game_s_chat_line_takes_the_keys_but_the_arrows`, `the_options_menu_opened_by_click_closes_the_chat_line`, `enter_while_the_map_loads_opens_no_chat_line` |
| 516 | app, ui | Fixed | The game kept for a rejoin names the relay the client is connected to, not the text in the relay field; Reconnect needs no relay in the field. | `the_game_kept_for_a_rejoin_names_the_relay_connected_to`; `reconnect_needs_no_relay_in_the_field` (netmenu.rs) |
| 508 | ui, app | Fixed | The room's colour and start selectors step over the values other occupied rows hold, ending on a free value or random (`Setup::apply_free`); the skirmish screen keeps its plain step. | `the_room_s_colour_and_start_step_over_the_values_taken` |
| 499 | app | Fixed | A hidden window's probe frames (every `redraw::RETRY_MS`) no longer count as drawn, so the network pump runs the game at the network's pace instead of about 10 ticks a second (`Pump::frame`). | `a_hidden_window_s_probe_frames_leave_the_pump_to_run` (pump.rs) |
