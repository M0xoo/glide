//! A person's real voice at the Mac: run it, then talk for 20 s (a normal request, then one said
//! softly or leaning back). Records how loud each segment was, to check Glide's near-field rule
//! against real speech rather than synthetic. With `GLIDE_E2E_VIDEO=1` the Mac plays a video's
//! soundtrack meanwhile, so it checks the person is heard over it.
//!
//!   cargo test -p glide-e2e --test calibrate -- --ignored --nocapture

use std::time::{Duration, Instant};

use glide_e2e::fixtures::{self, MEDIA_SPEECH};
use glide_e2e::metrics::leaked_words;
use glide_e2e::speakers::{self, Volume};

use glide_e2e::helper::Helper;
use glide_e2e::metrics::{near, Heard};
use glide_e2e::report::record;
use serde_json::json;

#[test]
#[ignore = "needs a person talking at the Mac"]
fn a_person_talking_at_the_mac() {
    let mut h = Helper::launch("calibrate", &[]);
    h.send_app_hints();
    let video = std::env::var("GLIDE_E2E_VIDEO").is_ok_and(|v| v == "1");
    let _volume = video.then(|| Volume::set(70));
    h.start_listening();
    eprintln!(">>> talk now (20 s){}", if video { ", a video is playing" } else { "" });
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if video {
            let mut p = speakers::play_async(&fixtures::media_speech());
            while Instant::now() < end && p.try_wait().ok().flatten().is_none() {
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = p.kill();
        } else {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    h.stop_listening();
    let heard = Heard::from(&h.events());
    for (text, loud, peak) in &heard.segments {
        let verdict = if near(*loud, *peak) { "kept   " } else { "DROPPED" };
        eprintln!("{verdict} loud={loud:.2} peak={peak:.3}  {text}");
    }
    let dropped: Vec<_> = heard.segments.iter().filter(|(_, l, p)| !near(*l, *p)).map(|(t, l, _)| json!({ "text": t, "loud": l })).collect();
    let leaked = leaked_words(MEDIA_SPEECH, &heard.accepted());
    eprintln!("accepted: {:?}\nvideo words taken as the person's: {leaked:?}", heard.accepted());
    let case = if video { "calibration: a person talking at the Mac over a video" } else { "calibration: a person talking at the Mac" };
    record(case, dropped.is_empty() && leaked.is_empty(), json!({ "segments": heard.summary()["segments"], "dropped": dropped, "leaked_words": leaked }));
}
