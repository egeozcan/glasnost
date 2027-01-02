//! The screens and how one leads to the next: main menu → skirmish setup
//! → game → end screen → main menu; or main menu → multiplayer → a
//! network room → game → end screen → main menu (the client drives the
//! network screens, which depend on the relay's answers).

use crate::end::End;
use crate::mappick::{self, MapFacts, MapList, MapPicker};
use crate::menu::MenuHit;
use crate::setup::{Lobby, MapEntry, Setup, SetupHit, SetupRules};

/// The screen shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Screen {
    /// The main menu.
    Menu,
    /// The campaign browser and mission briefing screen.
    Campaigns,
    /// The skirmish setup.
    Setup,
    /// The multiplayer screen: name, relay address, room code.
    Multiplayer,
    /// The settings screen.
    Settings,
    /// A network room: the setup screen of a room on a relay.
    Room,
    /// A game is running (or paused in its options menu).
    Game,
    /// The end screen of the last game.
    End(End),
}

/// What the client must do after an input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Create the game of this lobby.
    StartGame(Lobby),
    /// Ask for the game folder again.
    PickInstall,
    /// Leave the program.
    Quit,
}

/// The shell's state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shell {
    /// The screen shown.
    pub screen: Screen,
    /// The setup screen's state, kept between games.
    pub setup: Option<Setup>,
    /// The skirmish setup's map picker (design: map picker (lead's request
    /// 2026-11-13)).
    pub picker: MapPicker,
    /// Our own skirmish *Dummy mode* (#439), a testing tool that is not the
    /// original's: no computer attacks the person, who has no shroud
    /// (`GameSetup::dummy`). The skirmish screen's only, kept out of the
    /// setup that a network room carries, so a room's game never has it.
    pub dummy: bool,
    /// Our local-only timed Deathmatch, kept out of network room settings.
    pub deathmatch: bool,
}

impl Default for Shell {
    fn default() -> Self {
        Self::new()
    }
}

impl Shell {
    /// The shell at the main menu.
    pub fn new() -> Self {
        Self {
            screen: Screen::Menu,
            setup: None,
            picker: MapPicker::default(),
            // design: #439 (dummy mode is off unless asked for)
            dummy: false,
            deathmatch: false,
        }
    }

    /// A click on a main-menu target.
    pub fn menu(&mut self, hit: MenuHit, rules: &SetupRules) -> Option<Event> {
        match hit {
            MenuHit::Skirmish => {
                match &mut self.setup {
                    Some(setup) => setup.sanitize_scripts(rules),
                    None => self.setup = Some(Setup::new(rules)),
                }
                self.screen = Screen::Setup;
                None
            }
            MenuHit::Campaigns => {
                self.screen = Screen::Campaigns;
                None
            }
            MenuHit::Multiplayer => {
                self.screen = Screen::Multiplayer;
                None
            }
            MenuHit::Settings => {
                self.screen = Screen::Settings;
                None
            }
            MenuHit::Install => Some(Event::PickInstall),
            MenuHit::Files | MenuHit::Mod | MenuHit::Manage(_) => None, // The client owns the local file selection.
            MenuHit::Quit => Some(Event::Quit),
        }
    }

    /// A click on a setup target, with no facts about the maps beyond
    /// their entries ([`Shell::setup_with`]).
    pub fn setup(&mut self, hit: SetupHit, rules: &SetupRules, maps: &[MapEntry]) -> Option<Event> {
        self.setup_with(hit, rules, maps, &[])
    }

    /// The maps the picker's search and filters leave, in its order, as
    /// indices into `maps` (`facts` by the same index).
    pub fn maps_shown(&self, maps: &[MapEntry], facts: &[MapFacts]) -> Vec<usize> {
        self.picker.query.shown(maps, facts)
    }

    /// Applies the picker's selection rule to the setup's map: kept while
    /// the search and filters leave it, else the first map they leave
    /// (design: map picker (lead's request 2026-11-13)); unchanged when
    /// they leave none. Returns the maps they leave.
    pub fn refilter(&mut self, maps: &[MapEntry], facts: &[MapFacts]) -> Vec<usize> {
        let shown = self.maps_shown(maps, facts);
        self.select_shown(maps, &shown);
        shown
    }

