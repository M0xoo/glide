//! Real developer chores from vovy.ai/tasks, done by Glide end to end on this Mac, checked on
//! disk afterwards. Each task is a folder in `e2e/tasks/`:
//!
//! - `setup.sh <dir>` builds the situation in a scratch folder (a repo mid-conflict, a stray
//!   server on port 3000…); exit 2 skips the task (the Mac isn't in a state to run it).
//! - `request` is what the user types, `{dir}` replaced by the folder.
//! - `answers` are the user's replies, in order, when Glide asks a question; then “Yes, go
//!   ahead.” A confirmation card (Glide's own “Run `kill 4242`?”) is approved with “yes”.
//! - `check.sh <dir>` passes (exit 0) only if the job is really done; it prints why not.
//! - `cleanup.sh <dir>` (optional) stops what the task left running.
//! - `solve.sh <dir>` is a reference solution; `e2e/tasks/selftest.sh` proves each check fails
//!   before and passes after it, without Glide.
//!
//! `scripts/e2e.sh tasks` runs them all; `GLIDE_TASKS=slug,slug` picks some. Glide uses
//! Terminal and an editor like a person would: don't touch the mouse or keyboard meanwhile.
//! Apps it opened are quit afterwards; ones you had open stay open.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use glide_e2e::agent::{AgentRun, Apps};
use glide_e2e::report::record;
use serde_json::json;

/// The longest a task may take, answers included.
const TASK: Duration = Duration::from_secs(10 * 60);
/// The most questions answered before the case counts as stuck asking.
const MAX_ANSWERS: usize = 6;
const GO_AHEAD: &str = "Yes, go ahead.";

fn tasks_dir() -> PathBuf {
    glide_e2e::root().join("e2e/tasks")
}

fn chosen() -> Vec<String> {
    if let Ok(list) = std::env::var("GLIDE_TASKS") {
        return list.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    }
    let mut all: Vec<String> = std::fs::read_dir(tasks_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().join("request").exists())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    all.sort();
    all
}

fn script(task: &Path, name: &str, dir: &Path) -> (i32, String) {
    let path = task.join(name);
    if !path.exists() {
        return (0, String::new());
    }
    let out = Command::new("bash").arg(&path).arg(dir).output().expect("bash");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(-1), text.trim().to_string())
}

/// Glide stopped to ask: a card, or a turn that ended on a question or an offer (“I can do
/// that if you want.”). Handing the user a chore (“commit when you're ready”) isn't asking.
fn asking(glide: &AgentRun, mark: usize, phase: &str) -> bool {
    phase == "Waiting" || (phase == "Idle" && glide.reply(mark).is_some_and(|r| offers(&r)))
}

fn offers(reply: &str) -> bool {
    let last = reply.trim_end().rsplit(['\n', '.', '!']).find(|s| !s.trim().is_empty()).unwrap_or("").to_lowercase();
    reply.trim_end().ends_with('?') || ["if you want", "if you'd like", "want me to", "shall i", "should i", "would you like", "let me know if"].iter().any(|p| last.contains(p))
}

#[test]
fn an_offer_is_a_question_and_a_chore_is_not() {
    assert!(offers("I'd drop the config change and restore the test before committing. I can do that if you want."));
    assert!(offers("Want me to commit it?"));
    assert!(!offers("The cleanup is finished. The only step left is yours: commit the staged changes and the new `.gitignore`."));
    assert!(!offers("Port 3000 is now free. Run `npm run dev` again."));
}

/// The card open is a confirmation (go ahead or not), not a question. Typed words other than a
/// plain yes decline a confirmation, so it gets “yes”, and the answers are kept for questions.
fn confirming(glide: &AgentRun, mark: usize) -> bool {
    glide.events().get(mark..).unwrap_or_default().iter().rfind(|e| e["kind"] == "review").is_some_and(|e| e["confirm"] == true)
}

/// Settled: Glide worked since `mark` and stopped (idle, paused, or waiting on the user). A
/// card opened mid-tool (the guard asking before a command) counts as having worked, since the
/// tool's own event is only written once it returns, after the answer.
fn settled(glide: &AgentRun, mark: usize, timeout: Duration) -> Option<String> {
    glide_e2e::wait_for(timeout, || {
        let events = glide.events();
        let after = events.get(mark..).unwrap_or_default();
        let worked = after.iter().any(|e| e["kind"] == "tool" || e["kind"] == "review");
        let phase = glide.phase()?;
        (worked && matches!(phase.as_str(), "Idle" | "Waiting" | "Paused" | "TookOver")).then_some(phase)
    })
}

struct Outcome {
    passed: bool,
    why: String,
}

fn run(slug: &str) -> Option<Outcome> {
    let task = tasks_dir().join(slug);
    let request = std::fs::read_to_string(task.join("request")).unwrap_or_else(|_| panic!("no task {slug}"));
    let answers: Vec<String> = std::fs::read_to_string(task.join("answers")).unwrap_or_default().lines().map(str::to_string).filter(|l| !l.trim().is_empty()).collect();

    let _apps = Apps::note(&["Terminal", "Code", "Cursor", "TextEdit"]);
    let glide = AgentRun::launch(&format!("task-{slug}"));
    let dir = glide.dir().join("work").join(slug);
    std::fs::create_dir_all(&dir).unwrap();
    let (code, said) = script(&task, "setup.sh", &dir);
    if code == 2 {
        eprintln!("{slug}: {said}");
        return None;
    }
    assert_eq!(code, 0, "{slug} setup failed: {said}");

    let started = Instant::now();
    let first = glide.type_request(request.trim().replace("{dir}", &dir.display().to_string()).as_str());
    let mut mark = first;
    let mut asked: Vec<serde_json::Value> = Vec::new();
    let phase = loop {
        let left = TASK.saturating_sub(started.elapsed());
        let phase = settled(&glide, mark, left);
        match phase.as_deref() {
            Some(p) if asking(&glide, mark, p) && asked.len() < MAX_ANSWERS => {
                let answer = if p == "Waiting" && confirming(&glide, mark) {
                    "yes".to_string()
                } else {
                    let n = asked.iter().filter(|a| a["a"] != "yes").count();
                    answers.get(n).cloned().unwrap_or_else(|| GO_AHEAD.into())
                };
                let q = glide.events().get(mark..).unwrap_or_default().iter().rfind(|e| e["kind"] == "review").map(|e| e["prompt"].clone());
                asked.push(json!({"q": q.unwrap_or_else(|| json!(glide.reply(mark))), "a": answer}));
                std::thread::sleep(Duration::from_millis(800));
                mark = glide.type_request(&answer);
            }
            _ => break phase,
        }
    };
    let (code, why) = script(&task, "check.sh", &dir);
    script(&task, "cleanup.sh", &dir);
    let passed = code == 0;
    let mut m = glide.measure(first, started);
    m["questions"] = json!(asked.len());
    m["asked"] = json!(asked);
    m["phase"] = json!(phase);
    m["check"] = json!(why);
    m["reply"] = json!(glide.reply(first));
    record(&format!("task: {slug}"), passed, m);
    Some(Outcome { passed, why: format!("{why} (phase {phase:?}, {} questions)", asked.len()) })
}

#[test]
#[ignore = "real Mac, real agent, Terminal and editor: run with scripts/e2e.sh tasks"]
fn does_real_developer_chores() {
    let mut failed = Vec::new();
    for slug in chosen() {
        if let Some(o) = run(&slug) {
            if !o.passed {
                failed.push(format!("{slug}: {}", o.why));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
