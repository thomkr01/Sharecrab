//! Settings that need hardware: when it isn't here, what is used in its place, and how that is said.
//! The setting itself is never changed for it. Each use asks anew what is here, so what the person
//! chose is used again as soon as it can be.

/// What of the settings needs hardware.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wanted {
    /// The microphone: None for none, Some("") for the system's own.
    pub microphone: Option<String>,
    pub microphone_in_replay: bool,
    /// The camera: None for none, Some("") for the first.
    pub camera: Option<String>,
    pub desktop_sound: bool,
    pub h265: bool,
    /// A choice for HDR screens other than the usual one.
    pub hdr: bool,
    pub fixed_region: bool,
    pub card_for_backgrounds: bool,
}

/// What is here now. None: not known (yet), and nothing is said about it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Here {
    pub microphones: Option<Vec<String>>,
    pub cameras: Option<Vec<String>>,
    pub speakers: Option<bool>,
    pub h265: Option<bool>,
    pub hdr_screen: Option<bool>,
    /// The screen that the fixed region is on.
    pub region_screen: Option<bool>,
    /// The graphics card, for running a model.
    pub card: Option<bool>,
}

crate::every::every! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Hardware {
        Microphone,
        Camera,
        Speakers,
        H265,
        HdrScreen,
        RegionScreen,
        CardForBackgrounds,
    }
}

impl Hardware {
    /// What is missing and what is used in its place. None: all is as the person chose it.
    pub fn instead(self, wanted: &Wanted, here: &Here) -> Option<String> {
        let gone = |is_wanted: bool, is_here: Option<bool>, says: &str| (is_wanted && is_here == Some(false)).then(|| says.to_string());
        match self {
            Hardware::Microphone => {
                let (name, all) = (wanted.microphone.as_ref()?, here.microphones.as_ref()?);
                if all.is_empty() {
                    return Some("No microphone is connected, so recordings are without one.".into());
                }
                // (Replay runs for days, and never listens with another one.)
                let replay = if wanted.microphone_in_replay { " Replay is without a microphone." } else { "" };
                (!name.is_empty() && !all.contains(name)).then(|| format!("\u{201C}{name}\u{201D} isn't connected, so recordings use the default microphone.{replay}"))
            }
            Hardware::Camera => {
                let (name, all) = (wanted.camera.as_ref()?, here.cameras.as_ref()?);
                let Some(first) = all.first() else { return Some("No camera is connected, so recordings are without one.".into()) };
                (!name.is_empty() && !all.contains(name)).then(|| format!("\u{201C}{name}\u{201D} isn't connected, so recordings use \u{201C}{first}\u{201D}."))
            }
            Hardware::Speakers => gone(wanted.desktop_sound, here.speakers, "No speakers or headphones are connected, so there is no desktop sound to record."),
            Hardware::H265 => gone(wanted.h265, here.h265, "Nothing in this PC can make H.265 now, so recordings use H.264."),
            Hardware::HdrScreen => gone(wanted.hdr, here.hdr_screen, "No screen shows HDR now, so recordings use the normal colours."),
            Hardware::RegionScreen => gone(wanted.fixed_region, here.region_screen, "It is on a screen that isn't connected, so its hotkeys capture nothing."),
            Hardware::CardForBackgrounds => gone(wanted.card_for_backgrounds, here.card, "The graphics card couldn't do it the last time, so the processor did."),
        }
    }

    /// The same for Settings, where the choice is seen: it isn't lost.
    pub fn note(self, wanted: &Wanted, here: &Here) -> Option<String> {
        self.instead(wanted, here).map(kept)
    }
}

/// Why a choice of the person isn't used now, and that it isn't lost.
pub fn kept(why: impl std::fmt::Display) -> String {
    format!("{why} Your choice is kept, and comes back by itself.")
}

/// The devices that a recording starts with in the place of the chosen ones. (One that is without any
/// says so itself.)
pub fn swapped(wanted: &Wanted, here: &Here) -> Vec<(Hardware, String)> {
    let others = |what: &Hardware| match what {
        Hardware::Microphone => here.microphones.as_ref(),
        Hardware::Camera => here.cameras.as_ref(),
        _ => None,
    };
    let some = Hardware::ALL.into_iter().filter(|what| others(what).is_some_and(|all| !all.is_empty()));
    some.filter_map(|what| Some((what, what.instead(wanted, here)?))).collect()
}