    /// Apply the selection rule using the install's indexed maps.
    pub fn refilter_list(&mut self, list: &mut MapList<'_>) {
        let (maps, _, shown) = list.rows(&self.picker.query);
        self.select_shown(maps, shown);
    }

    fn select_shown(&mut self, maps: &[MapEntry], shown: &[usize]) {
        if let Some(s) = self.setup.as_mut()
            && let Some(i) = mappick::keep_or_first(s.map, shown)
        {
            // spec: S-0412 claim 15. A replacement install can offer
            // fewer starts at the same index, even with the same query.
            s.choose_map(i, maps);
        }
        if let Some(s) = self.setup.as_ref()
            && let Some(at) = shown.iter().position(|&i| i == s.map)
        {
            self.picker.reveal(at, shown.len());
        }
    }

    /// A click on a setup target. `facts` holds what the map picker
    /// filters on (an empty list: nothing known), by the index of `maps`.
    /// The map arrows step through the picker's list, and the game does not
    /// start while the list is empty.
    pub fn setup_with(
        &mut self,
        hit: SetupHit,
        rules: &SetupRules,
        maps: &[MapEntry],
        facts: &[MapFacts],
    ) -> Option<Event> {
        self.setup_list(hit, rules, &mut MapList::new(maps, facts))
    }

    /// A setup click using the install's indexed maps.
    pub fn setup_list(
        &mut self,
        hit: SetupHit,
        rules: &SetupRules,
        list: &mut MapList<'_>,
    ) -> Option<Event> {
        self.setup.get_or_insert_with(|| Setup::new(rules));
        let (maps, facts, shown) = list.rows(&self.picker.query);
        let p = &mut self.picker;
        let s = self.setup.as_mut()?;
        match hit {
            SetupHit::Back => {
                p.open = false;
                p.typing = false;
                self.screen = Screen::Menu;
                return None;
            }
            SetupHit::Start_ if shown.is_empty() => return None,
            SetupHit::Start_ => {
                return match s.effective(self.deathmatch).lobby(rules, maps) {
                    Ok(mut l) => {
                        // design: #439 (the skirmish screen's dummy mode goes with its lobby)
                        l.dummy = self.dummy && !self.deathmatch;
                        if self.deathmatch {
                            l.settings.mode =
                                glasnost_sim::deathmatch::Mode::Deathmatch(Vec::new());
                            l.bases = true;
                        }
                        p.open = false;
                        p.typing = false;
                        self.screen = Screen::Game;
                        Some(Event::StartGame(l))
                    }
                    Err(_) => None,
                };
            }
            // design: map picker (lead's request 2026-11-13): the arrows step through the list the search and filters leave, in its order
            SetupHit::Map(d) => {
                let at = shown.iter().position(|&i| i == s.map);
                let next = match at {
                    Some(at) => shown.get((at as i32 + d).rem_euclid(shown.len() as i32) as usize),
                    None => shown.first(),
                };
                if let Some(&i) = next {
                    s.choose_map(i, maps);
                }
            }
            SetupHit::OpenMaps => {
                p.open = true;
                p.typing = true;
            }
            SetupHit::MapsDone => {
                p.open = false;
                p.typing = false;
            }
            SetupHit::PickMap(i) => s.choose_map(i, maps),
            // design: #439 (the box turns dummy mode on and off)
            SetupHit::Dummy => self.dummy ^= true,
            SetupHit::Deathmatch => self.deathmatch ^= true,
            SetupHit::SearchField => p.typing = true,
            SetupHit::ClearSearch => {
                p.query.search.clear();
                p.typing = true;
            }
            SetupHit::Filter(k, d) => p.query.step(k, d, maps, facts),
            SetupHit::ScrollMaps(d) => {
                p.scroll_by(d, shown.len());
                return None;
            }
            h => s.apply(&h, rules, maps),
        }
        self.refilter_list(list);
        None
    }

