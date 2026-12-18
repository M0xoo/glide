//! First-run card: permissions and the provider sign-in, with one button each.

use super::widgets::{button, card};
use super::Panel;
use crate::theme::{self, font};
use glide_core::Phase;
use rune::{col, el, row, text, El};

pub fn view(s: &Panel) -> Option<El> {
    let p = s.snap.permissions;
    let offline = match &s.snap.phase {
        Phase::Offline { reason } => Some(reason.clone()),
        _ => None,
    };
    if p.all_granted() && offline.is_none() {
        return None;
    }
    let mut c = card("setup").child(text("Set up Glide").font(font::TITLE).color(theme::text()));
    if let Some(reason) = offline {
        c = c.child(item("provider", "Claude", &reason, None));
    }
    if !p.accessibility {
        c = c.child(item("ax", "Accessibility", "To read windows and click, type and scroll for you.", Some("Grant")));
    }
    if !p.screen_recording {
        c = c.child(item("screen", "Screen Recording", "For screenshots when the structure of a window isn't enough.", Some("Grant")));
    }
    Some(c)
}

fn item(key: &str, title: &str, detail: &str, action: Option<&str>) -> El {
    let mut r = row().key(format!("setup-{key}")).w_full().gap(10.0).center_y().child(
        col().gap(2.0).grow(1.0).shrink()
            .child(text(title.to_string()).font(font::LABEL).color(theme::text()))
            .child(text(detail.to_string()).font(font::SMALL).color(theme::text_dim()).wrap().w_full()),
    );
    if let Some(a) = action {
        r = r.child(button(&format!("grant-{key}"), a, true, |s: &mut Panel| s.with_engine(|e| e.request_permissions())));
    } else {
        r = r.child(el().w(0.0));
    }
    r
}