/// What of `says` is new, which `told` keeps: each is said once, until its device is back. `asked`: what was looked at now.
pub fn new_ones(told: &mut Vec<(Hardware, String)>, asked: &[Hardware], says: Vec<(Hardware, String)>) -> Vec<String> {
    told.retain(|t| !asked.contains(&t.0) || says.contains(t));
    let new: Vec<_> = says.into_iter().filter(|s| asked.contains(&s.0) && !told.contains(s)).collect();
    told.extend(new.iter().cloned());
    new.into_iter().map(|s| s.1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_wanted() -> Wanted {
        Wanted { microphone: Some("Desk".into()), microphone_in_replay: false, camera: Some("Top".into()), desktop_sound: true, h265: true, hdr: true, fixed_region: true, card_for_backgrounds: true }
    }

    fn list(names: &[&str]) -> Option<Vec<String>> {
        Some(names.iter().map(|n| n.to_string()).collect())
    }

    fn all_here() -> Here {
        Here { microphones: list(&["Desk", "Laptop"]), cameras: list(&["Front", "Top"]), speakers: Some(true), h265: Some(true), hdr_screen: Some(true), region_screen: Some(true), card: Some(true) }
    }

    #[test]
    fn each_says_what_is_missing_and_nothing_else_does() {
        let none = Here { microphones: list(&[]), cameras: list(&[]), speakers: Some(false), h265: Some(false), hdr_screen: Some(false), region_screen: Some(false), card: Some(false) };
        for what in Hardware::ALL {
            assert_eq!(what.note(&all_wanted(), &all_here()), None, "{what:?} is here");
            assert_eq!(what.note(&all_wanted(), &Here::default()), None, "{what:?} isn't known yet");
            assert_eq!(what.note(&Wanted::default(), &none), None, "{what:?} isn't wanted");
            assert!(what.note(&all_wanted(), &none).is_some_and(|says| says.ends_with("comes back by itself.")), "{what:?} is missing");
        }
    }

    #[test]
    fn another_device_is_named() {
        let here = Here { microphones: list(&["Laptop"]), cameras: list(&["Front"]), ..all_here() };
        let mut wanted = all_wanted();
        assert_eq!(Hardware::Microphone.instead(&wanted, &here).unwrap(), "\u{201C}Desk\u{201D} isn't connected, so recordings use the default microphone.");
        assert_eq!(Hardware::Camera.instead(&wanted, &here).unwrap(), "\u{201C}Top\u{201D} isn't connected, so recordings use \u{201C}Front\u{201D}.");
        assert_eq!(swapped(&wanted, &here).len(), 2);
        wanted.microphone_in_replay = true;
        assert!(Hardware::Microphone.instead(&wanted, &here).unwrap().ends_with("Replay is without a microphone."));
        // The system's own microphone and the first camera are whatever is there.
        let any = Wanted { microphone: Some(String::new()), camera: Some(String::new()), ..wanted.clone() };
        assert_eq!(swapped(&any, &here), []);
        // Back again: as chosen.
        assert_eq!(swapped(&wanted, &all_here()), []);
        // Without any, the recording says it itself.
        assert_eq!(swapped(&wanted, &Here { microphones: list(&[]), cameras: list(&[]), ..all_here() }), []);
    }

    #[test]
    fn a_swap_is_said_once_until_the_device_is_back() {
        use Hardware::{Camera, Microphone};
        let gone = swapped(&all_wanted(), &Here { microphones: list(&["Laptop"]), cameras: list(&["Front"]), ..all_here() });
        let mut told = Vec::new();
        assert_eq!(new_ones(&mut told, &[Microphone, Camera], gone.clone()).len(), 2);
        // A GIF, which has no sound, changes nothing about the microphone.
        assert!(new_ones(&mut told, &[Camera], gone.clone()).is_empty());
        assert!(new_ones(&mut told, &[Microphone, Camera], gone.clone()).is_empty());
        // The microphone was back for a recording, and is gone again.
        assert!(new_ones(&mut told, &[Microphone, Camera], gone[1..].to_vec()).is_empty());
        assert_eq!(new_ones(&mut told, &[Microphone, Camera], gone.clone()), [gone[0].1.clone()]);
    }
}