    /// Typed text for the picker's search, while it takes typing.
    pub fn type_search(&mut self, text: &str, maps: &[MapEntry], facts: &[MapFacts]) {
        if self.picker.open && self.picker.typing {
            self.picker.query.type_text(text);
            self.refilter(maps, facts);
        }
    }

    /// Backspace in the picker's search, while it takes typing.
    pub fn search_backspace(&mut self, maps: &[MapEntry], facts: &[MapFacts]) {
        if self.picker.open && self.picker.typing {
            self.picker.query.backspace();
            self.refilter(maps, facts);
        }
    }

    /// The client could not create the game: back to the setup.
    pub fn start_failed(&mut self) {
        self.screen = Screen::Setup;
    }

    /// The game is over (S-0414): show the end screen.
    pub fn game_over(&mut self, end: End) {
        self.screen = Screen::End(end);
    }

    /// The person left the game from its options menu.
    pub fn leave_game(&mut self) {
        self.screen = Screen::Menu;
    }

    /// The end screen's button.
    pub fn end_done(&mut self) {
        self.screen = Screen::Menu;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::SlotKind;

    fn rules() -> SetupRules {
        SetupRules {
            money: 1000,
            money_range: (500, 2000, 100),
            units: 2,
            units_range: (1, 4),
            bases: true,
            flags: [false; 5],
            game_speed: 6,
            countries: vec!["Alphaland".into()],
            country_names: Vec::new(),
            mod_ais: Vec::new(),
            colours: vec![[1, 2, 3, 255]; 8],
        }
    }

    #[test]
    fn menu_setup_game_end_menu() {
        let r = rules();
        let maps = vec![MapEntry {
            label: "m".into(),
            starts: 2,
        }];
        let mut s = Shell::new();
        assert_eq!(s.screen, Screen::Menu);
        assert_eq!(s.menu(MenuHit::Skirmish, &r), None);
        assert_eq!(s.screen, Screen::Setup);
        assert_eq!(s.setup(SetupHit::Credits(1), &r, &maps), None);
        assert_eq!(s.setup.as_ref().unwrap().credits, 1100);
        let Some(Event::StartGame(l)) = s.setup(SetupHit::Start_, &r, &maps) else {
            panic!("a game starts");
        };
        assert_eq!(l.settings.credits, Some(1100));
        assert_eq!(s.screen, Screen::Game);
        s.game_over(End {
            ticks: 1,
            draw: false,
            units: 1,
            rows: Vec::new(),
            campaign: None,
        });
        assert!(matches!(s.screen, Screen::End(_)));
        s.end_done();
        assert_eq!(s.screen, Screen::Menu);
        // The setup is kept for the next game.
        s.menu(MenuHit::Skirmish, &r);
        assert_eq!(s.setup.as_ref().unwrap().credits, 1100);
        s.setup(SetupHit::Back, &r, &maps);
        assert_eq!(s.screen, Screen::Menu);
        assert_eq!(s.menu(MenuHit::Multiplayer, &r), None);
        assert_eq!(s.screen, Screen::Multiplayer);
        assert_eq!(s.menu(MenuHit::Campaigns, &r), None);
        assert_eq!(s.screen, Screen::Campaigns);
        assert_eq!(s.menu(MenuHit::Quit, &r), Some(Event::Quit));
        assert_eq!(s.menu(MenuHit::Install, &r), Some(Event::PickInstall));
    }

    #[test]
    fn an_invalid_setup_does_not_start() {
        let r = rules();
        let maps = vec![MapEntry {
            label: "m".into(),
            starts: 2,
        }];
        let mut s = Shell::new();
        s.menu(MenuHit::Skirmish, &r);
        s.setup.as_mut().unwrap().slots[1].kind = SlotKind::Closed;
        assert_eq!(s.setup(SetupHit::Start_, &r, &maps), None);
        assert_eq!(s.screen, Screen::Setup);
    }
}
