//! The activity Discord shows.

use crate::game::{character_name, State};
use serde_json::{json, Map, Value};

/// What is known at one poll.
pub struct Snapshot<'a> {
    /// None: the game is not readable (yet).
    pub state: Option<&'a State>,
    /// Title of `state.mission`, in the game's language.
    pub title: Option<&'a str>,
    /// Title of the newest save, without its "(Autosave)" prefix.
    pub save_title: Option<&'a str>,
    /// When the game started, Unix seconds.
    pub started: u64,
    pub now: u64,
    pub large_image: &'a str,
    pub large_text: &'a str,
}

pub fn activity(s: &Snapshot) -> Value {
    let mut details = if s.now.saturating_sub(s.started) < 120 {
        "Starting…"
    } else {
        "Playing"
    }
    .to_string();
    let mut state = None;
    if let Some(st) = s.state {
        details = if st.in_menu() {
            "In the menu".to_string()
        } else if st.mission != 0 {
            // the game keeps a mission set after it is passed; the autosave after a pass is named
            // after it, so a save with the mission's title means it is done
            match s.title {
                Some(t) if Some(t) == s.save_title => "Free roam".to_string(),
                Some(t) => format!("Mission: {t}"),
                None => "On a mission".to_string(),
            }
        } else {
            "Free roam".to_string()
        };
        if st.wanted > 0 {
            state = Some(format!(
                "Wanted level {}",
                "★".repeat(st.wanted.min(5) as usize)
            ));
        }
    }
    if state.is_none() {
        state = s.save_title.map(|t| format!("Last mission: {t}"));
    }

    let mut large_text = s.large_text.to_string();
    if let Some(clock) = s.state.and_then(State::clock_text) {
        large_text += &format!(" · {clock}");
    }
    let mut assets = Map::new();
    assets.insert("large_image".into(), s.large_image.into());
    assets.insert("large_text".into(), fit(&large_text).into());
    if let Some(who) = s.state.and_then(|st| character_name(st.character)) {
        assets.insert("small_image".into(), who.into());
        let mut name = who.to_string();
        name[..1].make_ascii_uppercase();
        assets.insert("small_text".into(), name.into());
    }

    let mut act = json!({
        "details": fit(&details),
        "timestamps": { "start": s.started },
        "assets": assets,
    });
    if let Some(state) = state {
        act["state"] = fit(&state).into();
    }
    act
}

/// Discord takes 2 to 128 characters.
fn fit(s: &str) -> String {
    let mut out: String = s.chars().take(128).collect();
    while out.chars().count() < 2 {
        out.push(' ');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State {
            mission: 0x617a1865,
            last: 0,
            stage: 1,
            srl: String::new(),
            srl_state: String::new(),
            pos: [-508.2, -5305.1, -0.2],
            wanted: 0,
            health: 150.0,
            health_max: 170.0,
            vehicle: String::new(),
            clock: Some((12, 30)),
            character: 0x2FE5_AF54,
        }
    }

    fn snap<'a>(
        st: Option<&'a State>,
        title: Option<&'a str>,
        save: Option<&'a str>,
    ) -> Snapshot<'a> {
        Snapshot {
            state: st,
            title,
            save_title: save,
            started: 1000,
            now: 2000,
            large_image: "logo",
            large_text: "Grand Theft Auto VI",
        }
    }

    #[test]
    fn mission_and_character() {
        let st = state();
        let a = activity(&snap(Some(&st), Some("Island Dreams"), Some("Don ist weg")));
        assert_eq!(a["details"], "Mission: Island Dreams");
        assert_eq!(a["state"], "Last mission: Don ist weg");
        assert_eq!(a["assets"]["large_text"], "Grand Theft Auto VI · 12:30");
        assert_eq!(a["assets"]["small_image"], "lucia");
        assert_eq!(a["assets"]["small_text"], "Lucia");
        assert_eq!(a["timestamps"]["start"], 1000);
    }

    #[test]
    fn passed_mission_is_free_roam() {
        let st = State {
            wanted: 3,
            ..state()
        };
        let a = activity(&snap(
            Some(&st),
            Some("Island Dreams"),
            Some("Island Dreams"),
        ));
        assert_eq!(a["details"], "Free roam");
        assert_eq!(a["state"], "Wanted level ★★★");
    }

    #[test]
    fn menu_unknown_and_starting() {
        let st = State {
            mission: 0,
            pos: [0.0; 3],
            clock: None,
            character: 0,
            ..state()
        };
        let a = activity(&snap(Some(&st), None, None));
        assert_eq!(a["details"], "In the menu");
        assert!(a.get("state").is_none());
        assert!(a["assets"].get("small_image").is_none());
        assert_eq!(a["assets"]["large_text"], "Grand Theft Auto VI");

        let st = state();
        assert_eq!(
            activity(&snap(Some(&st), None, None))["details"],
            "On a mission"
        );
        let mut s = snap(None, None, None);
        assert_eq!(activity(&s)["details"], "Playing");
        s.now = 1100;
        assert_eq!(activity(&s)["details"], "Starting…");
    }
}
