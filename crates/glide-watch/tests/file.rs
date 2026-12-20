//! The real helper on a real video: `assets/slides.mp4`, a minute of slides whose corner score
//! changes at known times ("Final 2-1" from 0:41) over a spoken narration. Made with
//! `assets/make-slide.swift`, `say` and ffmpeg.

use glide_watch::{Ended, Next, Spec, Target, Until};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

fn video() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/assets/slides.mp4")
}

fn spec(until: Until) -> Spec {
    let dir = std::env::temp_dir().join(format!("glide-watch-test-{}-{}", std::process::id(), until.text.len()));
    let _ = std::fs::remove_dir_all(&dir);
    Spec { until, ..Spec::new(Target::File { path: video(), realtime: false }, dir) }
}

fn helper() -> Option<PathBuf> {
    let h = glide_watch::helper().or_else(|| {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/glide-watch");
        p.exists().then_some(p)
    });
    if h.is_none() {
        eprintln!("no watch helper built (needs Xcode's Swift): skipped");
    }
    h
}

#[test]
fn a_condition_fires_on_the_frame_it_shows_and_its_text_can_be_clicked() {
    let Some(helper) = helper() else { return };
    let until = Until { text: vec!["final 2-1".into()], ..Default::default() };
    let mut clicked = None;
    let out = glide_watch::run(&helper, &spec(until), &AtomicBool::new(false), glide_watch::on_hit(|hit, seen| {
        clicked = glide_watch::locate(&seen.spots, "Final").map(|p| (hit.t, p));
        Next::Stop
    }))
    .expect("watched");
    assert_eq!(out.ended, Ended::Hit);
    let (t, (x, y)) = clicked.expect("“Final” located");
    assert_eq!(t, 41_000, "the first frame read after it showed at 0:41");
    // Drawn at (1000, 40) from the bottom left of a 1280×720 slide, so near (0.81, 0.92) of
    // the 960×540 video.
    assert!((x / 960.0 - 0.81).abs() < 0.03 && (y / 540.0 - 0.92).abs() < 0.03, "at {x},{y}");
}

#[test]
fn a_whole_video_becomes_a_short_timeline() {
    let Some(helper) = helper() else { return };
    let out = glide_watch::run(&helper, &spec(Until::default()), &AtomicBool::new(false), glide_watch::on_hit(|_, _| Next::Stop)).expect("watched");
    assert!(matches!(out.ended, Ended::Closed(_)), "{:?}", out.ended);
    let text = out.digest.text(20_000);
    for slide in ["Sourdough basics", "Feeding the starter", "Bulk fermentation", "Shaping and proofing", "Baking", "Final 2-1"] {
        assert!(text.contains(slide), "{slide} missing from:\n{text}");
    }
    assert_eq!(text.matches("Feeding the starter").count(), 1, "each line once:\n{text}");
    if out.stats.audio {
        assert!(text.to_lowercase().contains("dutch oven"), "the narration:\n{text}");
    }
    assert!(out.stats.frames >= 110, "2 frames a second: {}", out.stats.frames);
    assert!(out.stats.shots <= 10, "only frames that changed are read: {}", out.stats.shots);
    assert!(text.len() < 2_000, "{} chars", text.len());
    println!("{text}\n{:?}", out.stats);
}

#[test]
fn a_hit_that_could_not_be_acted_on_is_offered_again_while_it_holds() {
    // Glide was busy when the score showed: the watch offers it again (the score is still up),
    // the stored hit or a newer read of it, and counts it as one hit.
    let Some(helper) = helper() else { return };
    let until = Until { text: vec!["final 2-1".into()], ..Default::default() };
    let mut offered = Vec::new();
    let out = glide_watch::run(&helper, &spec(until), &AtomicBool::new(false), glide_watch::on_hit(|hit, _| {
        offered.push((hit.t, std::time::Instant::now()));
        if offered.len() == 1 { Next::Later } else { Next::Stop }
    }))
    .expect("watched");
    assert_eq!(out.ended, Ended::Hit);
    assert_eq!(offered.len(), 2, "{offered:?}");
    assert_eq!(offered[0].0, 41_000);
    assert!(offered[1].0 >= 41_000 && offered[1].1 - offered[0].1 <= std::time::Duration::from_millis(900), "offered again soon: {offered:?}");
    assert_eq!(out.hits.len(), 1);
}

/// A stand-in helper: a shell script that prints `lines`, `gap` seconds apart, then ends.
fn scripted_helper(name: &str, lines: &[&str], gap: f64) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("glide-watch-fake-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut sh = String::from("#!/bin/sh\n");
    for l in lines {
        sh.push_str(&format!("echo '{l}'\nsleep {gap}\n"));
    }
    sh.push_str("echo '{\"type\":\"ended\",\"reason\":\"end of file\"}'\n");
    let path = dir.join("helper.sh");
    std::fs::write(&path, sh).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[test]
fn a_still_screen_hit_isnt_offered_again_once_the_screen_moves() {
    // `until: still_s` held while Glide was busy (Next::Later). Then the video played again:
    // the screen no longer holds still, so the script must not run on that old hit. A text
    // hit is re-checked against the latest read; a still hit isn't re-checked at all.
    let ready = r#"{"type":"ready","app":"Fake","title":"t","window":0,"w":100,"h":100,"wall":1}"#;
    let still = |t: u64| format!(r#"{{"type":"frame","t":{t},"wall":1,"d":0,"px":0}}"#);
    let moving = |t: u64| format!(r#"{{"type":"frame","t":{t},"wall":1,"d":9,"px":500}}"#);
    let mut lines = vec![ready.to_string(), still(0), still(500), still(1_000)];
    lines.extend((3..12).map(|i| moving(i * 500)));
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let helper = scripted_helper("still", &lines, 0.2);
    let until = Until { still_ms: Some(1_000), ..Default::default() };
    let mut offered = Vec::new();
    let out = glide_watch::run(&helper, &spec(until), &AtomicBool::new(false), glide_watch::on_hit(|hit, _| {
        offered.push(hit.t);
        if offered.len() == 1 { Next::Later } else { Next::Stop }
    }))
    .expect("watched");
    assert_eq!(offered, vec![1_000], "offered again while the screen was moving (ended: {:?})", out.ended);
}
