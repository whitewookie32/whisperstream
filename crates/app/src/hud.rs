//! The recording indicator: a small pill at the top of the screen that never takes focus or
//! clicks. It shows the time recorded and the words heard so far, then whether the text was
//! pasted. Screen readers hear it as a status line.

use rune::tok::type_;
use rune::{Cx, El, LiveRegion, el, oklch, oklcha, row, text};

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Idle,
    /// Recording; `hint` says how to stop when it isn't obvious.
    Recording { hint: Option<String> },
    Transcribing,
    Speaking,
    Done(String),
    Error(String),
}

pub struct Hud {
    pub phase: Phase,
    pub seconds: u64,
    /// Finished sentences so far.
    pub committed: String,
    /// The sentence being spoken now.
    pub draft: String,
}

impl Hud {
    pub fn new() -> Self {
        Hud { phase: Phase::Idle, seconds: 0, committed: String::new(), draft: String::new() }
    }

    pub fn heard(&self) -> String {
        match (self.committed.is_empty(), self.draft.is_empty()) {
            (true, _) => self.draft.clone(),
            (false, true) => self.committed.clone(),
            (false, false) => format!("{} {}", self.committed, self.draft),
        }
    }

    /// What the pill says, and what assistive technology reads.
    pub fn headline(&self) -> String {
        match &self.phase {
            Phase::Idle => String::new(),
            Phase::Recording { .. } => format!("Recording {}:{:02}", self.seconds / 60, self.seconds % 60),
            Phase::Transcribing => "Transcribing".into(),
            Phase::Speaking => "Speaking".into(),
            Phase::Done(message) | Phase::Error(message) => message.clone(),
        }
    }
}

/// The pill's width: wide enough for the words heard, never wider than the overlay.
pub const SIZE: (f32, f32) = (560.0, 52.0);

pub fn view(h: &Hud, _: &mut Cx<Hud>) -> El {
    let fg = oklch(0.95, 0.0, 0.0);
    let muted = oklch(0.75, 0.0, 0.0);
    let (dot, error) = match &h.phase {
        Phase::Recording { .. } => (if h.seconds.is_multiple_of(2) { oklch(0.66, 0.21, 25.0) } else { oklch(0.52, 0.16, 25.0) }, false),
        Phase::Transcribing | Phase::Speaking => (oklch(0.78, 0.14, 75.0), false),
        Phase::Done(_) => (oklch(0.74, 0.16, 150.0), false),
        Phase::Error(_) => (oklch(0.66, 0.21, 25.0), true),
        Phase::Idle => (oklch(0.5, 0.0, 0.0), false),
    };
    let headline = h.headline();
    let heard = h.heard();
    let detail = match &h.phase {
        Phase::Recording { hint } if heard.is_empty() => hint.clone().unwrap_or_default(),
        Phase::Recording { .. } | Phase::Transcribing => heard,
        _ => String::new(),
    };
    let spoken = if detail.is_empty() { headline.clone() } else { format!("{headline}. {detail}") };
    let mut pill = row()
        .key("pill")
        .role(if error { "alert" } else { "status" })
        .label(spoken)
        .live_region(if error { LiveRegion::Assertive } else { LiveRegion::Polite })
        .h(40.0)
        .max_w(SIZE.0 - 16.0)
        .px(16.0)
        .gap(10.0)
        .center_y()
        .radius(20.0)
        .gradient(oklcha(0.30, 0.035, 250.0, 0.96), oklcha(0.18, 0.025, 250.0, 0.96))
        .border_gradient(1.0, oklcha(0.88, 0.025, 250.0, 0.46), oklcha(0.67, 0.025, 250.0, 0.25))
        .child(el().key("dot").size(10.0, 10.0).radius(5.0).fill(dot))
        .child(text(headline).key("headline").font(type_::LABEL).color(fg));
    if !detail.is_empty() {
        pill = pill.child(text(detail).key("heard").font(type_::BODY).color(muted).truncate_head().shrink());
    }
    row().key("hud").w_full().h_full().center().child(pill)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headline_and_heard_text() {
        let mut h = Hud::new();
        h.phase = Phase::Recording { hint: None };
        h.seconds = 75;
        assert_eq!(h.headline(), "Recording 1:15");
        h.committed = "Order the PTFE gaskets.".into();
        h.draft = "Ship to Acme".into();
        assert_eq!(h.heard(), "Order the PTFE gaskets. Ship to Acme");
        h.phase = Phase::Done("Pasted".into());
        assert_eq!(h.headline(), "Pasted");
    }
}
